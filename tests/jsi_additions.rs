//! Tests for the JSI APIs added in the 2026 Hermes static_h update.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusty_hermes::{
    Array, ArrayBuffer, EventLoopControl, JsErrorKind, JsString, Runtime, RuntimeConfig, Task,
    Uint8Array, Value,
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

// -- ArrayBuffer over caller-owned memory ---------------------------------------

#[test]
fn array_buffer_from_vec_shares_the_allocation() {
    let rt = Runtime::new().unwrap();
    // Spare capacity must survive the round trip through the finalizer.
    let mut bytes = Vec::with_capacity(64);
    bytes.extend_from_slice(&[1, 2, 3, 4]);
    let allocation = bytes.as_ptr();

    let buf = ArrayBuffer::from_vec(&rt, bytes).unwrap();
    assert_eq!(buf.size(), 4);
    assert_eq!(buf.data().as_ptr().cast::<u8>(), allocation);
    assert!(!buf.is_detached().unwrap());

    // JS reads the bytes Rust supplied, and each side sees the other's
    // writes through a view taken beforehand.
    let cells = buf.data();
    let global = rt.global();
    global.set("buf", buf.duplicate()).unwrap();
    let sum = rt
        .eval("var view = new Uint8Array(buf); buf.byteLength * 100 + view[0] + view[1] + view[2] + view[3]")
        .unwrap();
    assert_eq!(sum.as_number(), Some(410.0));
    rt.eval("view[0] = 42").unwrap();
    assert_eq!(cells[0].get(), 42);
    cells[3].set(7);
    assert_eq!(rt.eval("view[3]").unwrap().as_number(), Some(7.0));

    // It is an external buffer like any other.
    let memory = buf.try_get_mutable_buffer().unwrap().unwrap();
    assert_eq!(memory.data().as_ptr().cast::<u8>(), allocation);
    assert_eq!(memory.to_vec(), [42, 2, 3, 7]);
}

#[test]
fn array_buffer_from_boxed_and_empty() {
    let rt = Runtime::new().unwrap();
    let boxed: Box<[u8]> = vec![9, 8, 7].into_boxed_slice();
    let allocation = boxed.as_ptr();
    let buf = ArrayBuffer::from_boxed(&rt, boxed).unwrap();
    assert_eq!(buf.data().as_ptr().cast::<u8>(), allocation);
    assert_eq!(buf.to_vec(), [9, 8, 7]);

    for empty in [
        ArrayBuffer::from_vec(&rt, Vec::new()).unwrap(),
        ArrayBuffer::from_vec(&rt, Vec::with_capacity(16)).unwrap(),
        ArrayBuffer::from_boxed(&rt, Box::default()).unwrap(),
    ] {
        assert_eq!(empty.size(), 0);
        assert!(empty.data().is_empty());
        assert!(!empty.is_detached().unwrap());
        rt.global().set("empty", empty).unwrap();
        let len = rt
            .eval("new Uint8Array(empty).length + empty.byteLength + empty.slice(0).byteLength")
            .unwrap();
        assert_eq!(len.as_number(), Some(0.0));
    }
}

/// Caller-owned memory whose finalizer only counts its calls, so that a
/// second call shows up as a count instead of a double free.
struct Counted {
    data: *mut u8,
    len: usize,
    calls: &'static AtomicUsize,
}

impl Counted {
    fn new(bytes: &[u8]) -> Self {
        let bytes = Box::leak(bytes.to_vec().into_boxed_slice());
        Counted {
            data: bytes.as_mut_ptr(),
            len: bytes.len(),
            calls: Box::leak(Box::new(AtomicUsize::new(0))),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn user_data(&self) -> *mut std::ffi::c_void {
        std::ptr::from_ref(self.calls).cast_mut().cast()
    }

    unsafe extern "C" fn finalizer(user_data: *mut std::ffi::c_void) {
        let calls = unsafe { &*user_data.cast::<AtomicUsize>() };
        calls.fetch_add(1, Ordering::SeqCst);
    }

    fn wrap<'rt>(&self, rt: &'rt Runtime) -> ArrayBuffer<'rt> {
        // The bytes are leaked, so they outlive every use.
        unsafe {
            ArrayBuffer::from_raw_parts(rt, self.data, self.len, Self::finalizer, self.user_data())
        }
        .unwrap()
    }

