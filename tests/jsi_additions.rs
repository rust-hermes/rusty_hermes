//! Tests for the JSI APIs added in the 2026 Hermes static_h update.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusty_hermes::{
    Array, ArrayBuffer, CompilationMode, EventLoopControl, JsErrorKind, JsString, ReleaseUnused,
    Runtime, RuntimeConfig, Task, Uint8Array, Value,
};

// -- errors -------------------------------------------------------------------

#[test]
fn create_error_kinds() {
    let rt = Runtime::new().unwrap();
    let kinds = [
        (JsErrorKind::Error, "Error"),
        (JsErrorKind::EvalError, "EvalError"),
        (JsErrorKind::RangeError, "RangeError"),
        (JsErrorKind::ReferenceError, "ReferenceError"),
        (JsErrorKind::SyntaxError, "SyntaxError"),
        (JsErrorKind::TypeError, "TypeError"),
        (JsErrorKind::URIError, "URIError"),
    ];
    for (kind, ctor) in kinds {
        let err = rt.create_error(kind, "boom").unwrap();
        rt.global().set("err", err).unwrap();
        let ok = rt
            .eval(&format!(
                "err instanceof {ctor} && err.name === '{ctor}' && err.message === 'boom'"
            ))
            .unwrap();
        assert_eq!(ok.as_bool(), Some(true), "{ctor}");
        assert_eq!(JsErrorKind::from_name(ctor), Some(kind));
        assert_eq!(kind.name(), ctor);
    }
}

// -- String / Value -----------------------------------------------------------

#[test]
fn string_length_counts_utf16_code_units() {
    let rt = Runtime::new().unwrap();
    // "é" is one UTF-16 unit, "😀" is two (a surrogate pair).
    let s = JsString::new(&rt, "héllo😀");
    assert_eq!(s.length().unwrap(), 7);
    assert_eq!(JsString::new(&rt, "").length().unwrap(), 0);
}

#[test]
fn value_is_integer() {
    let rt = Runtime::new().unwrap();
    assert!(Value::from_number(&rt, 3.0).is_integer());
    assert!(Value::from_number(&rt, -0.0).is_integer());
    assert!(!Value::from_number(&rt, 3.5).is_integer());
    assert!(!Value::from_number(&rt, f64::NAN).is_integer());
    assert!(!Value::from_number(&rt, f64::INFINITY).is_integer());
    assert!(!rt.eval("'3'").unwrap().is_integer());
    assert!(!Value::undefined(&rt).is_integer());
}

// -- Array --------------------------------------------------------------------

#[test]
fn array_push() {
    let rt = Runtime::new().unwrap();
    let arr = Array::new(&rt, 0).unwrap();
    let len = arr
        .push(&[Value::from_number(&rt, 1.0), JsString::new(&rt, "a").into()])
        .unwrap();
    assert_eq!(len, 2);
    assert_eq!(arr.push(&[]).unwrap(), 2);

    rt.global().set("arr", arr).unwrap();
    let ok = rt
        .eval("arr.length === 2 && arr[0] === 1 && arr[1] === 'a'")
        .unwrap();
    assert_eq!(ok.as_bool(), Some(true));
}

#[test]
fn array_push_to_frozen_array_fails() {
    let rt = Runtime::new().unwrap();
    let arr = rt.eval("Object.freeze([1])").unwrap().into_array().unwrap();
    assert!(arr.push(&[Value::from_number(&rt, 2.0)]).is_err());
    // And the failure does not poison later calls.
    assert_eq!(rt.eval("1").unwrap().as_number(), Some(1.0));
}

// -- ArrayBuffer / MutableBuffer ----------------------------------------------

/// A runtime with `HermesInternal.detachArrayBuffer` available.
fn detach_runtime() -> Runtime {
    let config = RuntimeConfig::builder()
        .enable_hermes_internal_test_methods(true)
        .build();
    Runtime::with_config(config).unwrap()
}

