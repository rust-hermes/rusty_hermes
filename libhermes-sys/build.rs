use cmake::Config;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Static archives from the Hermes build that we link. `hermesvm_a` is an
/// aggregate of every object library the VM needs (including the compiler),
/// so the separate `hermescompiler` archive would only duplicate symbols.
/// `compileJS` holds only `hermes::compileJS`, the entry point of the
/// compiler that `hermes__CompileJS` wraps; the rest of it is in `hermesvm_a`.
const LINK_ARCHIVES: &[&str] = &["compileJS", "hermesvm_a", "jsi", "boost_context"];

/// The archives of the lean engine, without the `compiler` feature:
/// `hermesvmlean_a` is the VM without the parser, optimizer and bytecode
/// generator, which it replaces with stubs that report an error. It runs
/// bytecode only.
const LEAN_LINK_ARCHIVES: &[&str] = &["hermesvmlean_a", "jsi", "boost_context"];

/// The CMake targets built from source: the archives in `LINK_ARCHIVES`
/// that are not built as part of `hermesvm_a`.
const EXTRA_BUILD_TARGETS: &[&str] = &["compileJS"];

/// Every archive a prebuilt engine can hold, in link order: our binding
/// first, since it uses the engine, then the engine, then (WebAssembly only)
/// the C++ runtime and the wasi-libc emulation libraries.
const PREBUILT_LINK_ORDER: &[&str] = &[
    "hermes_binding",
    "compileJS",
    "hermesvm_a",
    "hermesvmlean_a",
    "jsi",
    "boost_context",
    "c++",
    "c++abi",
    "unwind",
    "wasi-emulated-mman",
    "wasi-emulated-signal",
    "wasi-emulated-process-clocks",
    "wasi-emulated-getpid",
];

/// wasi-libc keeps these POSIX facilities behind emulation macros, each
/// backed by a `libwasi-emulated-<name>.a` in the sysroot.
const WASI_EMULATED: &[&str] = &["mman", "signal", "process-clocks", "getpid"];

/// C++ exceptions on WebAssembly use the exception-handling proposal. clang
/// still defaults to the legacy encoding, which wasmtime rejects, so the
/// standard (exnref) encoding is selected explicitly. The `-mllvm` option is
/// only accepted together with `-fwasm-exceptions`, so these are C++ flags.
const WASI_EH_FLAGS: &[&str] = &["-fwasm-exceptions", "-mllvm", "-wasm-use-legacy-eh=false"];

/// The C++ binding layer, split by area. `binding_internal.hpp` is shared by
/// all of them; `binding.hpp` is the C API.
const BINDING_SOURCES: &[&str] = &[
    "src/common.cc",
    "src/runtime.cc",
    "src/values.cc",
    "src/object.cc",
    "src/array.cc",
    "src/function.cc",
    "src/hermes_api.cc",
    "src/instrumentation.cc",
    "src/event_loop.cc",
    "src/compiler.cc",
];
const BINDING_HEADERS: &[&str] = &["src/binding.hpp", "src/binding_internal.hpp"];

/// Where prebuilt engines are published: one GitHub release per version of
/// this crate, tagged `libhermes-sys/v<version>`.
const PREBUILT_BASE_URL: &str = "https://github.com/rust-hermes/rusty_hermes/releases/download";

/// SHA-256 of every published prebuilt engine, checked after download.
const PREBUILT_CHECKSUMS: &str = "prebuilt.sha256";

/// Environment variables that steer how the engine is obtained.
const ENV_FROM_SOURCE: &str = "RUSTY_HERMES_FROM_SOURCE";
const ENV_ARCHIVE: &str = "RUSTY_HERMES_ARCHIVE";
const ENV_MIRROR: &str = "RUSTY_HERMES_MIRROR";
const ENV_CACHE_DIR: &str = "RUSTY_HERMES_CACHE_DIR";
const ENV_PACKAGE_DIR: &str = "RUSTY_HERMES_PACKAGE_DIR";

/// The engine configuration that Cargo features select.
struct Engine {
    /// The `compiler` feature: the full engine, which also compiles
    /// JavaScript source. Without it, the lean engine runs bytecode only.
    compiler: bool,
    debug: bool,
    memory_instrumentation: bool,
    /// `intl` was requested and the target supports it.
    intl: bool,
}