    /// Collect until the finalizer has run. Hades may finalize on a
    /// background thread, so allow a few collections.
    fn collect(&self, rt: &Runtime) {
        for _ in 0..20 {
            rt.collect_garbage("test").unwrap();
            if self.calls() > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[test]
fn external_buffer_is_finalized_once_by_gc() {
    let rt = Runtime::new().unwrap();
    let memory = Counted::new(&[1, 2, 3]);
    {
        let buf = memory.wrap(&rt);
        assert_eq!(buf.data().as_ptr().cast::<u8>(), memory.data.cast_const());
        assert_eq!(buf.to_vec(), [1, 2, 3]);
        rt.global().set("buf", buf).unwrap();
        rt.eval("new Uint8Array(buf)[1] = 20").unwrap();
        assert_eq!(unsafe { memory.data.add(1).read() }, 20);

        // Reachable from JS: collections leave it alone.
        rt.collect_garbage("test").unwrap();
        rt.collect_garbage("test").unwrap();
        assert_eq!(memory.calls(), 0);
        assert_eq!(
            rt.eval("new Uint8Array(buf)[1]").unwrap().as_number(),
            Some(20.0)
        );
    }

    rt.eval("delete globalThis.buf").unwrap();
    memory.collect(&rt);
    assert_eq!(memory.calls(), 1);

    // Neither more collections nor the end of the runtime run it again.
    rt.collect_garbage("test").unwrap();
    drop(rt);
    assert_eq!(memory.calls(), 1);
}

#[test]
fn external_buffer_is_finalized_once_by_runtime_drop() {
    let memory = Counted::new(&[1, 2, 3]);
    let empty = Counted::new(&[]);
    {
        let rt = Runtime::new().unwrap();
        rt.global().set("buf", memory.wrap(&rt)).unwrap();
        let _held = empty.wrap(&rt);
        assert_eq!(memory.calls(), 0);
        assert_eq!(empty.calls(), 0);
    }
    assert_eq!(memory.calls(), 1);
    assert_eq!(empty.calls(), 1);
}

#[test]
fn external_buffer_is_finalized_when_creation_fails() {
    let rt = Runtime::new().unwrap();

    // Null data is only acceptable for an empty buffer.
    let null = Counted::new(&[]);
    let made = unsafe {
        ArrayBuffer::from_raw_parts(
            &rt,
            std::ptr::null_mut(),
            1,
            Counted::finalizer,
            null.user_data(),
        )
    };
    assert!(made.is_err());
    drop(made);
    assert_eq!(null.calls(), 1);
    let made = unsafe {
        ArrayBuffer::from_raw_parts(
            &rt,
            std::ptr::null_mut(),
            0,
            Counted::finalizer,
            null.user_data(),
        )
    };
    assert_eq!(made.unwrap().size(), 0);
    assert_eq!(null.calls(), 1);

    // Hermes cannot represent a buffer over 4 GiB. The engine never touches
    // the memory of a buffer it refuses, so the length can be a lie here.
    #[cfg(target_pointer_width = "64")]
    {
        let huge = Counted::new(&[0]);
        let made = unsafe {
            ArrayBuffer::from_raw_parts(
                &rt,
                huge.data,
                u32::MAX as usize + 1,
                Counted::finalizer,
                huge.user_data(),
            )
        };
        assert!(made.is_err());
        assert_eq!(huge.calls(), 1);
    }

    // The failures do not poison later calls.
    assert_eq!(rt.eval("1").unwrap().as_number(), Some(1.0));
    drop(rt);
    assert_eq!(null.calls(), 2);
}

#[test]
fn external_buffer_finalizer_waits_for_mutable_buffers() {
    let memory = Counted::new(&[4, 5, 6]);
    let held = {
        let rt = Runtime::new().unwrap();
        let buf = memory.wrap(&rt);
        buf.try_get_mutable_buffer().unwrap().unwrap()
    };
    // The runtime is gone, the memory is not.
    assert_eq!(memory.calls(), 0);
    assert_eq!(held.to_vec(), [4, 5, 6]);
    drop(held);
    assert_eq!(memory.calls(), 1);
}

#[test]
fn external_buffer_is_finalized_once_after_detach() {
    let rt = detach_runtime();
    let transferred = Counted::new(&[1, 2, 3, 4]);
    let detached = Counted::new(&[5, 6]);
    rt.global().set("a", transferred.wrap(&rt)).unwrap();
    rt.global().set("b", detached.wrap(&rt)).unwrap();
    rt.eval("globalThis.moved = a.transfer(); HermesInternal.detachArrayBuffer(b);")
        .unwrap();

    // The detached buffers are still reachable, but no longer hold the
    // memory; `transfer` copied the bytes into a buffer of the engine's own.
    for (name, memory) in [("a", &transferred), ("b", &detached)] {
        let buf = rt.global().get(name).unwrap().into_array_buffer().unwrap();
        assert!(buf.is_detached().unwrap());
        assert!(buf.data().is_empty());
        assert!(buf.try_get_mutable_buffer().unwrap().is_none());
        memory.collect(&rt);
        assert_eq!(memory.calls(), 1);
    }
    let moved = rt
        .global()
        .get("moved")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    assert_eq!(moved.to_vec(), [1, 2, 3, 4]);
    assert_ne!(
        moved.data().as_ptr().cast::<u8>(),
        transferred.data.cast_const()
    );

    drop(moved);
    drop(rt);
    assert_eq!(transferred.calls(), 1);
    assert_eq!(detached.calls(), 1);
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