/// `ArrayBuffer.prototype.transfer` moves the bytes to a new buffer and
/// detaches the one it was called on, whether the engine or native code
/// allocated it.
#[test]
fn array_buffer_transfer_detaches_the_source() {
    let rt = Runtime::new().unwrap();
    let native = ArrayBuffer::new(&rt, 4).unwrap();
    native.write(0, &[1, 2, 3, 4]).unwrap();
    let memory = native.try_get_mutable_buffer().unwrap().unwrap();
    rt.global().set("native", native).unwrap();
    rt.eval(
        "globalThis.moved = native.transfer(6);
         globalThis.script = new Uint8Array([9, 8, 7]).buffer;
         globalThis.shorter = script.transferToFixedLength(2);",
    )
    .unwrap();

    let buffer = |name: &str| rt.global().get(name).unwrap().into_array_buffer().unwrap();
    for source in ["native", "script"] {
        let source = buffer(source);
        assert!(source.is_detached().unwrap());
        assert_eq!(source.size(), 0);
        assert!(source.data().is_empty());
        assert!(source.try_get_mutable_buffer().unwrap().is_none());
    }
    assert!(!buffer("moved").is_detached().unwrap());
    assert_eq!(buffer("moved").to_vec(), [1, 2, 3, 4, 0, 0]);
    assert_eq!(buffer("shorter").to_vec(), [9, 8]);
    // The copy is the engine's own: native code keeps the memory it held,
    // and the two no longer share anything.
    assert!(buffer("moved").try_get_mutable_buffer().unwrap().is_none());
    assert_eq!(memory.size(), 4);
    rt.eval("new Uint8Array(moved)[0] = 5").unwrap();
    assert_eq!(buffer("moved").to_vec()[0], 5);
}

#[test]
fn array_buffer_is_detached() {
    let rt = detach_runtime();
    let buf = ArrayBuffer::new(&rt, 8).unwrap();
    assert!(!buf.is_detached().unwrap());

    rt.global().set("buf", buf).unwrap();
    rt.eval("HermesInternal.detachArrayBuffer(buf)").unwrap();
    let buf = rt.global().get("buf").unwrap().into_array_buffer().unwrap();
    assert!(buf.is_detached().unwrap());
    assert_eq!(buf.size(), 0);
    assert!(buf.data().is_empty());
    assert!(buf.try_get_mutable_buffer().unwrap().is_none());
    assert!(Uint8Array::with_buffer(&rt, &buf, 0, 0).is_err());
}

#[test]
fn views_of_detached_buffers_are_empty() {
    let rt = detach_runtime();
    let view = rt
        .eval("var u8 = new Uint8Array([1, 2, 3]); HermesInternal.detachArrayBuffer(u8.buffer); u8")
        .unwrap()
        .into_uint8_array()
        .unwrap();
    assert_eq!(view.byte_length().unwrap(), 0);
    assert_eq!(view.length().unwrap(), 0);
    assert_eq!(view.to_vec().unwrap(), Vec::<u8>::new());
}

#[test]
fn mutable_buffer_survives_detach() {
    let rt = detach_runtime();
    let buf = ArrayBuffer::new(&rt, 2).unwrap();
    buf.write(0, &[5, 6]).unwrap();
    let mb = buf.try_get_mutable_buffer().unwrap().unwrap();

    rt.global().set("buf", buf).unwrap();
    rt.eval("HermesInternal.detachArrayBuffer(buf)").unwrap();
    assert_eq!(mb.to_vec(), vec![5, 6]);
}

#[test]
fn mutable_buffer_shares_memory_with_array_buffer() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    let mb = buf
        .try_get_mutable_buffer()
        .unwrap()
        .expect("native buffer");
    assert_eq!(mb.size(), 4);
    mb.write(0, &[1, 2, 3, 4]).unwrap();

    rt.global().set("buf", buf).unwrap();
    let sum = rt
        .eval("new Uint8Array(buf).reduce((a, b) => a + b)")
        .unwrap();
    assert_eq!(sum.as_number(), Some(10.0));

    // JS writes are visible through the Cell slice we already hold.
    let cells = mb.data();
    rt.eval("new Uint8Array(buf)[0] = 42").unwrap();
    assert_eq!(cells[0].get(), 42);
}