impl Engine {
    fn from_env(target_vendor: &str) -> Engine {
        // The engine is always built optimized: a Debug Hermes is roughly an
        // order of magnitude slower and enables slow assertions. Set
        // HERMES_DEBUG=1 (or enable the `hermes-debug` feature) to get a
        // Debug engine.
        let debug = feature("HERMES_DEBUG") || env_bool("HERMES_DEBUG");
        // Intl (ECMA-402). Hermes only ships native Intl backends for Apple
        // and Android; the `intl` feature enables it where supported.
        let intl = feature("INTL");
        if intl && target_vendor != "apple" {
            println!(
                "cargo:warning=the `intl` feature is only supported on Apple platforms; \
                 building without Intl"
            );
        }
        Engine {
            compiler: feature("COMPILER"),
            debug,
            memory_instrumentation: feature("MEMORY_INSTRUMENTATION"),
            intl: intl && target_vendor == "apple",
        }
    }

    /// Why this configuration has no prebuilt engine, if it has none.
    /// Prebuilt engines are optimized builds with the default features and,
    /// on MSVC, the C runtime as a DLL (Rust's default).
    fn needs_source(&self, msvc: bool) -> Option<&'static str> {
        if self.debug {
            Some("the `hermes-debug` feature and HERMES_DEBUG=1")
        } else if self.memory_instrumentation {
            Some("the `memory-instrumentation` feature")
        } else if self.intl {
            Some("the `intl` feature")
        } else if msvc && crt_static() {
            Some("a statically linked C runtime (`+crt-static`)")
        } else {
            None
        }
    }

    /// The archive holding the VM.
    fn vm_archive(&self) -> &'static str {
        if self.compiler {
            "hermesvm_a"
        } else {
            "hermesvmlean_a"
        }
    }

    /// The archives of the engine, as `LINK_ARCHIVES`.
    fn link_archives(&self) -> &'static [&'static str] {
        if self.compiler {
            LINK_ARCHIVES
        } else {
            LEAN_LINK_ARCHIVES
        }
    }

    /// The CMake targets to build after the VM archive.
    fn extra_build_targets(&self) -> &'static [&'static str] {
        if self.compiler {
            EXTRA_BUILD_TARGETS
        } else {
            &[]
        }
    }
}

