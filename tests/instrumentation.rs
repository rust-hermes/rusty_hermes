//! Tests for the `jsi::Instrumentation` wrappers: GC stats, heap snapshots to
//! a writer, heap sampling and heap object tracking.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{Runtime, RuntimeConfig};

/// Allocate enough garbage and survivors for the heap profilers to see.
#[cfg_attr(not(feature = "memory-instrumentation"), allow(dead_code))]
const ALLOCATE: &str = "
    globalThis.kept = [];
    function make(i) { return { index: i, half: i + 0.5, label: 'item-' + i }; }
    for (var i = 0; i < 5000; i++) kept.push(make(i));
";

// -- GC stats -----------------------------------------------------------------

#[test]
fn recorded_gc_stats_returns_what_was_recorded() {
    let config = RuntimeConfig::builder().record_gc_stats(true).build();
    let rt = Runtime::with_config(config).unwrap();
    rt.eval("var xs = []; for (var i = 0; i < 1000; i++) xs.push({ i: i })")
        .unwrap();
    rt.collect_garbage("instrumentation-test").unwrap();

    let stats = rt.recorded_gc_stats().unwrap();
    assert!(stats.starts_with("GC stats:\n{"), "{stats}");
    // The pretty-printed JSON object ends at the first unindented brace (a
    // debug engine appends more text). It carries the documented outermost
    // fields and has counted the collection requested above.
    let start = stats.find('{').unwrap();
    let end = stats.find("\n}").unwrap() + 2;
    let doc = rt.create_value_from_json(&stats[start..end]).unwrap();
    rt.global().set("doc", doc).unwrap();
    let check = |expr: &str| rt.eval(expr).unwrap().as_bool().unwrap();
    assert!(check("doc.type === 'hermes'"), "{stats}");
    assert!(check("typeof doc.version === 'number'"), "{stats}");
    assert!(check("doc.general.numCollections >= 1"), "{stats}");
    assert!(check("doc.heapInfo['Allocated bytes'] > 0"), "{stats}");
}

#[test]
fn recorded_gc_stats_is_empty_without_recording() {
    let rt = Runtime::new().unwrap();
    rt.collect_garbage("test").unwrap();
    assert_eq!(rt.recorded_gc_stats().unwrap(), "");
}

// -- methods the engine does not support --------------------------------------

// Each unsupported feature in its own test, so a failure names the call.

#[test]
fn unsupported_bridge_traffic_trace_reports_an_error() {
    let rt = Runtime::new().unwrap();
    let err = rt.flush_and_disable_bridge_traffic_trace().unwrap_err();
    assert!(err.to_string().contains("TracingRuntime"), "{err}");
    // The error leaves the runtime usable.
    assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
}

#[test]
fn unsupported_basic_block_profile_reports_an_error() {
    let rt = Runtime::new().unwrap();
    let err = rt
        .write_basic_block_profile_trace_to_file("unused.trace")
        .unwrap_err();
    assert!(err.to_string().contains("hermes.profiler=BB"), "{err}");
    assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
}

#[test]
fn unsupported_opcode_stats_report_an_error() {
    let rt = Runtime::new().unwrap();
    let mut out = Vec::new();
    let err = rt.dump_opcode_stats(&mut out).unwrap_err();
    assert!(err.to_string().contains("hermes.profiler=OPCODE"), "{err}");
    assert!(out.is_empty());
    assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
}

#[test]
fn unsupported_profiler_symbols_report_an_error() {
    let rt = Runtime::new().unwrap();
    let err = rt
        .dump_profiler_symbols_to_file("unused.symbols")
        .unwrap_err();
    assert!(err.to_string().contains("hermes.profiler=EXTERN"), "{err}");
    assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
}

#[test]
fn stopping_what_was_not_started_is_an_error() {
    let rt = Runtime::new().unwrap();
    let mut out = Vec::new();
    let err = rt.stop_heap_sampling(&mut out).unwrap_err();
    assert!(err.to_string().contains("not active"), "{err}");
    assert!(out.is_empty());

    let err = rt.stop_tracking_heap_object_stack_traces().unwrap_err();
    assert!(err.to_string().contains("not tracked"), "{err}");
    assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
}