#[test]
fn mutable_buffer_is_none_for_js_buffers() {
    let rt = Runtime::new().unwrap();
    let buf = rt
        .eval("new ArrayBuffer(4)")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    assert!(buf.try_get_mutable_buffer().unwrap().is_none());
}

#[test]
fn mutable_buffer_outlives_runtime() {
    let mb = {
        let rt = Runtime::new().unwrap();
        let buf = ArrayBuffer::new(&rt, 3).unwrap();
        buf.write(0, &[7, 8, 9]).unwrap();
        buf.try_get_mutable_buffer().unwrap().unwrap()
    };
    assert_eq!(mb.to_vec(), vec![7, 8, 9]);
}

// -- TypedArray / Uint8Array ----------------------------------------------------

#[test]
fn typed_array_from_js() {
    let rt = Runtime::new().unwrap();
    let obj = rt
        .eval("new Int32Array([1, 2, 3])")
        .unwrap()
        .into_object()
        .unwrap();
    assert!(obj.is_typed_array());
    assert!(!obj.is_uint8_array());

    let ta = rt
        .eval("new Int32Array([1, 2, 3])")
        .unwrap()
        .into_typed_array()
        .unwrap();
    assert_eq!(ta.length().unwrap(), 3);
    assert_eq!(ta.byte_length().unwrap(), 12);
    assert_eq!(ta.byte_offset().unwrap(), 0);
    assert_eq!(ta.buffer().unwrap().size(), 12);
    assert!(!ta.is_uint8_array());
    assert_eq!(ta.to_bytes().unwrap().len(), 12);

    assert!(
        rt.eval("new Int32Array(1)")
            .unwrap()
            .into_uint8_array()
            .is_err()
    );
    assert!(rt.eval("[1, 2]").unwrap().into_typed_array().is_err());
    assert!(
        rt.eval("new ArrayBuffer(1)")
            .unwrap()
            .into_typed_array()
            .is_err()
    );
}

#[test]
fn uint8_array_new_and_bytes() {
    let rt = Runtime::new().unwrap();
    let arr = Uint8Array::new(&rt, 4).unwrap();
    assert_eq!(arr.length().unwrap(), 4);
    assert_eq!(arr.to_vec().unwrap(), vec![0, 0, 0, 0]);

    let arr = Uint8Array::from_bytes(&rt, &[1, 2, 3]).unwrap();
    assert_eq!(arr.to_vec().unwrap(), vec![1, 2, 3]);
    arr.write(1, &[9]).unwrap();
    assert!(arr.write(2, &[1, 2]).is_err());
    rt.global().set("u8", arr).unwrap();
    let ok = rt
        .eval("u8 instanceof Uint8Array && u8.join() === '1,9,3'")
        .unwrap();
    assert_eq!(ok.as_bool(), Some(true));
}

#[test]
fn uint8_array_with_buffer() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    buf.write(0, &[10, 20, 30, 40]).unwrap();

    let view = Uint8Array::with_buffer(&rt, &buf, 1, 2).unwrap();
    assert_eq!(view.byte_offset().unwrap(), 1);
    assert_eq!(view.length().unwrap(), 2);
    assert_eq!(view.to_vec().unwrap(), vec![20, 30]);
    assert!(
        view.buffer()
            .unwrap()
            .try_get_mutable_buffer()
            .unwrap()
            .is_some()
    );

    // Out of range for a 4-byte buffer.
    assert!(Uint8Array::with_buffer(&rt, &buf, 3, 2).is_err());
}

#[test]
fn uint8_array_subarray_from_js() {
    let rt = Runtime::new().unwrap();
    let view = rt
        .eval("new Uint8Array([1, 2, 3, 4]).subarray(1, 3)")
        .unwrap()
        .into_uint8_array()
        .unwrap();
    assert_eq!(view.byte_offset().unwrap(), 1);
    assert_eq!(view.to_vec().unwrap(), vec![2, 3]);
}

// -- event loop control -------------------------------------------------------

#[derive(Clone, Default)]
struct QueueingLoop {
    tasks: Arc<Mutex<Vec<Task>>>,
}