/// The name of the prebuilt engine for `target`, without extension:
/// `libhermes-<version>-<target>`, and `libhermes-<version>-<target>-lean`
/// for the lean engine.
fn prebuilt_name(engine: &Engine, target: &str) -> String {
    format!(
        "libhermes-{}-{target}{}",
        env::var("CARGO_PKG_VERSION").unwrap(),
        if engine.compiler { "" } else { "-lean" }
    )
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let hermes_src = manifest_dir.join("hermes");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    println!("cargo:rerun-if-changed=build.rs");
    for var in [
        "HERMES_DEBUG",
        "WASI_SDK_PATH",
        ENV_FROM_SOURCE,
        ENV_ARCHIVE,
        ENV_MIRROR,
        ENV_CACHE_DIR,
        ENV_PACKAGE_DIR,
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    // The layout test in tests/ffi_mirror.rs compiles a probe for the same
    // target with the `cc` crate, which needs to be told what that is.
    for var in ["TARGET", "HOST"] {
        println!(
            "cargo:rustc-env=LIBHERMES_SYS_{var}={}",
            env::var(var).unwrap()
        );
    }

    // docs.rs has no network and needs no engine: rustdoc does not link.
    if env::var_os("DOCS_RS").is_some() {
        return;
    }

    let target = env::var("TARGET").unwrap();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_vendor = env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let engine = Engine::from_env(&target_vendor);
    let wasi = target_os == "wasi";
    let windows = target_os == "windows";
    let msvc = windows && target_env == "msvc";
    // The C++ standard library for the final link, on targets other than
    // Apple and WASI, and whether to link it statically.
    let stdlib = if wasi || target_vendor == "apple" {
        None
    } else {
        cxx_stdlib(&target_os, &target_env)
    };
    let static_cxx = static_libstdcxx(stdlib.as_deref());

    if use_prebuilt(engine.needs_source(msvc), &hermes_src) {
        let archive = prebuilt_archive(&manifest_dir, &prebuilt_name(&engine, &target));
        let dir = extract_prebuilt(&archive, &out_dir);
        println!("cargo:rustc-link-search=native={}", dir.display());
        let mut linked = Vec::new();
        for name in PREBUILT_LINK_ORDER {
            if dir.join(archive_file(name, msvc)).exists() {
                println!("cargo:rustc-link-lib=static={name}");
                linked.push(*name);
            }
        }
        for required in ["hermes_binding", engine.vm_archive()] {
            if !linked.contains(&required) {
                panic!(
                    "{} holds no {}{}",
                    archive.display(),
                    archive_file(required, msvc),
                    if engine.compiler {
                        ", so it is a lean engine; enable the `compiler` feature only with \
                         a full one"
                    } else {
                        ", so it is a full engine; the lean one is needed without the \
                         `compiler` feature"
                    }
                );
            }
        }
    } else {
        let wasi_sdk = wasi.then(WasiSdk::detect);
        let archives = build_from_source(
            &engine,
            &hermes_src,
            wasi_sdk.as_ref(),
            Windows { windows, msvc },
            static_cxx,
            &out_dir,
        );
        if let Some(package_dir) = env::var_os(ENV_PACKAGE_DIR) {
            package_prebuilt(&engine, msvc, &target, &archives, Path::new(&package_dir));
        }
    }

    // Link system libraries. On WebAssembly everything is static and was
    // linked above.
    if wasi {
        return;
    }
    if target_vendor == "apple" {
        println!("cargo:rustc-link-lib=c++");
        // Hermes's Unicode support (PlatformUnicodeCF) uses CoreFoundation.
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        if engine.intl {
            // PlatformIntlApple is Objective-C++ on top of Foundation.
            println!("cargo:rustc-link-lib=framework=Foundation");
        }
    } else if static_cxx {
        link_static_libstdcxx();
    } else if let Some(stdlib) = stdlib {
        // Unicode support comes from Hermes's own tables (PlatformUnicodeHermes),
        // so no ICU is linked. The C++ runtime is linked again after the
        // Hermes archives, which need it too.
        println!("cargo:rustc-link-lib={stdlib}");
    }
    if windows {
        // The sampling profiler's timer resolution (`timeBeginPeriod`),
        // process statistics and the LLVM support library's use of the
        // shell, COM and crypto APIs.
        for name in ["winmm", "psapi", "shell32", "ole32", "advapi32", "uuid"] {
            println!("cargo:rustc-link-lib={name}");
        }
    }
}

/// Whether the target is Windows, and with the MSVC toolchain.
#[derive(Clone, Copy)]
struct Windows {
    windows: bool,
    msvc: bool,
}

/// The file name of the static library `name`: MSVC names it `<name>.lib`,
/// everything else `lib<name>.a`.
fn archive_file(name: &str, msvc: bool) -> String {
    if msvc {
        format!("{name}.lib")
    } else {
        format!("lib{name}.a")
    }
}

/// Whether to use a prebuilt engine rather than build Hermes from source.
/// `needs_source` says why this configuration has no prebuilt engine.
///
/// By default, a checkout with the Hermes sources (a git dependency, or work
/// on this repository) builds from source, because a prebuilt engine is made
/// for a released version and may not match unreleased bindings. The
/// published crate holds no sources, so it uses a prebuilt engine.
fn use_prebuilt(needs_source: Option<&str>, hermes_src: &Path) -> bool {
    let has_source = hermes_src.join("CMakeLists.txt").exists();
    let prebuilt = if env::var_os(ENV_ARCHIVE).is_some() {
        true
    } else {
        match env_flag(ENV_FROM_SOURCE) {
            Some(from_source) => !from_source,
            None => needs_source.is_none() && !has_source,
        }
    };
    if let (true, Some(reason)) = (prebuilt, needs_source) {
        panic!(
            "prebuilt engines are optimized builds with the default features, so {reason} \
             needs Hermes built from source. Depend on the git repository, whose `hermes` \
             submodule holds the sources{}.",
            if has_source {
                format!(", and unset {ENV_ARCHIVE} and {ENV_FROM_SOURCE}")
            } else {
                String::new()
            }
        );
    }
    if !prebuilt && !has_source {
        panic!(
            "building Hermes from source needs its sources in {}, which the published \
             crate does not include. Depend on the git repository (its `hermes` submodule \
             holds them), or unset {ENV_FROM_SOURCE} to use a prebuilt engine.",
            hermes_src.display()
        );
    }
    prebuilt
}

/// Builds the engine and the binding from source and links them. Returns
/// every archive linked, in link order, for `package_prebuilt`.
fn build_from_source(
    engine: &Engine,
    hermes_src: &Path,
    wasi: Option<&WasiSdk>,
    Windows { windows, msvc }: Windows,
    static_cxx: bool,
    out_dir: &Path,
) -> Vec<PathBuf> {
    for file in BINDING_SOURCES.iter().chain(BINDING_HEADERS) {
        println!("cargo:rerun-if-changed={file}");
    }
    let packaging = env::var_os(ENV_PACKAGE_DIR).is_some();
    emit_submodule_rerun(hermes_src);

    // Build Hermes via cmake, targeting hermesvm_a (static VM with compiler)
    // or hermesvmlean_a (static VM without it). All libraries are built as
    // static archives.
    let profile = if engine.debug {
        "Debug"
    } else {
        "RelWithDebInfo"
    };

    let mut config = Config::new(hermes_src);
    config
        .build_target(engine.vm_archive())
        .profile(profile)
        // Through `generator`, not as a raw `-G` argument: on MSVC targets
        // the cmake crate otherwise also picks a Visual Studio generator
        // and passes a platform, which Ninja rejects.
        .generator("Ninja")
        .define("HERMES_ENABLE_EH_RTTI", "ON")
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("HERMES_BUILD_SHARED_JSI", "OFF")
        .define("HERMES_BUILD_APPLE_FRAMEWORK", "OFF")
        // Report heap exhaustion as a JS exception instead of aborting the
        // process, so `RuntimeConfigBuilder::max_heap_size` is usable.
        .define("HERMESVM_EXCEPTION_ON_OOM", "ON");

    // Heap snapshots and object-id tracking (`Runtime::create_heap_snapshot`).
    if engine.memory_instrumentation {
        config.define("HERMES_MEMORY_INSTRUMENTATION", "ON");
    }
    if engine.intl {
        config.define("HERMES_ENABLE_INTL", "ON");
    }

    if msvc {
        // Rust links the release C runtime in every profile, static with
        // `-C target-feature=+crt-static` and the DLL otherwise. CMake picks
        // the debug runtime for a Debug engine and the DLL in any case, and
        // mixing runtimes fails at link time, so name Rust's choice.
        let runtime = if crt_static() {
            "MultiThreaded"
        } else {
            "MultiThreadedDLL"
        };
        config.define("CMAKE_MSVC_RUNTIME_LIBRARY", runtime);
        // Keep debug information in the object files (/Z7) instead of a PDB
        // next to them (/Zi): the archive then stands on its own, and
        // compiler caches such as sccache can cache the compiles. An engine
        // built for packaging gets none, since stripping it from MSVC
        // objects afterwards is not reliable.
        let debug_info = if packaging { "" } else { "Embedded" };
        config
            .define("CMAKE_POLICY_DEFAULT_CMP0141", "NEW")
            .define("CMAKE_MSVC_DEBUG_INFORMATION_FORMAT", debug_info);
    }

    if windows {
        // The Node-API test addons do not configure with Ninja on Windows:
        // two of them produce the same import library. Nothing here uses
        // Node-API.
        config
            .define("HERMES_ENABLE_TEST_SUITE", "OFF")
            .define("HERMES_ENABLE_NAPI", "OFF");
    }

    if let Some(sdk) = wasi {
        let host_compilers = build_host_compilers(hermes_src);
        configure_wasi_engine(&mut config, sdk, &host_compilers);
    } else if windows && !cfg!(windows) {
        // Cross build from another system, such as with MinGW.
        let host_compilers = build_host_compilers(hermes_src);
        config.define("IMPORT_HOST_COMPILERS", host_compilers);
    }

    let hermes_build = config.build();
    let hermes_build_dir = format!("{}/build", hermes_build.display());
    build_extra_targets(
        Path::new(&hermes_build_dir),
        profile,
        engine.extra_build_targets(),
    );

    // Expose the build directory to dependent crates via DEP_HERMES_BUILD_DIR.
    println!("cargo:build_dir={}", hermes_build_dir);

    // Compile our C++ binding layer with the cc crate, which also links it.
    let mut binding = cc::Build::new();
    binding
        .cpp(true)
        .files(BINDING_SOURCES)
        .include(hermes_src.join("API"))
        .include(hermes_src.join("API/jsi"))
        .include(hermes_src.join("public"))
        .include(hermes_src.join("include"))
        .include("src");
    if !engine.compiler {
        // compiler.cc then reports that the engine has no compiler.
        binding.define("RUSTY_HERMES_LEAN", None);
    }
    if msvc {
        // Hermes requires C++20 from MSVC, for designated initializers.
        // Without /EHsc exceptions are still caught, but unwinding skips
        // the destructors of locals. RTTI is on by default.
        binding.std("c++20").flag("/EHsc");
    } else {
        binding.std("c++17").flag("-fexceptions").flag("-frtti");
    }
    if let Some(sdk) = wasi {
        for define in sdk.emulation_defines() {
            binding.flag(&define);
        }
        for flag in WASI_EH_FLAGS {
            binding.flag(flag);
        }
    }
    if static_cxx {
        // cc would otherwise emit a dynamic `-lstdc++` of its own.
        binding.cpp_link_stdlib(None);
    }
    binding.compile("hermes_binding");
    let mut archives = vec![out_dir.join(archive_file("hermes_binding", msvc))];

    // Link the archives we need. Static archives don't embed transitive
    // dependencies, so search directories are discovered by walking the build.
    let build_path = PathBuf::from(&hermes_build_dir);
    let mut search_dirs = HashSet::new();
    let mut linked = HashSet::new();

    let archive_ext = if msvc { "lib" } else { "a" };
    for entry in walkdir(&build_path) {
        if entry.extension().is_some_and(|ext| ext == archive_ext) {
            let stem = entry.file_stem().unwrap().to_str().unwrap();
            let name = if msvc {
                stem
            } else {
                stem.strip_prefix("lib").unwrap_or(stem)
            };
            if !engine.link_archives().contains(&name) {
                continue;
            }
            let dir = entry.parent().unwrap();
            if search_dirs.insert(dir.to_path_buf()) {
                println!("cargo:rustc-link-search=native={}", dir.display());
            }
            if linked.insert(name.to_string()) {
                println!("cargo:rustc-link-lib=static={}", name);
                archives.push(entry.clone());
            }
        }
    }
    let vm = engine.vm_archive();
    if !linked.contains(vm) {
        panic!(
            "the {vm} static library was not produced by the Hermes build in {hermes_build_dir}"
        );
    }

    if let Some(sdk) = wasi {
        let lib = sdk.sysroot_lib();
        // The exceptions-enabled C++ runtime lives in its own subdirectory
        // of the sysroot, which holds nothing else, so it is searched as is.
        let eh = lib.join("eh");
        println!("cargo:rustc-link-search=native={}", eh.display());
        for name in ["c++", "c++abi", "unwind"] {
            println!("cargo:rustc-link-lib=static={name}");
            archives.push(eh.join(format!("lib{name}.a")));
        }
        // The emulation libraries sit next to the SDK's libc. Searching that
        // directory would also resolve `-lc` to the SDK's libc ahead of the
        // one rustc bundles, whose crt1 only links against its own, so copy
        // just the four archives next to the binding, where cc already
        // points the linker.
        for name in WASI_EMULATED {
            let file = format!("libwasi-emulated-{name}.a");
            fs::copy(lib.join(&file), out_dir.join(&file))
                .unwrap_or_else(|e| panic!("copying {file} from the wasi-sdk sysroot: {e}"));
            println!("cargo:rustc-link-lib=static=wasi-emulated-{name}");
            archives.push(out_dir.join(&file));
        }
    }
    archives
}

/// Builds `targets` in the build tree that `cmake::Config` configured, which
/// builds a single target.
fn build_extra_targets(build_dir: &Path, profile: &str, targets: &[&str]) {
    if targets.is_empty() {
        return;
    }
    let cmake = env::var_os("CMAKE").unwrap_or_else(|| "cmake".into());
    let mut cmd = Command::new(&cmake);
    cmd.arg("--build")
        .arg(build_dir)
        .args(["--config", profile]);
    for target in targets {
        cmd.args(["--target", target]);
    }
    if let Ok(jobs) = env::var("NUM_JOBS") {
        cmd.args(["--parallel", &jobs]);
    }
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("running {}: {e}", cmake.to_string_lossy()));
    if !status.success() {
        panic!("building {targets:?} in {} failed", build_dir.display());
    }
}

