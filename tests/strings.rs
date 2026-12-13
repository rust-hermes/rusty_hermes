//! Tests for strings, UTF-16 data and number checks, among the JSI APIs added
//! in the 2026 Hermes static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{JsString, Runtime, Value};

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
