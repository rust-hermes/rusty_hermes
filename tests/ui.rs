//! Compile-fail tests for the `#[hermes_op]` diagnostics.
#[test]
fn ui() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/*.rs");
}