/// For the release workflow: copy the archives of a source build into
/// `<dir>/<prebuilt name>/`, which `ci/package-prebuilt.sh` strips and packs.
fn package_prebuilt(engine: &Engine, msvc: bool, target: &str, archives: &[PathBuf], dir: &Path) {
    if let Some(reason) = engine.needs_source(msvc) {
        panic!("{ENV_PACKAGE_DIR} is set, but engines built for {reason} are not packaged");
    }
    let dest = dir.join(prebuilt_name(engine, target));
    if dest.exists() {
        fs::remove_dir_all(&dest).unwrap();
    }
    fs::create_dir_all(&dest).unwrap();
    for archive in archives {
        let file = archive.file_name().unwrap();
        fs::copy(archive, dest.join(file))
            .unwrap_or_else(|e| panic!("copying {} to {}: {e}", archive.display(), dest.display()));
    }
}

/// Returns the path of the verified prebuilt engine, downloading it into
/// the cache first if needed. `RUSTY_HERMES_ARCHIVE` names one to use as is.
fn prebuilt_archive(manifest_dir: &Path, name: &str) -> PathBuf {
    if let Some(path) = env::var_os(ENV_ARCHIVE) {
        let path = PathBuf::from(path);
        println!("cargo:rerun-if-changed={}", path.display());
        if !path.is_file() {
            panic!(
                "{ENV_ARCHIVE} names {}, which is not a file",
                path.display()
            );
        }
        return path;
    }

    let file = format!("{name}.tar.gz");
    let checksums_path = manifest_dir.join(PREBUILT_CHECKSUMS);
    println!("cargo:rerun-if-changed={}", checksums_path.display());
    let checksums = fs::read_to_string(&checksums_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", checksums_path.display()));
    let expected = checksums
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, f)| f.trim().trim_start_matches('*') == file)
        .map(|(sum, _)| sum.to_ascii_lowercase())
        .unwrap_or_else(|| {
            panic!(
                "there is no prebuilt Hermes engine {file} for this version, target and set \
                 of features. Build it from source with {ENV_FROM_SOURCE}=1 from a git \
                 checkout of rusty_hermes (with its `hermes` submodule)."
            )
        });

    let dir = cache_dir();
    let path = dir.join(&file);
    if path.is_file() && sha256_file(&path) == expected {
        return path;
    }

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let base = env::var(ENV_MIRROR).unwrap_or_else(|_| PREBUILT_BASE_URL.to_string());
    let url = format!(
        "{}/libhermes-sys/v{version}/{file}",
        base.trim_end_matches('/')
    );
    // Download beside the final name and rename into place, so concurrent
    // builds never see a partial file.
    let partial = dir.join(format!("{file}.{}.partial", std::process::id()));
    let status = Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--retry", "3", "--output"])
        .arg(&partial)
        .arg(&url)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(_) => {
            let _ = fs::remove_file(&partial);
            panic!(
                "downloading the prebuilt Hermes engine from {url} failed. Without network \
                 access, download it elsewhere and set {ENV_ARCHIVE} to its path."
            );
        }
        Err(e) => panic!(
            "running curl to download {url}: {e}. Install curl, or download the file \
             yourself and set {ENV_ARCHIVE} to its path."
        ),
    }
    let actual = sha256_file(&partial);
    if actual != expected {
        let _ = fs::remove_file(&partial);
        panic!("{url} has SHA-256 {actual}, but {PREBUILT_CHECKSUMS} expects {expected}");
    }
    fs::rename(&partial, &path)
        .unwrap_or_else(|e| panic!("moving {} into place: {e}", partial.display()));
    path
}

