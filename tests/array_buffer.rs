//! Tests for `ArrayBuffer` and `MutableBuffer`, among the JSI APIs added in the
//! 2026 Hermes static_h update.

use std::sync::atomic::{AtomicUsize, Ordering};

use rusty_hermes::{ArrayBuffer, Runtime, RuntimeConfig, Uint8Array};

/// Addresses of allocations a test leaks on purpose. A global keeps them
/// reachable, so LeakSanitizer (the AddressSanitizer CI job) does not report
/// them as lost.
static KEEP_ALIVE: std::sync::Mutex<Vec<usize>> = std::sync::Mutex::new(Vec::new());

/// Leak `value` for the rest of the test process.
fn keep_alive<T>(value: T) -> &'static mut T {
    let leaked = Box::leak(Box::new(value));
    KEEP_ALIVE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(std::ptr::from_mut(leaked) as usize);
    leaked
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
        assert!(unsafe { source.data() }.is_empty());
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
    assert!(unsafe { buf.data() }.is_empty());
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
    assert_eq!(unsafe { buf.data() }.as_ptr().cast::<u8>(), allocation);
    assert!(!buf.is_detached().unwrap());

    // JS reads the bytes Rust supplied, and each side sees the other's
    // writes through a view taken beforehand.
    let cells = unsafe { buf.data() };
    let global = rt.global();
    global.set("buf", buf.duplicate().unwrap()).unwrap();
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
    assert_eq!(unsafe { buf.data() }.as_ptr().cast::<u8>(), allocation);
    assert_eq!(buf.to_vec(), [9, 8, 7]);

    for empty in [
        ArrayBuffer::from_vec(&rt, Vec::new()).unwrap(),
        ArrayBuffer::from_vec(&rt, Vec::with_capacity(16)).unwrap(),
        ArrayBuffer::from_boxed(&rt, Box::default()).unwrap(),
    ] {
        assert_eq!(empty.size(), 0);
        assert!(unsafe { empty.data() }.is_empty());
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
        let bytes = &mut keep_alive(bytes.to_vec().into_boxed_slice())[..];
        Counted {
            data: bytes.as_mut_ptr(),
            len: bytes.len(),
            calls: keep_alive(AtomicUsize::new(0)),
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
        assert_eq!(
            unsafe { buf.data() }.as_ptr().cast::<u8>(),
            memory.data.cast_const()
        );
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
        assert!(unsafe { buf.data() }.is_empty());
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
        unsafe { moved.data() }.as_ptr().cast::<u8>(),
        transferred.data.cast_const()
    );

    drop(moved);
    drop(rt);
    assert_eq!(transferred.calls(), 1);
    assert_eq!(detached.calls(), 1);
}

// -- ArrayBuffer::detach / ArrayBuffer::transfer ------------------------------

/// `detach` works on buffers made by the engine and by native code, empties
/// every view on them, and does nothing the second time.
#[test]
fn array_buffer_detach() {
    let rt = Runtime::new().unwrap();
    let native = ArrayBuffer::new(&rt, 4).unwrap();
    native.write(0, &[1, 2, 3, 4]).unwrap();
    rt.global().set("native", &native).unwrap();
    let script = rt
        .eval("globalThis.view = new Uint8Array([7, 8, 9]); view.buffer")
        .unwrap()
        .into_array_buffer()
        .unwrap();

    for buf in [&native, &script] {
        assert!(!buf.is_detached().unwrap());
        buf.detach().unwrap();
        assert!(buf.is_detached().unwrap());
        assert_eq!(buf.size(), 0);
        assert!(buf.to_vec().is_empty());
        assert!(buf.try_get_mutable_buffer().unwrap().is_none());
        // Detaching again is not an error.
        buf.detach().unwrap();
        assert!(buf.is_detached().unwrap());
    }
    assert_eq!(
        rt.eval("native.detached && native.byteLength === 0 && view.length === 0")
            .unwrap()
            .as_bool(),
        Some(true)
    );
    assert!(Uint8Array::with_buffer(&rt, &native, 0, 0).is_err());
    // JavaScript sees the buffer as detached too.
    assert!(rt.eval("native.transfer()").is_err());
}

