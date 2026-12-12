use cmake::Config;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Static archives from the Hermes build that we link. `hermesvm_a` is an
/// aggregate of every object library the VM needs (including the compiler),
/// so the separate `hermescompiler` archive would only duplicate symbols.
const LINK_ARCHIVES: &[&str] = &["hermesvm_a", "jsi", "boost_context"];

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
];
const BINDING_HEADERS: &[&str] = &["src/binding.hpp", "src/binding_internal.hpp"];

fn main() {
    let hermes_src_dir = "hermes";
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let hermes_src = manifest_dir.join(hermes_src_dir);

    println!("cargo:rerun-if-changed=build.rs");
    for file in BINDING_SOURCES.iter().chain(BINDING_HEADERS) {
        println!("cargo:rerun-if-changed={file}");
    }
    println!("cargo:rerun-if-env-changed=HERMES_DEBUG");
    println!("cargo:rerun-if-env-changed=WASI_SDK_PATH");
    emit_submodule_rerun(&hermes_src);

    // The layout test in tests/ffi_mirror.rs compiles a probe for the same
    // target with the `cc` crate, which needs to be told what that is.
    for var in ["TARGET", "HOST"] {
        println!(
            "cargo:rustc-env=LIBHERMES_SYS_{var}={}",
            env::var(var).unwrap()
        );
    }

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_vendor = env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let windows = target_os == "windows";
    let msvc = windows && target_env == "msvc";
    let wasi = (target_os == "wasi").then(WasiSdk::detect);

    // Build Hermes via cmake, targeting hermesvm_a (static VM with compiler).
    // All libraries are built as static archives.
    //
    // The engine is always built optimized: a Debug Hermes is roughly an
    // order of magnitude slower and enables slow assertions. Set HERMES_DEBUG=1
    // (or enable the `hermes-debug` feature) to get a Debug engine.
    let debug_engine =
        env::var_os("CARGO_FEATURE_HERMES_DEBUG").is_some() || env_bool("HERMES_DEBUG");
    let profile = if debug_engine {
        "Debug"
    } else {
        "RelWithDebInfo"
    };

    let mut config = Config::new(hermes_src_dir);
    config
        .build_target("hermesvm_a")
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
    if env::var_os("CARGO_FEATURE_MEMORY_INSTRUMENTATION").is_some() {
        config.define("HERMES_MEMORY_INSTRUMENTATION", "ON");
    }

    // Intl (ECMA-402). Hermes only ships native Intl backends for Apple and
    // Android; the `intl` feature enables it where supported.
    let intl = env::var_os("CARGO_FEATURE_INTL").is_some();
    if intl {
        if target_vendor == "apple" {
            config.define("HERMES_ENABLE_INTL", "ON");
        } else {
            println!(
                "cargo:warning=the `intl` feature is only supported on Apple platforms; \
                 building without Intl"
            );
        }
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
        // compiler caches such as sccache can cache the compiles.
        config
            .define("CMAKE_POLICY_DEFAULT_CMP0141", "NEW")
            .define("CMAKE_MSVC_DEBUG_INFORMATION_FORMAT", "Embedded");
    }

    if windows {
        // The Node-API test addons do not configure with Ninja on Windows:
        // two of them produce the same import library. Nothing here uses
        // Node-API.
        config
            .define("HERMES_ENABLE_TEST_SUITE", "OFF")
            .define("HERMES_ENABLE_NAPI", "OFF");
    }

    if let Some(sdk) = &wasi {
        let host_compilers = build_host_compilers(hermes_src_dir);
        configure_wasi_engine(&mut config, sdk, &host_compilers);
    } else if windows && !cfg!(windows) {
        // Cross build from another system, such as with MinGW.
        let host_compilers = build_host_compilers(hermes_src_dir);
        config.define("IMPORT_HOST_COMPILERS", host_compilers);
    }

    let hermes_build = config.build();
    let hermes_build_dir = format!("{}/build", hermes_build.display());

    // Expose the build directory to dependent crates via DEP_HERMES_BUILD_DIR.
    println!("cargo:build_dir={}", hermes_build_dir);

    // Compile our C++ binding layer with the cc crate.
    let mut binding = cc::Build::new();
    binding
        .cpp(true)
        .files(BINDING_SOURCES)
        .include(hermes_src.join("API"))
        .include(hermes_src.join("API/jsi"))
        .include(hermes_src.join("public"))
        .include(hermes_src.join("include"))
        .include("src");
    if msvc {
        // Hermes requires C++20 from MSVC, for designated initializers.
        // Without /EHsc exceptions are still caught, but unwinding skips
        // the destructors of locals. RTTI is on by default.
        binding.std("c++20").flag("/EHsc");
    } else {
        binding.std("c++17").flag("-fexceptions").flag("-frtti");
    }
    if let Some(sdk) = &wasi {
        for define in sdk.emulation_defines() {
            binding.flag(&define);
        }
        for flag in WASI_EH_FLAGS {
            binding.flag(flag);
        }
    }
    binding.compile("hermes_binding");

    // Link the archives we need. Static archives don't embed transitive
    // dependencies, so search directories are discovered by walking the build.
    let build_path = PathBuf::from(&hermes_build_dir);
    let mut search_dirs = HashSet::new();
    let mut linked = HashSet::new();

    // MSVC names a static library `<name>.lib`, everything else
    // `lib<name>.a`.
    let archive_ext = if msvc { "lib" } else { "a" };
    for entry in walkdir(&build_path) {
        if entry.extension().is_some_and(|ext| ext == archive_ext) {
            let stem = entry.file_stem().unwrap().to_str().unwrap();
            let name = if msvc {
                stem
            } else {
                stem.strip_prefix("lib").unwrap_or(stem)
            };
            if !LINK_ARCHIVES.contains(&name) {
                continue;
            }
            let dir = entry.parent().unwrap();
            if search_dirs.insert(dir.to_path_buf()) {
                println!("cargo:rustc-link-search=native={}", dir.display());
            }
            if linked.insert(name.to_string()) {
                println!("cargo:rustc-link-lib=static={}", name);
            }
        }
    }
    if !linked.contains("hermesvm_a") {
        panic!(
            "the hermesvm_a static library was not produced by the Hermes build in \
             {hermes_build_dir}"
        );
    }

    // Link system libraries.
    if let Some(sdk) = &wasi {
        let lib = sdk.sysroot_lib();
        // The exceptions-enabled C++ runtime lives in its own subdirectory
        // of the sysroot, which holds nothing else, so it is searched as is.
        println!(
            "cargo:rustc-link-search=native={}",
            lib.join("eh").display()
        );
        for name in ["c++", "c++abi", "unwind"] {
            println!("cargo:rustc-link-lib=static={name}");
        }
        // The emulation libraries sit next to the SDK's libc. Searching that
        // directory would also resolve `-lc` to the SDK's libc ahead of the
        // one rustc bundles, whose crt1 only links against its own, so copy
        // just the four archives next to the binding, where cc already
        // points the linker.
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        for name in WASI_EMULATED {
            let file = format!("libwasi-emulated-{name}.a");
            fs::copy(lib.join(&file), out_dir.join(&file))
                .unwrap_or_else(|e| panic!("copying {file} from the wasi-sdk sysroot: {e}"));
            println!("cargo:rustc-link-lib=static=wasi-emulated-{name}");
        }
    } else if target_vendor == "apple" {
        println!("cargo:rustc-link-lib=c++");
        // Hermes's Unicode support (PlatformUnicodeCF) uses CoreFoundation.
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        if intl {
            // PlatformIntlApple is Objective-C++ on top of Foundation.
            println!("cargo:rustc-link-lib=framework=Foundation");
        }
    } else if let Some(stdlib) = cxx_stdlib(&target_os, &target_env) {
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
fn build_host_compilers(hermes_src_dir: &str) -> PathBuf {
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

/// Whether Rust links the C runtime statically (`-C target-feature=+crt-static`).
fn crt_static() -> bool {
    env::var("CARGO_CFG_TARGET_FEATURE")
        .is_ok_and(|features| features.split(',').any(|f| f == "crt-static"))
}

fn env_bool(name: &str) -> bool {
    matches!(
        env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("yes") | Ok("on")
    )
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
