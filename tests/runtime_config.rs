//! Tests for runtime configuration, among the JSI APIs added in the 2026 Hermes
//! static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::sync::Arc;
#[cfg(not(target_family = "wasm"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusty_hermes::{CompilationMode, ReleaseUnused, Runtime, RuntimeConfig};

mod common;
use common::{QueueingLoop, enter_runtime_many_times, spin};

// -- runtime configuration ----------------------------------------------------

#[test]
fn hardened_config_disables_risky_features() {
    let rt = Runtime::with_config(RuntimeConfig::hardened()).unwrap();
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
    assert!(rt.eval("eval('1 + 1')").is_err());
    assert!(rt.eval("new Function('return 1')()").is_err());
    let missing = |name: &str| {
        rt.eval(&format!("typeof {name} === 'undefined'"))
            .unwrap()
            .as_bool()
    };
    assert_eq!(missing("Proxy"), Some(true));
    // `HermesInternal` is cut down to what the engine itself needs.
    assert_eq!(missing("HermesInternal.getRuntimeProperties"), Some(true));
    assert_eq!(missing("gc"), Some(true));

    // The default configuration has all of them.
    let rt = Runtime::new().unwrap();
    assert_eq!(rt.eval("eval('1 + 1')").unwrap().as_number(), Some(2.0));
    for name in ["Proxy", "HermesInternal.getRuntimeProperties", "gc"] {
        let v = rt.eval(&format!("typeof {name} === 'undefined'")).unwrap();
        assert_eq!(v.as_bool(), Some(false), "{name}");
    }
}

#[test]
fn hardened_config_can_be_adjusted() {
    let config = RuntimeConfig::hardened()
        .into_builder()
        .es6_proxy(true)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    let has_proxy = rt.eval("typeof Proxy === 'function'").unwrap();
    assert_eq!(has_proxy.as_bool(), Some(true));
    // The rest of the preset is kept.
    assert!(rt.eval("eval('1 + 1')").is_err());
}

#[test]
fn async_break_check_gates_time_limit() {
    // With the checks (the default), the time limit interrupts the loop.
    let rt = Runtime::new().unwrap();
    rt.watch_time_limit(20);
    let err = spin(&rt, 5_000).unwrap_err();
    assert!(err.to_string().contains("timed out"), "unexpected: {err}");
    rt.unwatch_time_limit();

    // Without them there is nowhere to interrupt, so the loop runs on.
    let config = RuntimeConfig::builder()
        .async_break_check_in_eval(false)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    rt.watch_time_limit(20);
    assert_eq!(spin(&rt, 300).unwrap().as_number(), Some(42.0));
    rt.unwatch_time_limit();
}

#[test]
fn test262_mode_is_visible_to_js() {
    let enabled = |test262: bool| {
        let config = RuntimeConfig::builder().test262(test262).build();
        let rt = Runtime::with_config(config).unwrap();
        rt.eval("HermesInternal.test262Enabled()")
            .unwrap()
            .as_bool()
    };
    assert_eq!(enabled(false), Some(false));
    assert_eq!(enabled(true), Some(true));
}

#[test]
fn compilation_modes_run_code() {
    for mode in [
        CompilationMode::Smart,
        CompilationMode::ForceEager,
        CompilationMode::ForceLazy,
    ] {
        let config = RuntimeConfig::builder().compilation_mode(mode).build();
        let rt = Runtime::with_config(config).unwrap();
        let v = rt.eval("function f(a) { return a * 2; } f(21)").unwrap();
        assert_eq!(v.as_number(), Some(42.0), "{mode:?}");
    }
}

#[test]
fn eval_knobs_run_code() {
    let config = RuntimeConfig::builder()
        .optimized_eval(true)
        .verify_eval_ir(true)
        .native_stack_gap(128 * 1024)
        .enable_sample_profiling(true)
        .track_io(true)
        .vm_experiment_flags(1 << 9)
        .jit_max_recompiles(0)
        .jit_recompile_threshold(8)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    let v = rt.eval("eval('var x = 40; x + 2')").unwrap();
    assert_eq!(v.as_number(), Some(42.0));
    // Deep recursion still ends in a RangeError rather than a crash.
    let v = rt
        .eval("function f() { f(); } try { f(); 'no' } catch (e) { e instanceof RangeError }")
        .unwrap();
    assert_eq!(v.as_bool(), Some(true));
}

#[test]
fn vm_experiment_flags_keep_idle_time_gc() {
    // Raw experiment flags do not clear the flag behind `idle_time_gc`.
    let config = RuntimeConfig::builder()
        .idle_time_gc(true)
        .vm_experiment_flags(1 << 9)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();
    enter_runtime_many_times(&rt);
    assert!(!event_loop.tasks.lock().unwrap().is_empty());
}

/// Allocate garbage and a retained array, forcing collections on the way.
fn churn(rt: &Runtime) {
    rt.eval(
        "var keep = []; \
         for (var i = 0; i < 200000; i++) { keep.push({ i: i, s: 'x' + i }); }",
    )
    .unwrap();
    rt.collect_garbage("test").unwrap();
    rt.eval("for (var i = 0; i < 200000; i++) { var o = { i: i }; } keep.length")
        .unwrap();
}