/// Neither detaching nor transferring depends on what JavaScript has done to
/// `ArrayBuffer.prototype.transfer` since the runtime was created.
#[test]
fn array_buffer_detach_ignores_tampered_globals() {
    let rt = Runtime::new().unwrap();
    rt.eval(
        "ArrayBuffer.prototype.transfer = function () { throw new Error('tampered'); };
         delete ArrayBuffer.prototype.transferToFixedLength;
         globalThis.ArrayBuffer = undefined;",
    )
    .unwrap();
    let a = ArrayBuffer::new(&rt, 2).unwrap();
    a.write(0, &[3, 4]).unwrap();
    let moved = a.transfer().unwrap();
    assert!(a.is_detached().unwrap());
    assert_eq!(moved.to_vec(), [3, 4]);
    moved.detach().unwrap();
    assert!(moved.is_detached().unwrap());
}

/// `transfer` moves the bytes into a new buffer of the engine's own and
/// detaches the source; it fails, without poisoning the runtime, for a buffer
/// that is already detached.
#[test]
fn array_buffer_transfer() {
    let rt = Runtime::new().unwrap();
    let source = ArrayBuffer::from_vec(&rt, vec![1, 2, 3]).unwrap();
    let moved = source.transfer().unwrap();
    assert!(source.is_detached().unwrap());
    assert_eq!(source.size(), 0);
    assert!(!moved.is_detached().unwrap());
    assert_eq!(moved.to_vec(), [1, 2, 3]);
    assert!(moved.try_get_mutable_buffer().unwrap().is_none());
    moved.write(0, &[9]).unwrap();
    assert_eq!(moved.to_vec(), [9, 2, 3]);

    match source.transfer() {
        Err(rusty_hermes::Error::JsException { name, .. }) => {
            assert_eq!(name.as_deref(), Some("TypeError"));
        }
        other => panic!("expected a TypeError, got {other:?}"),
    }
    let _ = rt.take_last_exception();
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));

    // An empty buffer transfers to an empty one.
    let empty = ArrayBuffer::new(&rt, 0).unwrap();
    let moved_empty = empty.transfer().unwrap();
    assert!(empty.is_detached().unwrap());
    assert_eq!(moved_empty.size(), 0);
    assert!(!moved_empty.is_detached().unwrap());
}

/// Detaching from Rust lets go of caller-owned memory: the finalizer runs
/// once, after the last `MutableBuffer` is dropped.
#[test]
fn external_buffer_is_finalized_once_after_rust_detach() {
    let rt = Runtime::new().unwrap();
    let detached = Counted::new(&[1, 2]);
    let transferred = Counted::new(&[3, 4]);
    let held = Counted::new(&[5, 6]);

    let a = detached.wrap(&rt);
    a.detach().unwrap();
    detached.collect(&rt);
    assert_eq!(detached.calls(), 1);

    let b = transferred.wrap(&rt);
    let moved = b.transfer().unwrap();
    transferred.collect(&rt);
    assert_eq!(transferred.calls(), 1);
    assert_eq!(moved.to_vec(), [3, 4]);

    let c = held.wrap(&rt);
    let memory = c.try_get_mutable_buffer().unwrap().unwrap();
    c.detach().unwrap();
    rt.collect_garbage("test").unwrap();
    assert_eq!(held.calls(), 0);
    assert_eq!(memory.to_vec(), [5, 6]);
    drop(memory);
    held.collect(&rt);
    assert_eq!(held.calls(), 1);

    drop((a, b, c, moved));
    drop(rt);
    assert_eq!(detached.calls(), 1);
    assert_eq!(transferred.calls(), 1);
    assert_eq!(held.calls(), 1);
}