impl EventLoopControl for QueueingLoop {
    fn schedule_task(&self, task: Task) {
        self.tasks.lock().unwrap().push(task);
    }
}

/// Enter the runtime enough times for Hermes to schedule an idle GC.
fn enter_runtime_many_times(rt: &Runtime) {
    for _ in 0..20_000 {
        drop(rt.global());
    }
}

fn idle_gc_runtime() -> Runtime {
    Runtime::with_config(RuntimeConfig::builder().idle_time_gc(true).build()).unwrap()
}

#[test]
fn event_loop_schedules_and_runs_idle_gc() {
    let rt = idle_gc_runtime();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();

    enter_runtime_many_times(&rt);
    let tasks: Vec<Task> = std::mem::take(&mut *event_loop.tasks.lock().unwrap());
    assert!(
        !tasks.is_empty(),
        "expected an idle GC task to be scheduled"
    );
    for task in tasks {
        task.run(&rt).unwrap();
    }
    // The runtime still works after the GC ran.
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}

#[test]
fn event_loop_not_used_without_idle_time_gc() {
    let rt = Runtime::new().unwrap();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();
    enter_runtime_many_times(&rt);
    assert!(event_loop.tasks.lock().unwrap().is_empty());
}

#[test]
fn event_loop_cleared_stops_scheduling() {
    let rt = idle_gc_runtime();
    let event_loop = QueueingLoop::default();
    rt.set_event_loop_control(event_loop.clone()).unwrap();
    rt.clear_event_loop_control();
    enter_runtime_many_times(&rt);
    assert!(event_loop.tasks.lock().unwrap().is_empty());
}

#[test]
fn task_refuses_to_run_on_another_runtime() {
    let event_loop = QueueingLoop::default();
    let rt1 = idle_gc_runtime();
    rt1.set_event_loop_control(event_loop.clone()).unwrap();
    // Each round of runtime entries schedules another idle GC.
    enter_runtime_many_times(&rt1);
    enter_runtime_many_times(&rt1);
    let mut tasks = std::mem::take(&mut *event_loop.tasks.lock().unwrap());
    assert!(
        tasks.len() >= 2,
        "expected two scheduled tasks, got {}",
        tasks.len()
    );

    let rt2 = Runtime::new().unwrap();
    assert!(tasks.pop().unwrap().run(&rt2).is_err());

    // Also after the scheduling runtime is gone.
    drop(rt1);
    assert!(tasks.pop().unwrap().run(&rt2).is_err());
}

/// An event loop control that can be told apart by its source IDs.
struct NumberedLoop(u64);

impl EventLoopControl for NumberedLoop {
    fn schedule_task(&self, _task: Task) {}

    fn register_task_queue_source(&self) -> u64 {
        self.0
    }
}

#[test]
fn event_loop_control_returns_the_installed_control() {
    let rt = Runtime::new().unwrap();
    assert!(rt.event_loop_control().is_none());

    rt.set_event_loop_control(NumberedLoop(7)).unwrap();
    let first = rt.event_loop_control().expect("control installed");
    assert_eq!(first.register_task_queue_source(), 7);

    // Replacing it changes what is returned; the old borrow stays valid.
    rt.set_event_loop_control(NumberedLoop(8)).unwrap();
    let second = rt.event_loop_control().expect("control installed");
    assert_eq!(second.register_task_queue_source(), 8);
    assert_eq!(first.register_task_queue_source(), 7);

    rt.clear_event_loop_control();
    assert!(rt.event_loop_control().is_none());
    assert_eq!(second.register_task_queue_source(), 8);
}

// -- Hermes-specific runtime methods ------------------------------------------

#[test]
fn object_for_id_round_trips() {
    let rt = Runtime::new().unwrap();
    let obj = rt.eval("({ answer: 42 })").unwrap().into_object().unwrap();
    let id = obj.unique_id();

    let found = rt.object_for_id(id).expect("object is alive");
    assert_eq!(found.unique_id(), id);
    assert!(found.strict_equals(&obj));
}

