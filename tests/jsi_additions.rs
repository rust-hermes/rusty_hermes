//! Tests for the JSI APIs added in the 2026 Hermes static_h update.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusty_hermes::{
    Array, ArrayBuffer, CompilationMode, Error, EventLoopControl, Function, HostObject,
    JsErrorKind, JsString, Object, PropNameId, ReleaseUnused, Runtime, RuntimeConfig, Task,
    Uint8Array, Value, hermes_op,
};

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

#[test]
fn create_error_with_stack_sets_the_stack_property() {
    let rt = Runtime::new().unwrap();
    let err = rt
        .create_error_with_stack(
            JsErrorKind::RangeError,
            "boom",
            "boom\n    at worker.js:1:2",
        )
        .unwrap();
    rt.global().set("err", err).unwrap();
    let ok = rt
        .eval(
            "err instanceof RangeError && err.message === 'boom' \
             && err.stack === 'boom\\n    at worker.js:1:2'",
        )
        .unwrap();
    assert_eq!(ok.as_bool(), Some(true));

    // Without a custom stack the engine's own trace is kept.
    let plain = rt.create_error(JsErrorKind::Error, "plain").unwrap();
    let stack = plain.get("stack").unwrap().to_rust_string().unwrap();
    assert!(stack.starts_with("Error: plain"), "{stack}");
}

#[test]
fn host_error_stack_is_thrown_into_js_and_round_trips() {
    const STACK: &str = "TypeError: remote\n    at remote (worker.js:3:7)";
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "fail", 0, |_rt, _this, _args| {
        Err(Error::js_named("TypeError", "remote").with_stack(STACK))
    })
    .unwrap();
    rt.global().set("fail", f).unwrap();

    // Visible to JavaScript as `e.stack`.
    let seen = rt
        .eval("try { fail() } catch (e) { globalThis.caught = e; e.stack }")
        .unwrap();
    assert_eq!(seen.to_rust_string().unwrap(), STACK);
    let ok = rt
        .eval("caught instanceof TypeError && caught.message === 'remote'")
        .unwrap();
    assert_eq!(ok.as_bool(), Some(true));

    // And back in Rust when the error propagates out uncaught.
    let err = rt.eval("fail()").unwrap_err();
    assert_eq!(
        err,
        Error::js_named("TypeError", "remote").with_stack(STACK)
    );
    let thrown = rt.take_last_exception().unwrap().into_object().unwrap();
    assert_eq!(
        thrown.get("stack").unwrap().to_rust_string().unwrap(),
        STACK
    );

    // An error without a custom stack still gets the engine's trace.
    let f = Function::from_closure(&rt, "plain", 0, |_rt, _this, _args| {
        Err(Error::js_named("TypeError", "local"))
    })
    .unwrap();
    rt.global().set("plain", f).unwrap();
    match rt.eval("plain()").unwrap_err() {
        Error::JsException { stack, .. } => {
            let stack = stack.expect("engine stack");
            assert!(stack.starts_with("TypeError: local"), "{stack}");
        }
        other => panic!("expected JsException, got: {other:?}"),
    }

    // `with_stack` only applies to JS exceptions.
    let other = Error::RuntimeError("x".into());
    assert_eq!(other.clone().with_stack("s"), other);
}

#[test]
fn native_failures_are_distinct_from_thrown_undefined() {
    let rt = Runtime::new().unwrap();

    // JavaScript threw a value, which happens to be `undefined`.
    let err = rt.eval("throw undefined").unwrap_err();
    match &err {
        Error::JsException { message, name, .. } => {
            assert_eq!(message, "undefined");
            assert_eq!(*name, None);
        }
        other => panic!("expected JsException, got: {other:?}"),
    }
    assert!(rt.take_last_exception().unwrap().is_undefined());
    assert!(rt.take_last_exception().is_none());

    // The API failed with no JavaScript value: the source does not compile,
    // which JSI reports as a JSINativeException.
    let err = rt.prepare_javascript("var = ;", "bad.js").unwrap_err();
    match &err {
        Error::Native(message) => {
            assert!(message.contains("Compiling JS failed"), "{message}");
            assert_eq!(err.to_string(), format!("native error: {message}"));
        }
        other => panic!("expected Native, got: {other:?}"),
    }
    // A native failure leaves no thrown value behind.
    assert!(rt.take_last_exception().is_none());

    // Returned from a host function, a native failure is thrown as an Error.
    let f = Function::from_closure(&rt, "fail", 0, |_rt, _this, _args| {
        Err(Error::Native("engine failed".into()))
    })
    .unwrap();
    rt.global().set("fail", f).unwrap();
    let seen = rt
        .eval("try { fail() } catch (e) { e instanceof Error && e.message }")
        .unwrap();
    assert_eq!(seen.to_rust_string().unwrap(), "engine failed");
}