#[test]
fn gc_knobs_run_code() {
    for release_unused in [
        ReleaseUnused::None,
        ReleaseUnused::Old,
        ReleaseUnused::YoungOnFull,
        ReleaseUnused::YoungAlways,
    ] {
        let config = RuntimeConfig::builder()
            .occupancy_target(0.25)
            .release_unused(release_unused)
            .overwrite_dead_yg_objects(true)
            .build();
        let rt = Runtime::with_config(config).unwrap();
        churn(&rt);
        assert_eq!(rt.eval("keep[7].s === 'x7'").unwrap().as_bool(), Some(true));
    }

    // Out-of-range occupancy targets are clamped rather than passed on.
    for target in [0.0, -1.0, 7.5, f64::NAN, f64::INFINITY] {
        let config = RuntimeConfig::builder().occupancy_target(target).build();
        let rt = Runtime::with_config(config).unwrap();
        churn(&rt);
    }
}

#[test]
fn alloc_in_old_gen_until_tti() {
    let config = RuntimeConfig::builder()
        .alloc_in_young(false)
        .revert_to_yg_at_tti(true)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    churn(&rt);
    rt.eval("HermesInternal.ttiReached()").unwrap();
    churn(&rt);
    assert_eq!(rt.eval("keep.length").unwrap().as_number(), Some(200000.0));
}

#[test]
fn gc_tripwire_fires_once_over_the_limit() {
    let fired = Arc::new(AtomicUsize::new(0));
    let counter = fired.clone();
    let config = RuntimeConfig::builder()
        .gc_tripwire(1 << 20, move |_ctx| {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .build();
    let rt = Runtime::with_config(config).unwrap();
    assert_eq!(fired.load(Ordering::SeqCst), 0);
    churn(&rt);
    assert_eq!(fired.load(Ordering::SeqCst), 1);
    // The tripwire is one-shot.
    churn(&rt);
    churn(&rt);
    assert_eq!(fired.load(Ordering::SeqCst), 1);
}

#[test]
fn gc_tripwire_stays_quiet_under_the_limit() {
    let fired = Arc::new(AtomicUsize::new(0));
    let counter = fired.clone();
    let config = RuntimeConfig::builder()
        .gc_tripwire(1 << 30, move |_ctx| {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .build();
    let rt = Runtime::with_config(config).unwrap();
    churn(&rt);
    assert_eq!(fired.load(Ordering::SeqCst), 0);
}

/// Counts how many times it was dropped.
struct DropCounter(Arc<AtomicUsize>);

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn gc_tripwire_callback_is_freed_with_the_runtime() {
    let drops = Arc::new(AtomicUsize::new(0));

    // Owned by the runtime once one is created.
    let guard = DropCounter(drops.clone());
    let config = RuntimeConfig::builder()
        .gc_tripwire(1 << 20, move |_ctx| {
            let _ = &guard;
        })
        .build();
    let rt = Runtime::with_config(config).unwrap();
    churn(&rt);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(rt);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // Owned by the configuration until then; a replaced callback is freed.
    let first = DropCounter(drops.clone());
    let second = DropCounter(drops.clone());
    let builder = RuntimeConfig::builder().gc_tripwire(1, move |_ctx| {
        let _ = &first;
    });
    let builder = builder.gc_tripwire(1, move |_ctx| {
        let _ = &second;
    });
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    drop(builder.build());
    assert_eq!(drops.load(Ordering::SeqCst), 3);
}

#[cfg(panic = "unwind")]
#[test]
fn gc_tripwire_panic_does_not_unwind_into_the_engine() {
    let fired = Arc::new(AtomicUsize::new(0));
    let counter = fired.clone();
    let config = RuntimeConfig::builder()
        .gc_tripwire(1 << 20, move |_ctx| {
            counter.fetch_add(1, Ordering::SeqCst);
            panic!("tripwire panic");
        })
        .build();
    let rt = Runtime::with_config(config).unwrap();
    churn(&rt);
    assert_eq!(fired.load(Ordering::SeqCst), 1);
    // The runtime is still usable.
    assert_eq!(rt.eval("keep.length").unwrap().as_number(), Some(200000.0));
}

// wasmtime does not preopen the temporary directory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn gc_tripwire_snapshot() {
    let path = std::env::temp_dir().join(format!("rusty_hermes_tripwire_{}", std::process::id()));
    let path_str = path.to_str().unwrap().to_string();
    let result = Arc::new(Mutex::new(None));
    let slot = result.clone();
    let config = RuntimeConfig::builder()
        .gc_tripwire(1 << 20, move |ctx| {
            *slot.lock().unwrap() = Some(ctx.create_snapshot_to_file(&path_str));
        })
        .build();
    let rt = Runtime::with_config(config).unwrap();
    churn(&rt);
    let result = result.lock().unwrap().take().expect("tripwire fired");
    if cfg!(feature = "memory-instrumentation") {
        result.unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 0);
    } else {
        assert!(result.is_err());
    }
    let _ = std::fs::remove_file(&path);
}
