//! Tests for reading the code coverage profiler's results.
//!
//! The profiler's enable flag is process-wide, so this file holds a single
//! test: other tests in the same binary would race on the flag.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{ExecutedFunction, Runtime, RuntimeConfig};

fn named(name: &str) -> Runtime {
    Runtime::with_config(RuntimeConfig::builder().gc_name(name).build()).unwrap()
}

fn from<'a>(executed: &'a [ExecutedFunction], source: &str) -> Vec<&'a ExecutedFunction> {
    executed.iter().filter(|f| f.source == source).collect()
}

#[test]
fn executed_functions_reports_what_ran() {
    // Code run before the profiler is enabled is not recorded.
    let before = named("coverage-before");
    before
        .eval_with_url("function early() {} early();", "before.js")
        .unwrap();

    Runtime::enable_code_coverage_profiler();
    let rt = named("coverage-main");
    let other = named("coverage-other");
    // The URL contains ':' to check that only the first two separate fields.
    rt.eval_with_url(
        "function used() { return 1; }\nfunction unused() {}\nused(); used();",
        "file:///dir/main:1.js",
    )
    .unwrap();
    other.eval_with_url("1 + 1", "other.js").unwrap();
    Runtime::disable_code_coverage_profiler();

    // Disabling stops the recording.
    rt.eval_with_url("function late() {} late();", "late.js")
        .unwrap();

    let executed = Runtime::executed_functions().unwrap();

    // Global code and `used`, each once; `unused` never ran.
    let main = from(&executed["coverage-main"], "file:///dir/main:1.js");
    assert_eq!(main.len(), 2, "{main:?}");
    assert!(main.iter().all(|f| f.segment_id == 0));
    assert_ne!(main[0].virtual_offset, main[1].virtual_offset);

    // Each runtime is reported under its own GC name.
    let other_fns = &executed["coverage-other"];
    assert_eq!(from(other_fns, "other.js").len(), 1);
    assert!(from(other_fns, "file:///dir/main:1.js").is_empty());

    assert!(from(&executed["coverage-main"], "late.js").is_empty());
    assert!(from(&executed["coverage-before"], "before.js").is_empty());

    // This crate's helper script is left out.
    assert!(
        executed
            .values()
            .flatten()
            .all(|f| !f.source.contains("rusty_hermes")),
        "{executed:?}"
    );

    // A runtime's record ends with the runtime.
    drop(other);
    assert!(
        !Runtime::executed_functions()
            .unwrap()
            .contains_key("coverage-other")
    );
}