// -- String / Value -----------------------------------------------------------

#[test]
fn string_length_counts_utf16_code_units() {
    let rt = Runtime::new().unwrap();
    // "é" is one UTF-16 unit, "😀" is two (a surrogate pair).
    let s = JsString::new(&rt, "héllo😀").unwrap();
    assert_eq!(s.length().unwrap(), 7);
    assert_eq!(JsString::new(&rt, "").unwrap().length().unwrap(), 0);
}

/// UTF-16 construction, extraction and in-place data access.
mod utf16 {
    #[cfg(panic = "unwind")]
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
            let s = JsString::from_utf16(&rt, &utf16).unwrap();
            assert_eq!(s.length().unwrap(), utf16.len(), "{sample:?}");
            assert_eq!(s.to_utf16().unwrap(), utf16, "{sample:?}");
            assert_eq!(s.to_rust_string().unwrap(), sample);
            assert_eq!(s.to_rust_string_lossy().unwrap(), sample);
            assert!(
                s.strict_equals(&JsString::new(&rt, sample).unwrap()),
                "{sample:?}"
            );
            // And the other way: built from UTF-8, read as UTF-16.
            assert_eq!(
                JsString::new(&rt, sample).unwrap().to_utf16().unwrap(),
                utf16
            );
        }
    }

    #[test]
    fn string_lone_surrogates_round_trip() {
        let rt = Runtime::new().unwrap();
        let s = JsString::from_utf16(&rt, &LONE).unwrap();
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
            let s = JsString::new(&rt, sample).unwrap();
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
        let seen = string_data(&JsString::from_utf16(&rt, &units("plain")).unwrap());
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
        let s = JsString::from_utf16(&rt, &long).unwrap();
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

    // Without unwinding (wasm targets) a panic aborts the process instead.
    #[cfg(panic = "unwind")]
    #[test]
    fn string_with_data_panic_resumes_after_the_engine_returns() {
        let rt = Runtime::new().unwrap();
        let s = JsString::new(&rt, "héllo").unwrap();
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
            let name = PropNameId::from_utf16(&rt, &utf16).unwrap();
            assert_eq!(name.to_utf16().unwrap(), utf16, "{sample:?}");
            assert_eq!(name_data(&name).units, utf16, "{sample:?}");
            assert_eq!(name.to_rust_string().unwrap(), sample);
            assert_eq!(name.to_rust_string_lossy().unwrap(), sample);
            assert!(
                name.equals(&PropNameId::from_utf8(&rt, sample).unwrap()),
                "{sample:?}"
            );
            assert_eq!(
                PropNameId::from_utf8(&rt, sample)
                    .unwrap()
                    .to_utf16()
                    .unwrap(),
                utf16
            );
        }
    }

    #[test]
    fn propname_lone_surrogates_round_trip() {
        let rt = Runtime::new().unwrap();
        let name = PropNameId::from_utf16(&rt, &LONE).unwrap();
        assert_eq!(name.to_utf16().unwrap(), LONE);
        assert_eq!(name_data(&name).units, LONE);
        assert_eq!(name.to_rust_string_lossy().unwrap(), "a\u{FFFD}b\u{FFFD}");
        assert_eq!(name.to_rust_string().unwrap(), "a\u{FFFD}b\u{FFFD}");

        // The name addresses the property JS knows under the same code units.
        let obj = Object::new(&rt).unwrap();
        obj.set(&name, 7).unwrap();
        rt.global().set("o", obj).unwrap();
        let ok = rt
            .eval("o['a\\uD83Db\\uDE00'] === 7 && Object.keys(o)[0].charCodeAt(1) === 0xD83D")
            .unwrap();
        assert_eq!(ok.as_bool(), Some(true));

        let from_string =
            PropNameId::from_string(&rt, &JsString::from_utf16(&rt, &LONE).unwrap()).unwrap();
        assert!(from_string.equals(&name));
    }

    #[test]
    fn propname_with_data_reports_the_representation() {
        let rt = Runtime::new().unwrap();
        let seen = name_data(&PropNameId::from_utf8(&rt, "plain").unwrap());
        assert_eq!((seen.ascii_runs, seen.utf16_runs), (1, 0));
        let seen = name_data(&PropNameId::from_utf8(&rt, "naïve").unwrap());
        assert_eq!((seen.ascii_runs, seen.utf16_runs), (0, 1));

        let long = units(&"ключ😀".repeat(20_000));
        let name = PropNameId::from_utf16(&rt, &long).unwrap();
        assert_eq!(name.to_utf16().unwrap(), long);
        assert_eq!(name_data(&name).units, long);
    }

    // Without unwinding (wasm targets) a panic aborts the process instead.
    #[cfg(panic = "unwind")]
    #[test]
    fn propname_with_data_panic_resumes_after_the_engine_returns() {
        let rt = Runtime::new().unwrap();
        let name = PropNameId::from_utf8(&rt, "key").unwrap();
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

// -- PropNameId ---------------------------------------------------------------

#[test]
fn propnameid_duplicate_names_the_same_property() {
    let rt = Runtime::new().unwrap();
    let name = PropNameId::from_utf8(&rt, "héllo😀").unwrap();
    let dup = name.duplicate().unwrap();

    assert!(dup.equals(&name));
    assert!(name.equals(&dup));
    assert_eq!(dup.unique_id(), name.unique_id());
    assert_eq!(dup.to_rust_string().unwrap(), "héllo😀");
    assert!(std::ptr::eq(dup.runtime(), &rt));
    assert!(!dup.equals(&PropNameId::from_utf8(&rt, "other").unwrap()));

    let empty = PropNameId::from_utf8(&rt, "").unwrap().duplicate().unwrap();
    assert_eq!(empty.to_rust_string().unwrap(), "");
}

#[test]
fn propnameid_duplicate_outlives_the_original() {
    let rt = Runtime::new().unwrap();
    let obj = rt.eval("({ answer: 42 })").unwrap().into_object().unwrap();

    let name = PropNameId::from_utf8(&rt, "answer").unwrap();
    let dup = name.duplicate().unwrap();
    drop(name);
    // Collect so that a duplicate sharing the original's handle would dangle.
    rt.collect_garbage("test").unwrap();

    assert_eq!(dup.to_rust_string().unwrap(), "answer");
    assert_eq!(obj.get(&dup).unwrap().as_number(), Some(42.0));

    // A duplicate of a duplicate is just as independent.
    let again = dup.duplicate().unwrap();
    drop(dup);
    rt.collect_garbage("test").unwrap();
    assert_eq!(obj.get(&again).unwrap().as_number(), Some(42.0));
}

#[test]
fn propnameid_duplicate_of_symbol_name() {
    let rt = Runtime::new().unwrap();
    let obj = rt
        .eval("globalThis.sym = Symbol('tag'); ({ [sym]: 'by symbol', tag: 'by string' })")
        .unwrap()
        .into_object()
        .unwrap();
    let sym = rt.eval("sym").unwrap().into_symbol().unwrap();

    let name = PropNameId::from_symbol(&rt, &sym).unwrap();
    let dup = name.duplicate().unwrap();
    drop(name);

    // The copy still names the symbol, not the string "tag".
    assert!(dup.equals(&PropNameId::from_symbol(&rt, &sym).unwrap()));
    assert!(!dup.equals(&PropNameId::from_utf8(&rt, "tag").unwrap()));
    assert_eq!(
        obj.get(&dup).unwrap().to_rust_string().unwrap(),
        "by symbol"
    );
}

/// Hands out the same name several times by value, as `property_names` requires.
struct RepeatedNames;

impl HostObject for RepeatedNames {
    fn get<'a>(&self, rt: &'a Runtime, _: &PropNameId<'a>) -> rusty_hermes::Result<Value<'a>> {
        Ok(Value::from_number(rt, 1.0))
    }

    fn property_names<'a>(&self, rt: &'a Runtime) -> rusty_hermes::Result<Vec<PropNameId<'a>>> {
        let first = PropNameId::from_utf8(rt, "first")?;
        let second = PropNameId::from_utf8(rt, "second")?;
        // Every entry is consumed by the engine; `first` and `second` are
        // dropped here, so the list holds three independent handles.
        Ok(vec![
            first.duplicate().unwrap(),
            second.duplicate().unwrap(),
            first.duplicate().unwrap(),
        ])
    }
}

