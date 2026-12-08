use cmake::Config;
use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Static archives from the Hermes build that we link. `hermesvm_a` is an
/// aggregate of every object library the VM needs (including the compiler),
/// so the separate `hermescompiler` archive would only duplicate symbols.
const LINK_ARCHIVES: &[&str] = &["hermesvm_a", "jsi", "boost_context"];

fn main() {
    let hermes_src_dir = "hermes";
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let hermes_src = manifest_dir.join(hermes_src_dir);

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/binding.cc");
    println!("cargo:rerun-if-changed=src/binding.hpp");
    println!("cargo:rerun-if-env-changed=HERMES_DEBUG");
    emit_submodule_rerun(&hermes_src);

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
        .configure_arg("-G Ninja")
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
        if cfg!(target_vendor = "apple") {
            config.define("HERMES_ENABLE_INTL", "ON");
        } else {
            println!(
                "cargo:warning=the `intl` feature is only supported on Apple platforms; \
                 building without Intl"
            );
        }
    }

    let hermes_build = config.build();
    let hermes_build_dir = format!("{}/build", hermes_build.display());

    // Expose the build directory to dependent crates via DEP_HERMES_BUILD_DIR.
    println!("cargo:build_dir={}", hermes_build_dir);

    // Compile our C++ binding layer with the cc crate.
    cc::Build::new()
        .cpp(true)
        .file("src/binding.cc")
        .include(hermes_src.join("API"))
        .include(hermes_src.join("API/jsi"))
        .include(hermes_src.join("public"))
        .include(hermes_src.join("include"))
        .include("src")
        .flag("-std=c++17")
        .flag("-fexceptions")
        .flag("-frtti")
        .compile("hermes_binding");

    // Link the archives we need. Static archives don't embed transitive
    // dependencies, so search directories are discovered by walking the build.
    let build_path = PathBuf::from(&hermes_build_dir);
    let mut search_dirs = HashSet::new();
    let mut linked = HashSet::new();

    for entry in walkdir(&build_path) {
        if entry.extension().is_some_and(|ext| ext == "a") {
            let stem = entry.file_stem().unwrap().to_str().unwrap();
            let name = stem.strip_prefix("lib").unwrap_or(stem);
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
        panic!("libhermesvm_a.a was not produced by the Hermes build in {hermes_build_dir}");
    }

    // Link system libraries.
    if cfg!(target_vendor = "apple") {
        println!("cargo:rustc-link-lib=c++");
        // Hermes's Unicode support (PlatformUnicodeCF) uses CoreFoundation.
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        if intl {
            // PlatformIntlApple is Objective-C++ on top of Foundation.
            println!("cargo:rustc-link-lib=framework=Foundation");
        }
    } else {
        println!("cargo:rustc-link-lib=stdc++");
        // Hermes's Unicode support (PlatformUnicodeICU) uses ICU on Linux.
        println!("cargo:rustc-link-lib=icuuc");
        println!("cargo:rustc-link-lib=icui18n");
        println!("cargo:rustc-link-lib=icudata");
    }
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
