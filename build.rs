fn main() {
    // Hermes is linked statically by libhermes-sys; nothing to do here. The
    // sys crate exposes its build directory as DEP_HERMES_BUILD_DIR for
    // crates that need it.
    println!("cargo:rerun-if-changed=build.rs");
}