/// Unpacks a prebuilt engine into `OUT_DIR/prebuilt`.
fn extract_prebuilt(archive: &Path, out_dir: &Path) -> PathBuf {
    let dir = out_dir.join("prebuilt");
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::create_dir_all(&dir).unwrap();
    // The archive is named relative to its directory: GNU tar, which Git for
    // Windows puts on PATH, reads the colon of a drive letter as a remote host.
    let status = Command::new("tar")
        .current_dir(
            archive
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
        .arg("-xzf")
        .arg(archive.file_name().unwrap())
        .arg("-C")
        .arg(&dir)
        .status()
        .unwrap_or_else(|e| panic!("running tar to unpack {}: {e}", archive.display()));
    if !status.success() {
        panic!("unpacking {} failed", archive.display());
    }
    dir
}

/// Where downloaded engines are kept, shared by every project of the user:
/// `RUSTY_HERMES_CACHE_DIR`, else the platform cache directory. Falls back
/// to `OUT_DIR` when that cannot be created, as in sandboxed builds.
fn cache_dir() -> PathBuf {
    let home = env::var_os("HOME").map(PathBuf::from);
    let dir = if let Some(dir) = env::var_os(ENV_CACHE_DIR) {
        Some(PathBuf::from(dir))
    } else if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Caches/rusty_hermes"))
    } else if cfg!(windows) {
        env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("rusty_hermes"))
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".cache")))
            .map(|d| d.join("rusty_hermes"))
    };
    match dir {
        Some(dir) if fs::create_dir_all(&dir).is_ok() => dir,
        _ => PathBuf::from(env::var("OUT_DIR").unwrap()),
    }
}