// -- without memory instrumentation -------------------------------------------

#[cfg(not(feature = "memory-instrumentation"))]
mod without_memory_instrumentation {
    use std::rc::Rc;

    use rusty_hermes::{HeapSnapshotOptions, Runtime};

    const NOT_BUILT: &str = "memory instrumentation";

    #[test]
    fn heap_profilers_report_an_error() {
        let rt = Runtime::new().unwrap();

        let mut out = Vec::new();
        let err = rt
            .write_heap_snapshot(&mut out, HeapSnapshotOptions::new())
            .unwrap_err();
        assert!(err.to_string().contains(NOT_BUILT), "{err}");
        assert!(out.is_empty());

        let err = rt.start_heap_sampling(1024).unwrap_err();
        assert!(err.to_string().contains(NOT_BUILT), "{err}");
        // Sampling did not start, so there is nothing to stop.
        assert!(rt.stop_heap_sampling(&mut out).is_err());

        assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
    }

    #[test]
    fn tracking_callback_is_dropped_when_starting_fails() {
        let rt = Runtime::new().unwrap();
        let token = Rc::new(());
        let held = token.clone();
        let err = rt
            .start_tracking_heap_object_stack_traces(move |_, _, _| {
                let _ = &held;
            })
            .unwrap_err();
        assert!(err.to_string().contains(NOT_BUILT), "{err}");
        assert_eq!(Rc::strong_count(&token), 1);
        assert!(rt.stop_tracking_heap_object_stack_traces().is_err());
    }
}

// -- with memory instrumentation ----------------------------------------------

#[cfg(feature = "memory-instrumentation")]
mod with_memory_instrumentation {
    use std::cell::{Cell, RefCell};
    use std::io;
    use std::rc::Rc;
    use std::time::Duration;

    use rusty_hermes::{HeapSnapshotOptions, HeapStatsUpdate, Runtime};

    use super::ALLOCATE;

