//! Tests for the sampling profiler, among the JSI APIs added in the 2026 Hermes
//! static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

#[cfg(not(target_family = "wasm"))]
use std::sync::Mutex;

use rusty_hermes::Runtime;

mod common;
#[cfg(not(target_family = "wasm"))]
use common::spin;

#[test]
fn sampling_profiler_rejects_invalid_rates() {
    // Hermes divides by the rate without checking it, so these never reach
    // the engine, whether or not it has a profiler.
    let rates = [
        0.0,
        -0.0,
        -100.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MIN_POSITIVE / 8.0,
    ];
    for hz in rates {
        assert!(
            Runtime::enable_sampling_profiler_with_rate(hz).is_err(),
            "{hz}"
        );
    }
}

/// Serializes the tests that turn the sampling profiler on and off. It is
/// process-wide, so a test running in parallel would otherwise change the
/// rate of, or stop, the sampling another test is measuring.
#[cfg(not(target_family = "wasm"))]
static SAMPLING_PROFILER: Mutex<()> = Mutex::new(());

#[cfg(not(target_family = "wasm"))]
fn lock_sampling_profiler() -> std::sync::MutexGuard<'static, ()> {
    SAMPLING_PROFILER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Profile a fixed amount of busy work at `hz` and return the trace size.
#[cfg(not(target_family = "wasm"))]
fn sampled_trace_len(rt: &Runtime, hz: f64) -> u64 {
    Runtime::enable_sampling_profiler_with_rate(hz).unwrap();
    rt.register_for_profiling();
    rt.eval(
        "var end = Date.now() + 300; var s = 0; \
         while (Date.now() < end) { for (var i = 0; i < 1000; i++) { s += i; } } s",
    )
    .unwrap();
    let path = std::env::temp_dir().join(format!(
        "rusty_hermes_rate_trace_{}_{hz}.json",
        std::process::id()
    ));
    Runtime::dump_sampled_trace_to_file(path.to_str().unwrap()).unwrap();
    rt.unregister_for_profiling();
    Runtime::disable_sampling_profiler();
    let len = std::fs::metadata(&path).unwrap().len();
    std::fs::remove_file(&path).unwrap();
    len
}

// The profiler is process-wide, so one test covers every rate. It needs
// signals and a sampling thread, and writes to the temporary directory,
// which wasmtime does not preopen.
#[cfg(not(target_family = "wasm"))]
#[test]
fn sampling_profiler_honors_the_rate() {
    let _profiler = lock_sampling_profiler();
    let slow = sampled_trace_len(&Runtime::new().unwrap(), 1.0);
    let fast = sampled_trace_len(&Runtime::new().unwrap(), 1000.0);
    assert!(slow > 0);
    assert!(fast > slow, "1000 Hz trace ({fast}) vs 1 Hz trace ({slow})");
}

#[cfg(target_family = "wasm")]
#[test]
fn sampling_profiler_with_rate_is_unavailable_on_wasm() {
    assert!(Runtime::enable_sampling_profiler_with_rate(100.0).is_err());
    Runtime::disable_sampling_profiler();
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn sampled_traces_are_returned_as_strings() {
    let _profiler = lock_sampling_profiler();
    let rt = Runtime::new().unwrap();
    // Not registered for profiling yet.
    assert!(rt.sampled_trace_to_devtools_json().is_err());
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));

    rt.register_for_profiling();
    Runtime::enable_sampling_profiler().unwrap();
    spin(&rt, 100).unwrap();
    Runtime::disable_sampling_profiler();

    let devtools = rt.sampled_trace_to_devtools_json().unwrap();
    let parsed = rt.create_value_from_json(&devtools).unwrap();
    let profile = parsed.into_object().unwrap();
    for key in ["nodes", "samples", "timeDeltas"] {
        assert!(profile.has(key).unwrap(), "missing {key} in {devtools}");
    }

    let trace = Runtime::dump_sampled_trace().unwrap();
    assert!(rt.create_value_from_json(&trace).unwrap().is_object());
    rt.unregister_for_profiling();
}

#[cfg(target_family = "wasm")]
#[test]
fn sampled_traces_fail_without_the_profiler() {
    let rt = Runtime::new().unwrap();
    assert!(rt.sampled_trace_to_devtools_json().is_err());
    assert!(Runtime::dump_sampled_trace().is_err());
}