#[test]
fn propnameid_duplicates_are_consumed_independently() {
    let rt = Runtime::new().unwrap();
    let obj = Object::from_host_object(&rt, RepeatedNames).unwrap();
    rt.global().set("host", &obj).unwrap();
    for _ in 0..3 {
        let keys = rt.eval("Object.keys(host).join()").unwrap();
        assert_eq!(keys.to_rust_string().unwrap(), "first,second");
        rt.collect_garbage("test").unwrap();
    }

    // Dropping duplicates leaves the original usable.
    let name = PropNameId::from_utf8(&rt, "first").unwrap();
    for _ in 0..100 {
        drop(name.duplicate().unwrap());
    }
    rt.collect_garbage("test").unwrap();
    assert_eq!(name.to_rust_string().unwrap(), "first");
    assert_eq!(obj.get(&name).unwrap().as_number(), Some(1.0));
}

// -- Array --------------------------------------------------------------------

#[test]
fn array_push() {
    let rt = Runtime::new().unwrap();
    let arr = Array::new(&rt, 0).unwrap();
    let len = arr
        .push(&[
            Value::from_number(&rt, 1.0),
            JsString::new(&rt, "a").unwrap().into(),
        ])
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

// -- host function recovery --------------------------------------------------

#[test]
fn host_fn_recovers_the_closure() {
    let rt = Runtime::new().unwrap();
    let calls = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = calls.clone();
    let f = Function::from_closure(&rt, "double", 1, move |rt, _this, args| {
        seen.set(seen.get() + 1);
        Ok(Value::from_number(rt, args[0].as_number().unwrap() * 2.0))
    })
    .unwrap();
    assert!(f.is_host_function());

    // Calling the recovered closure runs the same captured state as a call
    // from JavaScript.
    let host_fn = f.host_fn().expect("closure-backed function");
    let out = host_fn(&rt, &Value::undefined(&rt), &[Value::from_number(&rt, 4.0)]).unwrap();
    assert_eq!(out.as_number(), Some(8.0));
    assert_eq!(calls.get(), 1);
    f.call(&[Value::from_number(&rt, 1.0)]).unwrap();
    assert_eq!(calls.get(), 2);

    // A second handle to the same function object finds the same closure.
    rt.global().set("double", &f).unwrap();
    let again = rt.eval("double").unwrap().into_function().unwrap();
    assert!(std::ptr::addr_eq(
        again.host_fn().unwrap() as *const _,
        host_fn as *const _
    ));
}

#[test]
fn host_fn_tells_closures_apart() {
    let rt = Runtime::new().unwrap();
    let one =
        Function::from_closure(&rt, "one", 0, |rt, _, _| Ok(Value::from_number(rt, 1.0))).unwrap();
    let two =
        Function::from_closure(&rt, "two", 0, |rt, _, _| Ok(Value::from_number(rt, 2.0))).unwrap();
    let call = |f: &Function| {
        f.host_fn().unwrap()(&rt, &Value::undefined(&rt), &[])
            .unwrap()
            .as_number()
    };
    assert_eq!(call(&one), Some(1.0));
    assert_eq!(call(&two), Some(2.0));
}

#[test]
fn host_fn_survives_gc_while_the_handle_is_alive() {
    let rt = Runtime::new().unwrap();
    let text = String::from("still here");
    let f = Function::from_closure(&rt, "f", 0, move |rt, _, _| {
        Ok(JsString::new(rt, &text)?.into())
    })
    .unwrap();
    let host_fn = f.host_fn().unwrap();
    // The handle is the only reference; it must keep the closure alive.
    rt.collect_garbage("test").unwrap();
    let out = host_fn(&rt, &Value::undefined(&rt), &[]).unwrap();
    assert_eq!(
        out.into_string().unwrap().to_rust_string().unwrap(),
        "still here"
    );
}

unsafe extern "C" fn raw_seven(
    _rt: *mut libhermes_sys::HermesRt,
    _this: *const libhermes_sys::HermesValue,
    _args: *const libhermes_sys::HermesValue,
    _argc: usize,
    _user_data: *mut std::ffi::c_void,
) -> libhermes_sys::HermesValue {
    libhermes_sys::HermesValue {
        kind: libhermes_sys::HermesValueKind_Number,
        data: libhermes_sys::HermesValueData { number: 7.0 },
    }
}

#[test]
fn host_function_data_returns_raw_user_data() {
    static FINALIZED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "C" fn finalize(user_data: *mut std::ffi::c_void) {
        drop(unsafe { Box::from_raw(user_data as *mut u32) });
        FINALIZED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    let rt = Runtime::new().unwrap();
    let data = Box::into_raw(Box::new(1234u32));
    let f = unsafe {
        Function::from_raw_callback(&rt, "raw", 0, raw_seven, data.cast(), Some(finalize))
    }
    .unwrap();
    assert!(f.is_host_function());
    assert_eq!(f.call(&[]).unwrap().as_number(), Some(7.0));

    let got = f.host_function_data().expect("user_data");
    assert_eq!(got.as_ptr(), data.cast());
    assert_eq!(unsafe { *got.as_ptr().cast::<u32>() }, 1234);
    // Not a `from_closure` function: the user_data is not a `HostFn`.
    assert!(f.host_fn().is_none());

    drop(f);
    drop(rt);
    assert_eq!(FINALIZED.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn host_function_data_of_a_closure_is_set() {
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "f", 0, |rt, _, _| Ok(Value::undefined(rt))).unwrap();
    assert!(f.host_function_data().is_some());
}

#[hermes_op]
fn op_without_user_data(a: f64) -> f64 {
    a + 1.0
}

#[test]
fn hermes_op_has_no_host_function_data() {
    let rt = Runtime::new().unwrap();
    op_without_user_data::register(&rt).unwrap();
    let f = rt
        .eval("op_without_user_data")
        .unwrap()
        .into_function()
        .unwrap();
    assert!(f.is_host_function());
    assert!(f.host_fn().is_none());
    assert!(f.host_function_data().is_none());
}

#[test]
fn non_host_functions_have_no_host_fn() {
    let rt = Runtime::new().unwrap();
    let closure = Function::from_closure(&rt, "f", 0, |rt, _, _| Ok(Value::undefined(rt))).unwrap();
    rt.global().set("hostFn", &closure).unwrap();

    for src in [
        "(function () {})",
        "(() => 1)",
        "(class {})",
        "Math.max",
        "(function () {}).bind(null)",
        // Wrappers around a closure-backed function are not host functions.
        "hostFn.bind(null)",
        "new Proxy(hostFn, {})",
    ] {
        let f = rt.eval(src).unwrap().into_function().unwrap();
        assert!(!f.is_host_function(), "{src}");
        assert!(f.host_fn().is_none(), "{src}");
        assert!(f.host_function_data().is_none(), "{src}");
    }

    // A constructor is a JavaScript function wrapping the closure.
    let ctor =
        Function::from_constructor(&rt, "C", 0, |rt, _, _| Ok(Value::undefined(rt))).unwrap();
    assert!(ctor.host_fn().is_none());
    assert!(ctor.host_function_data().is_none());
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

// -- prepared JavaScript ------------------------------------------------------

/// Compile `source` to Hermes bytecode with the `hermesc` that the engine
/// build leaves next to the library, which therefore emits the bytecode
/// version this engine runs.
#[cfg(not(target_os = "wasi"))]
fn compile_to_bytecode(source: &str) -> Vec<u8> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    // The test binary lives somewhere below `target/<profile>`, and build
    // script output in `target/<profile>/build`: as `<package>-<hash>/out` or
    // as `<package>/<hash>/out`, depending on the cargo version.
    fn subdirs(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| Some(entry.ok()?.path()))
                    .collect()
            })
            .unwrap_or_default()
    }
    let exe = std::env::current_exe().unwrap();
    let compilers = exe
        .ancestors()
        .find_map(|dir| {
            let packages = subdirs(&dir.join("build"));
            let nested = packages.iter().flat_map(|package| subdirs(package));
            let compilers: Vec<_> = packages
                .iter()
                .cloned()
                .chain(nested)
                .map(|out| {
                    out.join("out/build/bin")
                        .join(format!("hermesc{}", std::env::consts::EXE_SUFFIX))
                })
                .filter(|hermesc| hermesc.is_file())
                .collect();
            (!compilers.is_empty()).then_some(compilers)
        })
        .unwrap_or_else(|| panic!("no hermesc in a build directory above {}", exe.display()));

    let stem = format!(
        "rusty_hermes_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let input = std::env::temp_dir().join(format!("{stem}.js"));
    let output = std::env::temp_dir().join(format!("{stem}.hbc"));
    std::fs::write(&input, source).unwrap();
    // An engine build left over from another Hermes revision may emit another
    // bytecode version, so take the first compiler whose output this engine
    // accepts.
    let bytecode = compilers.iter().find_map(|hermesc| {
        let status = std::process::Command::new(hermesc)
            .arg("-emit-binary")
            .arg("-out")
            .arg(&output)
            .arg(&input)
            .status()
            .unwrap();
        assert!(status.success(), "{} failed", hermesc.display());
        let bytecode = std::fs::read(&output).unwrap();
        Runtime::bytecode_sanity_check(&bytecode).then_some(bytecode)
    });
    let _ = std::fs::remove_file(&input);
    let _ = std::fs::remove_file(&output);
    bytecode.expect("no hermesc emits the bytecode version of this engine")
}

/// Counts its evaluations in a global, so a rerun is told from a cached result.
const COUNTER_SCRIPT: &str = "globalThis.runs = (globalThis.runs || 0) + 1; runs * 10";

#[test]
fn prepare_javascript_bytes_accepts_source() {
    let rt = Runtime::new().unwrap();
    let prepared = rt
        .prepare_javascript_bytes(COUNTER_SCRIPT.as_bytes(), "counter.js")
        .unwrap();
    for run in 1..=3 {
        let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
        assert_eq!(val.as_number(), Some(f64::from(run) * 10.0));
    }
}

#[test]
fn prepare_javascript_bytes_rejects_invalid_source() {
    let rt = Runtime::new().unwrap();
    for code in [&b"var = ;"[..], b"\xff\xfe\x00(", b"1 +"] {
        assert!(rt.prepare_javascript_bytes(code, "bad.js").is_err());
    }
    // The runtime is still usable.
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn prepare_javascript_bytes_accepts_bytecode() {
    let bytecode = compile_to_bytecode(COUNTER_SCRIPT);
    assert!(Runtime::is_hermes_bytecode(&bytecode));

    let rt = Runtime::new().unwrap();
    let prepared = rt
        .prepare_javascript_bytes(&bytecode, "counter.hbc")
        .unwrap();
    // The prepared script owns a copy of the bytecode.
    drop(bytecode);
    for run in 1..=3 {
        let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
        assert_eq!(val.as_number(), Some(f64::from(run) * 10.0));
    }

    // The same prepared script runs on another runtime, with its own globals,
    // also once the runtime that prepared it is gone.
    let other = Runtime::new().unwrap();
    let val = other.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(val.as_number(), Some(10.0));
    drop(rt);
    let val = other.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(val.as_number(), Some(20.0));
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn prepare_javascript_bytes_accepts_unaligned_bytecode() {
    let bytecode = compile_to_bytecode("6 * 7");
    // Hermes reads bytecode in place and needs it 4-byte aligned; where the
    // caller's bytes start must not matter.
    let rt = Runtime::new().unwrap();
    for offset in 1..4 {
        let mut padded = vec![0u8; offset];
        padded.extend_from_slice(&bytecode);
        let code = &padded[offset..];
        let prepared = rt.prepare_javascript_bytes(code, "unaligned.hbc").unwrap();
        let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
        assert_eq!(val.as_number(), Some(42.0));
    }
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn prepare_javascript_bytes_rejects_invalid_bytecode() {
    let bytecode = compile_to_bytecode("6 * 7");
    let rt = Runtime::new().unwrap();

    // Shorter than the length recorded in the header.
    let truncated = &bytecode[..bytecode.len() - 1];
    assert!(Runtime::is_hermes_bytecode(truncated));
    assert!(rt.prepare_javascript_bytes(truncated, "bad.hbc").is_err());

    // Another bytecode version: the `u32` after the 8-byte magic number.
    let mut versioned = bytecode.clone();
    versioned[8..12].copy_from_slice(&(Runtime::bytecode_version() + 1).to_le_bytes());
    assert!(Runtime::is_hermes_bytecode(&versioned));
    assert!(rt.prepare_javascript_bytes(&versioned, "bad.hbc").is_err());

    // The magic number followed by nothing meaningful.
    let mut magic_only = bytecode[..8].to_vec();
    magic_only.resize(bytecode.len(), 0);
    assert!(Runtime::is_hermes_bytecode(&magic_only));
    assert!(rt.prepare_javascript_bytes(&magic_only, "bad.hbc").is_err());

    // The runtime is still usable, also for the intact bytecode.
    let prepared = rt.prepare_javascript_bytes(&bytecode, "good.hbc").unwrap();
    let val = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(val.as_number(), Some(42.0));
}

// -- root API arguments -------------------------------------------------------

/// A buffer with the 4-byte alignment Hermes requires of bytecode.
#[repr(align(4))]
struct AlignedBytecode([u8; 256]);

/// A buffer whose file header passes the sanity check, which only reads the
/// header: the magic number, this engine's bytecode version, one function
/// and a file length that fits the buffer. A Debug engine also verifies the
/// trailing hash, which this buffer does not carry.
fn bytecode_with_valid_header() -> AlignedBytecode {
    let mut buf = AlignedBytecode([0; 256]);
    let len = buf.0.len() as u32;
    buf.0[0..8].copy_from_slice(&0x1F19_03C1_03BC_1FC6_u64.to_ne_bytes());
    buf.0[8..12].copy_from_slice(&Runtime::bytecode_version().to_ne_bytes());
    // The 20-byte source hash sits between the version and the file length.
    buf.0[32..36].copy_from_slice(&len.to_ne_bytes());
    buf.0[40..44].copy_from_slice(&1_u32.to_ne_bytes());
    buf
}

#[test]
fn bytecode_sanity_check_detailed_accepts_a_valid_header() {
    let buf = bytecode_with_valid_header();
    assert!(Runtime::bytecode_sanity_check(&buf.0));
    assert_eq!(Runtime::bytecode_sanity_check_detailed(&buf.0), Ok(()));
}

#[test]
fn bytecode_sanity_check_detailed_explains_failures() {
    let garbage = AlignedBytecode([0xAB; 256]);

    let mut wrong_version = bytecode_with_valid_header();
    let version = Runtime::bytecode_version().wrapping_add(1);
    wrong_version.0[8..12].copy_from_slice(&version.to_ne_bytes());

    // The header claims more bytes than the buffer holds.
    let mut truncated = bytecode_with_valid_header();
    truncated.0[32..36].copy_from_slice(&1024_u32.to_ne_bytes());

    let valid = bytecode_with_valid_header();
    let cases: [&[u8]; 6] = [
        b"",
        b"x",
        &valid.0[..64],
        &garbage.0,
        &wrong_version.0,
        &truncated.0,
    ];
    let mut messages = Vec::new();
    for data in cases {
        assert!(!Runtime::bytecode_sanity_check(data));
        let msg = Runtime::bytecode_sanity_check_detailed(data).unwrap_err();
        assert!(!msg.trim().is_empty());
        messages.push(msg);
    }
    // Different causes are told apart: too short (the message names the
    // size), bad magic, bad version and a file length past the end of the
    // buffer.
    let mut distinct = messages.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(distinct.len(), messages.len(), "{messages:?}");
    assert!(messages[4].contains(&version.to_string()), "{messages:?}");
}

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
    let s = JsString::new(&rt, "not an object").unwrap();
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

    let dup = arr.duplicate().unwrap();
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
    let big = rusty_hermes::BigInt::from_i64(&rt, 7).unwrap();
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