fn sha256_file(path: &Path) -> String {
    let mut file =
        fs::File::open(path).unwrap_or_else(|e| panic!("opening {}: {e}", path.display()));
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether Rust links the C runtime statically (`-C target-feature=+crt-static`).
fn crt_static() -> bool {
    env::var("CARGO_CFG_TARGET_FEATURE")
        .is_ok_and(|features| features.split(',').any(|f| f == "crt-static"))
}

fn feature(name: &str) -> bool {
    env::var_os(format!("CARGO_FEATURE_{name}")).is_some()
}

/// Whether the `static-libstdcxx` feature applies: it links libstdc++
/// statically, so only where libstdc++ is the C++ runtime. Elsewhere (Apple's
/// libc++ is part of the OS, MSVC and WASI link theirs statically already) it
/// warns and does nothing.
fn static_libstdcxx(stdlib: Option<&str>) -> bool {
    if !feature("STATIC_LIBSTDCXX") {
        return false;
    }
    if stdlib == Some("stdc++") {
        return true;
    }
    println!(
        "cargo:warning=the `static-libstdcxx` feature has no effect on this target, \
         whose C++ runtime is not a dynamically linked libstdc++"
    );
    false
}

/// Links `libstdc++.a` into the final binary. The archive lives in the C++
/// compiler's private library directory, which rustc does not search, so ask
/// the compiler where it is. `-bundle` leaves it out of this crate's rlib and
/// passes it to the final link instead.
fn link_static_libstdcxx() {
    let compiler = cc::Build::new().cpp(true).get_compiler();
    let output = compiler
        .to_command()
        .arg("-print-file-name=libstdc++.a")
        .output()
        .unwrap_or_else(|e| panic!("running {}: {e}", compiler.path().display()));
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    // When the file is missing, the compiler echoes the bare name back.
    if !output.status.success() || !path.is_absolute() || !path.exists() {
        panic!(
            "the `static-libstdcxx` feature needs libstdc++.a, which {} could not find; \
             install the static libstdc++ package (for example libstdc++-<version>-dev \
             or libstdc++-static)",
            compiler.path().display()
        );
    }
    println!(
        "cargo:rustc-link-search=native={}",
        path.parent().unwrap().display()
    );
    println!("cargo:rustc-link-lib=static:-bundle=stdc++");
}

/// The C++ standard library to link on targets other than Apple and WASI,
/// chosen as the `cc` crate does for the binding: `CXXSTDLIB` (or its
/// target-specific forms) overrides it, and an empty value links none; by
/// default it is libc++ where that is the system C++ runtime and libstdc++
/// elsewhere. Set `CXXSTDLIB=c++` for toolchains that use libc++ on other
/// targets, such as clang with libc++ on musl.
fn cxx_stdlib(target_os: &str, target_env: &str) -> Option<String> {
    let target = env::var("TARGET").unwrap_or_default();
    let kind = if env::var("HOST").ok().as_deref() == Some(target.as_str()) {
        "HOST"
    } else {
        "TARGET"
    };
    let names = [
        format!("CXXSTDLIB_{target}"),
        format!("CXXSTDLIB_{}", target.replace(['-', '.'], "_")),
        format!("{kind}_CXXSTDLIB"),
        "CXXSTDLIB".to_string(),
    ];
    for name in &names {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if let Some(value) = names.iter().find_map(|name| env::var(name).ok()) {
        return (!value.is_empty()).then_some(value);
    }
    let stdlib = match (target_os, target_env) {
        (_, "msvc") => return None,
        ("freebsd" | "openbsd" | "aix", _) | ("linux", "ohos") => "c++",
        ("android", _) => "c++_shared",
        _ => "stdc++",
    };
    Some(stdlib.to_string())
}

/// The wasi-sdk installation used for `wasm32-wasip*` targets.
struct WasiSdk {
    /// Root of the SDK (`WASI_SDK_PATH`).
    path: PathBuf,
    /// The SDK's name for the target, such as `wasm32-wasip3`: the sysroot's
    /// library subdirectory and the prefix of its compiler drivers.
    triple: String,
    /// `p1`, `p2` or `p3`: selects the SDK's CMake toolchain file.
    target_env: String,
}

impl WasiSdk {
    fn detect() -> WasiSdk {
        let path = env::var_os("WASI_SDK_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                panic!(
                    "building libhermes-sys for a WASI target needs wasi-sdk 34 or later; \
                 set WASI_SDK_PATH to its installation directory"
                )
            });
        let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
        WasiSdk {
            triple: format!("wasm32-wasi{target_env}"),
            path,
            target_env,
        }
    }

    fn toolchain_file(&self) -> PathBuf {
        self.path
            .join("share/cmake")
            .join(format!("wasi-sdk-{}.cmake", self.target_env))
    }

    fn sysroot_lib(&self) -> PathBuf {
        self.path.join("share/wasi-sysroot/lib").join(&self.triple)
    }

    fn emulation_defines(&self) -> Vec<String> {
        WASI_EMULATED
            .iter()
            .map(|name| format!("-D_WASI_EMULATED_{}", name.to_uppercase().replace('-', "_")))
            .collect()
    }
}

