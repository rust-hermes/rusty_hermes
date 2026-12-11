//! Tests for the JSI APIs added in the 2026 Hermes static_h update.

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

/// UTF-16 construction, extraction and in-place data access.
mod utf16 {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use rusty_hermes::{JsString, Object, PropNameId, Runtime, StringData};

    /// Which representations the engine handed out, and the characters as
    /// UTF-16.
    #[derive(Debug, Default, PartialEq)]
    struct Seen {
        ascii_runs: usize,
        utf16_runs: usize,
        units: Vec<u16>,
    }

    impl Seen {
        fn push(&mut self, chunk: StringData<'_>) {
            match chunk {
                StringData::Ascii(bytes) => {
                    assert!(bytes.is_ascii());
                    self.ascii_runs += 1;
                    self.units.extend(bytes.iter().map(|&b| u16::from(b)));
                }
                StringData::Utf16(units) => {
                    self.utf16_runs += 1;
                    self.units.extend_from_slice(units);
                }
            }
        }
    }

    fn string_data(s: &JsString<'_>) -> Seen {
        let mut seen = Seen::default();
        // SAFETY: the closure does not use the runtime.
        unsafe { s.with_data(|chunk| seen.push(chunk)) }.unwrap();
        seen
    }

    fn name_data(name: &PropNameId<'_>) -> Seen {
        let mut seen = Seen::default();
        // SAFETY: the closure does not use the runtime.
        unsafe { name.with_data(|chunk| seen.push(chunk)) }.unwrap();
        seen
    }

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn eval_string<'rt>(rt: &'rt Runtime, code: &str) -> JsString<'rt> {
        JsString::try_from(rt.eval(code).unwrap()).unwrap()
    }

    /// ASCII, BMP, astral and empty.
    const SAMPLES: [&str; 6] = ["", "hello", "héllo", "日本語", "😀", "a😀é\u{10FFFF}z"];

    /// "a", a lone high surrogate, "b", a lone low surrogate.
    const LONE: [u16; 4] = [0x61, 0xD83D, 0x62, 0xDE00];

    #[test]
    fn string_utf16_round_trip() {
        let rt = Runtime::new().unwrap();
        for sample in SAMPLES {
            let utf16 = units(sample);
            let s = JsString::from_utf16(&rt, &utf16);
            assert_eq!(s.length().unwrap(), utf16.len(), "{sample:?}");
            assert_eq!(s.to_utf16().unwrap(), utf16, "{sample:?}");
            assert_eq!(s.to_rust_string().unwrap(), sample);
            assert_eq!(s.to_rust_string_lossy().unwrap(), sample);
            assert!(s.strict_equals(&JsString::new(&rt, sample)), "{sample:?}");
            // And the other way: built from UTF-8, read as UTF-16.
            assert_eq!(JsString::new(&rt, sample).to_utf16().unwrap(), utf16);
        }
    }

    #[test]
    fn string_lone_surrogates_round_trip() {
        let rt = Runtime::new().unwrap();
        let s = JsString::from_utf16(&rt, &LONE);
        assert_eq!(s.length().unwrap(), 4);
        assert_eq!(s.to_utf16().unwrap(), LONE);
        assert_eq!(string_data(&s).units, LONE);
        assert_eq!(s.to_rust_string_lossy().unwrap(), "a\u{FFFD}b\u{FFFD}");
        // The engine's own UTF-8 conversion replaces them the same way.
        assert_eq!(s.to_rust_string().unwrap(), "a\u{FFFD}b\u{FFFD}");

        // JS sees the same code units.
        rt.global().set("s", s).unwrap();
        let ok = rt
            .eval("s.length === 4 && s.charCodeAt(1) === 0xD83D && s.charCodeAt(3) === 0xDE00")
            .unwrap();
        assert_eq!(ok.as_bool(), Some(true));

        // And a string that JS built comes out unchanged.
        let from_js = eval_string(&rt, "'\\uDC00x\\uD800'");
        assert_eq!(from_js.to_utf16().unwrap(), [0xDC00, 0x78, 0xD800]);
        assert_eq!(from_js.to_rust_string_lossy().unwrap(), "\u{FFFD}x\u{FFFD}");
    }

    #[test]
    fn string_with_data_reports_the_representation() {
        let rt = Runtime::new().unwrap();
        for sample in SAMPLES {
            let s = JsString::new(&rt, sample);
            let seen = string_data(&s);
            assert_eq!(seen.units, units(sample), "{sample:?}");
            if sample.is_empty() {
                continue;
            }
            // Hermes hands a flat string out in one run of its own encoding.
            if sample.is_ascii() {
                assert_eq!((seen.ascii_runs, seen.utf16_runs), (1, 0), "{sample:?}");
            } else {
                assert_eq!((seen.ascii_runs, seen.utf16_runs), (0, 1), "{sample:?}");
            }
        }
        // ASCII content given as UTF-16 is still stored as ASCII.
        let seen = string_data(&JsString::from_utf16(&rt, &units("plain")));
        assert_eq!((seen.ascii_runs, seen.utf16_runs), (1, 0));
    }

    #[test]
    fn string_long_and_concatenated() {
        let rt = Runtime::new().unwrap();

        let long: Vec<u16> = (0..200_000u32)
            .map(|i| {
                if i % 7 == 0 {
                    0xD800
                } else {
                    0x4E00 + (i % 500) as u16
                }
            })
            .collect();
        let s = JsString::from_utf16(&rt, &long);
        assert_eq!(s.to_utf16().unwrap(), long);
        assert_eq!(string_data(&s).units, long);
        assert_eq!(
            s.to_rust_string_lossy().unwrap(),
            String::from_utf16_lossy(&long)
        );

        // Strings that JS concatenated out of ASCII and UTF-16 pieces, which
        // an engine may keep as a rope.
        let code = "var a = 'ab'.repeat(40000); var b = '\\u00e9\\ud83d'.repeat(30000); \
                    var r = a + b + a; for (var i = 0; i < 50; i++) r += 'x' + i + '\\ude00'; r";
        let rope = eval_string(&rt, code);
        let mut expected = units(&"ab".repeat(40000));
        expected.extend([0xE9, 0xD83D].repeat(30000));
        expected.extend(units(&"ab".repeat(40000)));
        for i in 0..50 {
            expected.extend(units(&format!("x{i}")));
            expected.push(0xDE00);
        }
        assert_eq!(rope.length().unwrap(), expected.len());
        assert_eq!(rope.to_utf16().unwrap(), expected);
        assert_eq!(string_data(&rope).units, expected);
        assert_eq!(
            rope.to_rust_string_lossy().unwrap(),
            String::from_utf16_lossy(&expected)
        );

        let ascii_rope = eval_string(&rt, "var p = ''; for (var i = 0; i < 5000; i++) p += i; p");
        let expected: String = (0..5000).map(|i| i.to_string()).collect();
        assert_eq!(string_data(&ascii_rope).units, units(&expected));
        assert_eq!(ascii_rope.to_rust_string_lossy().unwrap(), expected);
    }

    #[test]
    fn string_with_data_panic_resumes_after_the_engine_returns() {
        let rt = Runtime::new().unwrap();
        let s = JsString::new(&rt, "héllo");
        let caught = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the closure does not use the runtime.
            unsafe { s.with_data(|_| panic!("visitor failed")) }
        }));
        let payload = caught.expect_err("the panic must propagate");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"visitor failed"));
        // The runtime and the string are still usable.
        assert_eq!(s.to_rust_string().unwrap(), "héllo");
        assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
    }

    #[test]
    fn propname_utf16_round_trip() {
        let rt = Runtime::new().unwrap();
        for sample in SAMPLES {
            let utf16 = units(sample);
            let name = PropNameId::from_utf16(&rt, &utf16);
            assert_eq!(name.to_utf16().unwrap(), utf16, "{sample:?}");
            assert_eq!(name_data(&name).units, utf16, "{sample:?}");
            assert_eq!(name.to_rust_string().unwrap(), sample);
            assert_eq!(name.to_rust_string_lossy().unwrap(), sample);
            assert!(
                name.equals(&PropNameId::from_utf8(&rt, sample)),
                "{sample:?}"
            );
            assert_eq!(
                PropNameId::from_utf8(&rt, sample).to_utf16().unwrap(),
                utf16
            );
        }
    }

    #[test]
    fn propname_lone_surrogates_round_trip() {
        let rt = Runtime::new().unwrap();
        let name = PropNameId::from_utf16(&rt, &LONE);
        assert_eq!(name.to_utf16().unwrap(), LONE);
        assert_eq!(name_data(&name).units, LONE);
        assert_eq!(name.to_rust_string_lossy().unwrap(), "a\u{FFFD}b\u{FFFD}");
        assert_eq!(name.to_rust_string().unwrap(), "a\u{FFFD}b\u{FFFD}");

        // The name addresses the property JS knows under the same code units.
        let obj = Object::new(&rt);
        obj.set_with_propname(&name, 7).unwrap();
        rt.global().set("o", obj).unwrap();
        let ok = rt
            .eval("o['a\\uD83Db\\uDE00'] === 7 && Object.keys(o)[0].charCodeAt(1) === 0xD83D")
            .unwrap();
        assert_eq!(ok.as_bool(), Some(true));

        let from_string = PropNameId::from_string(&rt, &JsString::from_utf16(&rt, &LONE)).unwrap();
        assert!(from_string.equals(&name));
    }

    #[test]
    fn propname_with_data_reports_the_representation() {
        let rt = Runtime::new().unwrap();
        let seen = name_data(&PropNameId::from_utf8(&rt, "plain"));
        assert_eq!((seen.ascii_runs, seen.utf16_runs), (1, 0));
        let seen = name_data(&PropNameId::from_utf8(&rt, "naïve"));
        assert_eq!((seen.ascii_runs, seen.utf16_runs), (0, 1));

        let long = units(&"ключ😀".repeat(20_000));
        let name = PropNameId::from_utf16(&rt, &long);
        assert_eq!(name.to_utf16().unwrap(), long);
        assert_eq!(name_data(&name).units, long);
    }

    #[test]
    fn propname_with_data_panic_resumes_after_the_engine_returns() {
        let rt = Runtime::new().unwrap();
        let name = PropNameId::from_utf8(&rt, "key");
        let caught = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the closure does not use the runtime.
            unsafe { name.with_data(|_| panic!("visitor failed")) }
        }));
        assert!(caught.is_err());
        assert_eq!(name.to_rust_string().unwrap(), "key");
        assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
    }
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