#[test]
fn object_for_id_is_none_for_unknown_and_non_object_ids() {
    let rt = Runtime::new().unwrap();
    assert!(rt.object_for_id(0).is_none());
    assert!(rt.object_for_id(u64::MAX).is_none());

    // A string has an ID too, but it is not an object.
    let s = JsString::new(&rt, "not an object");
    assert!(rt.object_for_id(s.unique_id()).is_none());
}

#[test]
fn object_for_id_is_none_after_collection() {
    let rt = Runtime::new().unwrap();
    let id = rt
        .eval("({ gone: true })")
        .unwrap()
        .into_object()
        .unwrap()
        .unique_id();
    rt.collect_garbage("test").unwrap();
    assert!(rt.object_for_id(id).is_none());
}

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
fn io_tracking_info_is_a_json_array() {
    // The open-source engine has no page-access tracker, so nothing is
    // recorded with or without `track_io`.
    for track_io in [false, true] {
        let config = RuntimeConfig::builder().track_io(track_io).build();
        let rt = Runtime::with_config(config).unwrap();
        rt.eval("1 + 1").unwrap();
        assert_eq!(rt.io_tracking_info_json().unwrap(), "[]");
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn sampled_traces_are_returned_as_strings() {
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

// -- runtime configuration ----------------------------------------------------

/// Busy-loop in JavaScript for about `ms` milliseconds.
fn spin(rt: &Runtime, ms: u32) -> rusty_hermes::Result<Value<'_>> {
    rt.eval(&format!(
        "var start = Date.now(); while (Date.now() - start < {ms}) {{}} 42"
    ))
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

// -- handle ergonomics --------------------------------------------------------

#[test]
fn uint8array_derefs_to_typed_array() {
    let rt = Runtime::new().unwrap();
    let arr = Uint8Array::from_bytes(&rt, &[1, 2, 3]).unwrap();
    let typed: &rusty_hermes::TypedArray = &arr;
    assert!(typed.is_uint8_array());
    assert_eq!(typed.length().unwrap(), 3);
    assert_eq!(arr.to_bytes().unwrap(), vec![1, 2, 3]);
    assert_eq!(arr.to_vec().unwrap(), arr.to_bytes().unwrap());
    assert!(std::ptr::eq(arr.runtime(), &rt));

    let dup = arr.duplicate();
    dup.write(0, &[9]).unwrap();
    assert_eq!(arr.to_vec().unwrap(), vec![9, 2, 3]);
    let as_typed: rusty_hermes::TypedArray = dup.into();
    assert_eq!(as_typed.to_bytes().unwrap(), vec![9, 2, 3]);
}

#[test]
fn borrowed_handles_convert_into_js() {
    let rt = Runtime::new().unwrap();
    let global = rt.global();
    let sym = rt.eval("Symbol('s')").unwrap().into_symbol().unwrap();
    let big = rusty_hermes::BigInt::from_i64(&rt, 7);
    let buf = ArrayBuffer::new(&rt, 2).unwrap();
    let bytes = Uint8Array::from_bytes(&rt, &[5]).unwrap();
    let typed: rusty_hermes::TypedArray = Uint8Array::from_bytes(&rt, &[6]).unwrap().into();

    global.set("sym", &sym).unwrap();
    global.set("big", &big).unwrap();
    global.set("buf", &buf).unwrap();
    global.set("bytes", &bytes).unwrap();
    global.set("typed", &typed).unwrap();

    let ok = rt
        .eval(
            "typeof sym === 'symbol' && big === 7n && buf.byteLength === 2 \
             && bytes[0] === 5 && typed[0] === 6",
        )
        .unwrap();
    assert_eq!(ok.as_bool(), Some(true));

    // The borrowed handles stay usable.
    assert!(sym.strict_equals(&rt.eval("sym").unwrap().into_symbol().unwrap()));
    assert_eq!(big.truncate_to_i64(), 7);
    assert_eq!(buf.size(), 2);
    assert_eq!(bytes.to_vec().unwrap(), vec![5]);
    assert_eq!(typed.to_bytes().unwrap(), vec![6]);
}