/// A cross build needs `hermesc` and `shermes` for the build host, because
/// the engine compiles its internal JavaScript with them. Build the two into
/// a sibling directory and return the file that imports them into the target
/// configuration.
fn build_host_compilers(hermes_src_dir: &Path) -> PathBuf {
    let host = env::var("HOST").unwrap();
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap()).join("host");
    let mut config = Config::new(hermes_src_dir);
    config
        .out_dir(&out_dir)
        .target(&host)
        .host(&host)
        .profile("Release")
        .generator("Ninja")
        .define("HERMES_ENABLE_TEST_SUITE", "OFF")
        .define("HERMES_ENABLE_NAPI", "OFF")
        .define("HERMES_ENABLE_INTL", "OFF");
    config.build_target("hermesc").build();
    config.build_target("shermes").build();

    let host_build_dir = out_dir.join("build");
    // Expose the host compilers to dependent crates via
    // DEP_HERMES_HOST_BUILD_DIR, for example to precompile JavaScript.
    println!("cargo:host_build_dir={}", host_build_dir.display());
    host_build_dir.join("ImportHostCompilers.cmake")
}

/// Configure the engine for a single-threaded `wasm32-wasip*` target built
/// with wasi-sdk: interpreter only, no threads, wasm exception handling for
/// the JSI layer.
fn configure_wasi_engine(config: &mut Config, sdk: &WasiSdk, host_compilers: &Path) {
    let cflags = sdk.emulation_defines().join(" ");
    let cxxflags = format!("{cflags} {}", WASI_EH_FLAGS.join(" "));
    config
        .define("CMAKE_TOOLCHAIN_FILE", sdk.toolchain_file())
        .define("IMPORT_HOST_COMPILERS", host_compilers)
        // Compiles out the setjmp/longjmp that only shermes-compiled code
        // and the JIT use; neither runs on this target.
        .define("HERMES_SANDBOX_WASM", "ON")
        .define("HERMESVM_ALLOW_JIT", "0")
        // No threads: no Boost fibers, no concurrent GC, no llvh threading.
        .define("HERMES_ALLOW_BOOST_CONTEXT", "0")
        .define("HERMESVM_ALLOW_CONCURRENT_GC", "OFF")
        .define("LLVM_ENABLE_THREADS", "OFF")
        // Linear memory has no address-space reservation or inline asm, and
        // the stack bounds are unknown to the engine.
        .define("HERMESVM_ALLOW_CONTIGUOUS_HEAP", "OFF")
        .define("HERMESVM_ALLOW_INLINE_ASM", "OFF")
        .define("HERMESVM_INDIRECT_THREADING", "OFF")
        .define("HERMES_CHECK_NATIVE_STACK", "OFF")
        // The self-contained Unicode backend: no ICU or platform APIs.
        .define("HERMES_UNICODE_LITE", "ON")
        .define("HERMES_ENABLE_TEST_SUITE", "OFF")
        .define("HERMES_ENABLE_NAPI", "OFF")
        .define("CMAKE_C_FLAGS", &cflags)
        .define("CMAKE_CXX_FLAGS", &cxxflags);
}