    fn snapshot(rt: &Runtime, options: HeapSnapshotOptions) -> String {
        let mut out = Vec::new();
        rt.write_heap_snapshot(&mut out, options).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// Parse `json` with the engine and evaluate `expr` against it as `doc`.
    fn query_json(json: &str, expr: &str) -> f64 {
        let rt = Runtime::new().unwrap();
        let doc = rt.create_value_from_json(json).unwrap();
        rt.global().set("doc", doc).unwrap();
        rt.eval(expr).unwrap().as_number().unwrap()
    }

    #[test]
    fn heap_snapshot_to_writer() {
        let rt = Runtime::new().unwrap();
        rt.eval(ALLOCATE).unwrap();
        let json = snapshot(&rt, HeapSnapshotOptions::new());
        // A complete Chrome heap snapshot: it parses, and the node array
        // matches the node count in its header.
        let nodes = query_json(&json, "doc.snapshot.node_count");
        assert!(nodes > 5000.0, "node_count={nodes}");
        let per_node = query_json(&json, "doc.snapshot.meta.node_fields.length");
        assert_eq!(query_json(&json, "doc.nodes.length"), nodes * per_node);
    }

    #[test]
    fn heap_snapshot_captures_numeric_values_on_request() {
        let rt = Runtime::new().unwrap();
        rt.eval(ALLOCATE).unwrap();
        let count_numbers = "
            (function () {
                var meta = doc.snapshot.meta;
                var width = meta.node_fields.length;
                var typeAt = meta.node_fields.indexOf('type');
                var number = meta.node_types[0].indexOf('number');
                var n = 0;
                for (var i = typeAt; i < doc.nodes.length; i += width)
                    if (doc.nodes[i] === number) n++;
                return n;
            })()";
        let plain = snapshot(&rt, HeapSnapshotOptions::new());
        let numeric = snapshot(&rt, HeapSnapshotOptions::new().capture_numeric_value(true));
        let plain = query_json(&plain, count_numbers);
        let numeric = query_json(&numeric, count_numbers);
        assert!(numeric >= plain + 5000.0, "plain={plain} numeric={numeric}");
    }

    // The engine shares a stream between all snapshots in the process; the
    // binding has to keep them apart.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn heap_snapshots_of_different_runtimes_in_parallel() {
        let threads: Vec<_> = (0..4)
            .map(|i| {
                std::thread::spawn(move || {
                    let rt = Runtime::new().unwrap();
                    rt.eval(ALLOCATE).unwrap();
                    let path = std::env::temp_dir().join(format!(
                        "rusty_hermes_{}_parallel_{i}.heapsnapshot",
                        std::process::id()
                    ));
                    for _ in 0..3 {
                        assert!(snapshot(&rt, HeapSnapshotOptions::new()).len() > 1000);
                        rt.create_heap_snapshot(path.to_str().unwrap()).unwrap();
                    }
                    let _ = std::fs::remove_file(path);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    // wasmtime does not preopen the temporary directory.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn heap_snapshot_to_file_with_options() {
        let rt = Runtime::new().unwrap();
        rt.eval(ALLOCATE).unwrap();
        let path = std::env::temp_dir().join(format!(
            "rusty_hermes_{}_options.heapsnapshot",
            std::process::id()
        ));
        rt.create_heap_snapshot_with_options(
            path.to_str().unwrap(),
            HeapSnapshotOptions::new().capture_numeric_value(true),
        )
        .unwrap();
        let on_disk = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(path);
        assert!(query_json(&on_disk, "doc.snapshot.node_count") > 5000.0);
    }

    /// Accepts `budget` bytes, then fails.
    struct FailingWriter {
        budget: usize,
        calls_after_failure: Rc<Cell<usize>>,
        failed: bool,
    }

    impl io::Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.failed {
                self.calls_after_failure
                    .set(self.calls_after_failure.get() + 1);
            }
            if buf.len() > self.budget {
                self.failed = true;
                return Err(io::Error::other("disk full"));
            }
            self.budget -= buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn heap_snapshot_reports_a_failing_writer() {
        let rt = Runtime::new().unwrap();
        rt.eval(ALLOCATE).unwrap();
        let calls_after_failure = Rc::new(Cell::new(0));
        let writer = FailingWriter {
            budget: 1000,
            calls_after_failure: calls_after_failure.clone(),
            failed: false,
        };
        let err = rt
            .write_heap_snapshot(writer, HeapSnapshotOptions::new())
            .unwrap_err();
        assert!(err.to_string().contains("disk full"), "{err}");
        assert_eq!(calls_after_failure.get(), 0);
        // The runtime is unaffected and has no stale error.
        assert_eq!(rt.eval("kept.length").unwrap().as_number(), Some(5000.0));
        assert!(snapshot(&rt, HeapSnapshotOptions::new()).len() > 1000);
    }

    struct PanickingWriter;

    impl io::Write for PanickingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            panic!("writer exploded");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Catching the panic needs unwinding, which wasm32-wasip2 does not have.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn heap_snapshot_resumes_a_writer_panic_outside_the_engine() {
        let rt = Runtime::new().unwrap();
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = rt.write_heap_snapshot(PanickingWriter, HeapSnapshotOptions::new());
        }))
        .unwrap_err();
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"writer exploded"));
        assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
        assert!(snapshot(&rt, HeapSnapshotOptions::new()).len() > 1000);
    }

    #[test]
    fn heap_sampling_produces_a_profile() {
        let rt = Runtime::new().unwrap();
        rt.start_heap_sampling(256).unwrap();
        rt.eval_with_url(ALLOCATE, "allocate.js").unwrap();
        let mut out = Vec::new();
        rt.stop_heap_sampling(&mut out).unwrap();
        let json = String::from_utf8(out).unwrap();

        // A Chrome sampling heap profile: a call tree and the samples in it.
        assert!(query_json(&json, "doc.samples.length") > 0.0, "{json}");
        assert_eq!(
            query_json(
                &json,
                "typeof doc.head.callFrame.functionName === 'string' ? 1 : 0"
            ),
            1.0
        );
        assert!(json.contains("\"make\""), "{json}");
        assert!(json.contains("allocate.js"), "{json}");
    }

    #[test]
    fn heap_sampling_start_and_stop_are_checked() {
        let rt = Runtime::new().unwrap();
        rt.start_heap_sampling(1024).unwrap();
        let err = rt.start_heap_sampling(1024).unwrap_err();
        assert!(err.to_string().contains("already active"), "{err}");

        rt.stop_heap_sampling(io::sink()).unwrap();
        assert!(rt.stop_heap_sampling(io::sink()).is_err());

        // Sampling can be restarted.
        rt.start_heap_sampling(1024).unwrap();
        rt.eval(ALLOCATE).unwrap();
        rt.stop_heap_sampling(io::sink()).unwrap();
    }

    #[test]
    fn heap_sampling_can_be_left_running_when_the_runtime_is_dropped() {
        let rt = Runtime::new().unwrap();
        rt.start_heap_sampling(256).unwrap();
        rt.eval(ALLOCATE).unwrap();
    }

    type Update = (u64, Duration, Vec<HeapStatsUpdate>);

    type Updates = Rc<RefCell<Vec<Update>>>;

    /// A tracking callback that appends what it receives to `updates`.
    fn record_into(updates: &Updates) -> impl Fn(u64, Duration, &[HeapStatsUpdate]) + 'static {
        let sink = updates.clone();
        move |id, elapsed, stats: &[HeapStatsUpdate]| {
            sink.borrow_mut().push((id, elapsed, stats.to_vec()))
        }
    }

    #[test]
    fn heap_object_tracking_reports_fragments() {
        let rt = Runtime::new().unwrap();
        let updates = Updates::default();
        let callback = record_into(&updates);
        rt.start_tracking_heap_object_stack_traces(callback)
            .unwrap();
        {
            // Called right away with the objects that already exist.
            let updates = updates.borrow();
            assert_eq!(updates.len(), 1);
            let (id, _, stats) = &updates[0];
            assert!(*id > 0);
            assert_eq!(stats.len(), 1);
            assert_eq!(stats[0].fragment_index, 0);
            assert!(stats[0].num_objects > 0);
            assert!(stats[0].num_bytes > 0);
        }

        rt.eval(ALLOCATE).unwrap();
        rt.stop_tracking_heap_object_stack_traces().unwrap();

        let updates = updates.borrow();
        assert!(updates.len() >= 2, "{} updates", updates.len());
        let (first_id, first_elapsed, _) = &updates[0];
        let (last_id, last_elapsed, _) = updates.last().unwrap();
        assert!(last_id > first_id, "first={first_id} last={last_id}");
        assert!(last_elapsed >= first_elapsed);
        // The allocations made while tracking landed in a later fragment.
        assert!(
            updates
                .iter()
                .flat_map(|(_, _, stats)| stats)
                .any(|s| s.fragment_index > 0 && s.num_objects > 0),
            "{updates:?}"
        );
    }

    #[test]
    fn heap_object_tracking_adds_traces_to_snapshots() {
        let rt = Runtime::new().unwrap();
        let traces = "doc.trace_function_infos.length";
        assert_eq!(
            query_json(&snapshot(&rt, HeapSnapshotOptions::new()), traces),
            0.0
        );

        rt.start_tracking_heap_object_stack_traces(|_, _, _| {})
            .unwrap();
        rt.eval_with_url(ALLOCATE, "allocate.js").unwrap();
        let tracked = snapshot(&rt, HeapSnapshotOptions::new());
        assert!(query_json(&tracked, traces) > 0.0);
        rt.stop_tracking_heap_object_stack_traces().unwrap();
    }

    #[test]
    fn heap_object_tracking_drops_the_callback_on_stop() {
        let rt = Runtime::new().unwrap();
        let token = Rc::new(());
        let held = token.clone();
        rt.start_tracking_heap_object_stack_traces(move |_, _, _| {
            let _ = &held;
        })
        .unwrap();
        assert_eq!(Rc::strong_count(&token), 2);
        rt.stop_tracking_heap_object_stack_traces().unwrap();
        assert_eq!(Rc::strong_count(&token), 1);
        assert!(rt.stop_tracking_heap_object_stack_traces().is_err());
    }

    #[test]
    fn heap_object_tracking_drops_the_callback_with_the_runtime() {
        let token = Rc::new(());
        let calls = Rc::new(Cell::new(0));
        {
            let rt = Runtime::new().unwrap();
            let held = token.clone();
            let counter = calls.clone();
            rt.start_tracking_heap_object_stack_traces(move |_, _, _| {
                let _ = &held;
                counter.set(counter.get() + 1);
            })
            .unwrap();
            rt.eval(ALLOCATE).unwrap();
            assert_eq!(Rc::strong_count(&token), 2);
        }
        assert_eq!(Rc::strong_count(&token), 1);
        assert!(calls.get() >= 1);
    }

    #[test]
    fn heap_object_tracking_cannot_start_twice() {
        let rt = Runtime::new().unwrap();
        let updates = Updates::default();
        let callback = record_into(&updates);
        rt.start_tracking_heap_object_stack_traces(callback)
            .unwrap();

        let token = Rc::new(());
        let held = token.clone();
        let err = rt
            .start_tracking_heap_object_stack_traces(move |_, _, _| {
                let _ = &held;
            })
            .unwrap_err();
        assert!(err.to_string().contains("already tracked"), "{err}");
        // The rejected callback is dropped; the first one keeps working.
        assert_eq!(Rc::strong_count(&token), 1);
        rt.eval(ALLOCATE).unwrap();
        rt.stop_tracking_heap_object_stack_traces().unwrap();
        assert!(updates.borrow().len() >= 2);
    }

    #[test]
    fn heap_sampling_and_tracking_exclude_each_other() {
        let rt = Runtime::new().unwrap();
        rt.start_heap_sampling(1024).unwrap();
        let err = rt
            .start_tracking_heap_object_stack_traces(|_, _, _| {})
            .unwrap_err();
        assert!(err.to_string().contains("sampled"), "{err}");
        rt.stop_heap_sampling(io::sink()).unwrap();

        rt.start_tracking_heap_object_stack_traces(|_, _, _| {})
            .unwrap();
        let err = rt.start_heap_sampling(1024).unwrap_err();
        assert!(err.to_string().contains("tracked"), "{err}");
        rt.stop_tracking_heap_object_stack_traces().unwrap();

        // One after the other is fine.
        rt.start_heap_sampling(1024).unwrap();
        rt.eval(ALLOCATE).unwrap();
        rt.stop_heap_sampling(io::sink()).unwrap();
    }

    // Catching the panic needs unwinding, which wasm32-wasip2 does not have.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn heap_object_tracking_contains_a_callback_panic() {
        let rt = Runtime::new().unwrap();
        let calls = Rc::new(Cell::new(0));
        let counter = calls.clone();
        let token = Rc::new(());
        let held = token.clone();
        // The first call happens inside `start`; the panic stays contained.
        rt.start_tracking_heap_object_stack_traces(move |_, _, _| {
            let _ = &held;
            counter.set(counter.get() + 1);
            panic!("tracking callback exploded");
        })
        .unwrap();
        assert_eq!(calls.get(), 1);

        // The engine keeps running and the callback is not invoked again.
        rt.eval(ALLOCATE).unwrap();
        let err = rt.stop_tracking_heap_object_stack_traces().unwrap_err();
        assert!(err.to_string().contains("callback failed"), "{err}");
        assert_eq!(calls.get(), 1);
        assert_eq!(Rc::strong_count(&token), 1);

        // Tracking did stop, and can be started again.
        rt.start_tracking_heap_object_stack_traces(|_, _, _| {})
            .unwrap();
        rt.stop_tracking_heap_object_stack_traces().unwrap();
    }
}
