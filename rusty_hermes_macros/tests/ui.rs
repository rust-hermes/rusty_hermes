//! Compile-fail tests for the `#[hermes_op]` and derive diagnostics. They live in the
//! macros crate so they do not need the engine to be built.
#[test]
fn ui() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}