fn env_bool(name: &str) -> bool {
    matches!(
        env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("yes") | Ok("on")
    )
}

/// A boolean environment variable: `Some` when it is set to a recognized
/// value, `None` when it is unset or empty.
fn env_flag(name: &str) -> Option<bool> {
    match env::var(name).ok()?.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        "" => None,
        other => panic!("{name}={other} is not a boolean; use 1 or 0"),
    }
}

/// Re-run when the Hermes checkout changes commit, without scanning the
/// whole source tree on every build.
fn emit_submodule_rerun(hermes_src: &Path) {
    let dot_git = hermes_src.join(".git");
    println!("cargo:rerun-if-changed={}", dot_git.display());
    let head = if dot_git.is_file() {
        // Submodule: ".git" is a file pointing at the real git dir.
        fs::read_to_string(&dot_git)
            .ok()
            .and_then(|s| {
                s.trim()
                    .strip_prefix("gitdir:")
                    .map(|p| p.trim().to_string())
            })
            .map(|p| hermes_src.join(p).join("HEAD"))
    } else {
        Some(dot_git.join("HEAD"))
    };
    if let Some(head) = head {
        println!("cargo:rerun-if-changed={}", head.display());
    }
    println!(
        "cargo:rerun-if-changed={}",
        hermes_src.join("CMakeLists.txt").display()
    );
}

/// Recursively walk a directory and yield all file paths.
fn walkdir(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                files.extend(walkdir(&path));
            } else {
                files.push(path);
            }
        }
    }
    files
}
