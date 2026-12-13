//! Compiles the C++ JSI harness (cpp/jsi_bench.cpp) against the Hermes build
//! that libhermes-sys produced, and records where that build is so the
//! `octane` binary can build the stock `hermes` tool in it.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=cpp/jsi_bench.cpp");

    // Only set when libhermes-sys built Hermes from source (the default in a
    // checkout), not with a prebuilt engine. Only `octane` needs it, to
    // build the `hermes` tool, and says so when it is missing.
    let build_dir = env::var("DEP_HERMES_BUILD_DIR").unwrap_or_default();
    println!("cargo:rustc-env=RHB_HERMES_BUILD_DIR={build_dir}");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let hermes = manifest.join("../libhermes-sys/hermes");
    println!("cargo:rustc-env=RHB_HERMES_SRC_DIR={}", hermes.display());

    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .file("cpp/jsi_bench.cpp")
        .include(hermes.join("API"))
        .include(hermes.join("API/jsi"))
        .include(hermes.join("public"))
        .include(hermes.join("include"));
    // The same language settings as the binding in libhermes-sys.
    if msvc {
        build.std("c++20").flag("/EHsc");
    } else {
        build.std("c++17").flag("-fexceptions").flag("-frtti");
    }
    // The Hermes archives are linked by libhermes-sys, after this one.
    build.compile("rhb_jsi_bench");
}
