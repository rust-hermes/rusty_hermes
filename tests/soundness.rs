//! Tests for the soundness and lossy-conversion bugs #29 to #32. Each test is
//! named after the behavior it guarantees.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::cell::Cell;
use std::rc::Rc;
use std::thread::{self, ThreadId};

use rusty_hermes::{
    Array, ArrayBuffer, BigInt, Error, FromJs, Function, HostObject, IntoJs, Object, PropNameId,
    Runtime, Value,
};

fn is_range_error<T: std::fmt::Debug>(result: rusty_hermes::Result<T>) -> bool {
    matches!(
        result,
        Err(Error::JsException { name: Some(ref name), .. }) if name == "RangeError"
    )
}

fn from_js<'rt, T: FromJs<'rt>>(rt: &'rt Runtime, code: &str) -> rusty_hermes::Result<T> {
    T::from_js(rt, &rt.eval(code).unwrap())
}

// -- #32: integer conversions -----------------------------------------------------

#[test]
fn integers_convert_from_js_exactly() {
    let rt = Runtime::new().unwrap();
    assert_eq!(from_js::<u8>(&rt, "255").unwrap(), 255);
    assert_eq!(from_js::<i8>(&rt, "-128").unwrap(), -128);
    assert_eq!(from_js::<i32>(&rt, "-0").unwrap(), 0);
    assert_eq!(from_js::<u32>(&rt, "4294967295").unwrap(), u32::MAX);
    assert_eq!(
        from_js::<i64>(&rt, "-9223372036854775808").unwrap(),
        i64::MIN
    );
    assert_eq!(from_js::<u64>(&rt, "2 ** 63").unwrap(), 1 << 63);
    assert_eq!(from_js::<usize>(&rt, "1e3").unwrap(), 1000);
    assert_eq!(
        from_js::<Vec<u16>>(&rt, "[1, 2, 65535]").unwrap(),
        [1, 2, 65535]
    );
}

#[test]
fn out_of_range_numbers_are_range_errors() {
    let rt = Runtime::new().unwrap();
    assert!(is_range_error(from_js::<u8>(&rt, "256")));
    assert!(is_range_error(from_js::<u8>(&rt, "-1")));
    assert!(is_range_error(from_js::<i8>(&rt, "128")));
    assert!(is_range_error(from_js::<i32>(&rt, "2147483648")));
    assert!(is_range_error(from_js::<u32>(&rt, "4294967296")));
    assert!(is_range_error(from_js::<i64>(&rt, "1e30")));
    // 2^63 and 2^64 are what `i64::MAX as f64` and `u64::MAX as f64` round to.
    assert!(is_range_error(from_js::<i64>(&rt, "2 ** 63")));
    assert!(is_range_error(from_js::<u64>(&rt, "2 ** 64")));
    assert!(is_range_error(from_js::<usize>(&rt, "-1")));
    assert!(is_range_error(from_js::<Vec<u8>>(&rt, "[1, 300]")));
}

#[test]
fn non_integral_numbers_are_range_errors() {
    let rt = Runtime::new().unwrap();
    assert!(is_range_error(from_js::<i32>(&rt, "1.9")));
    assert!(is_range_error(from_js::<u8>(&rt, "0.5")));
    assert!(is_range_error(from_js::<i64>(&rt, "NaN")));
    assert!(is_range_error(from_js::<u64>(&rt, "Infinity")));
    assert!(is_range_error(from_js::<isize>(&rt, "-Infinity")));
}

#[test]
fn non_numbers_are_still_type_errors() {
    let rt = Runtime::new().unwrap();
    assert!(matches!(
        from_js::<i32>(&rt, "'1'"),
        Err(Error::TypeError {
            expected: "number",
            got: "string"
        })
    ));
    // Only the 64-bit types take a BigInt.
    assert!(matches!(
        from_js::<u32>(&rt, "1n"),
        Err(Error::TypeError { .. })
    ));
}

#[test]
fn i64_and_u64_accept_a_bigint_that_fits() {
    let rt = Runtime::new().unwrap();
    assert_eq!(
        from_js::<i64>(&rt, "9223372036854775807n").unwrap(),
        i64::MAX
    );
    assert_eq!(
        from_js::<u64>(&rt, "18446744073709551615n").unwrap(),
        u64::MAX
    );
    assert!(is_range_error(from_js::<i64>(&rt, "9223372036854775808n")));
    assert!(is_range_error(from_js::<u64>(&rt, "-1n")));
}

#[test]
fn floats_still_convert_from_any_number() {
    let rt = Runtime::new().unwrap();
    assert_eq!(from_js::<f64>(&rt, "1.5").unwrap(), 1.5);
    assert_eq!(from_js::<f32>(&rt, "1.5").unwrap(), 1.5);
    assert!(from_js::<f32>(&rt, "NaN").unwrap().is_nan());
}

#[test]
fn wide_integers_convert_to_js_only_when_exact() {
    let rt = Runtime::new().unwrap();
    let number = |v: Value<'_>| v.as_number().unwrap();
    assert_eq!(number(u32::MAX.into_js(&rt).unwrap()), 4294967295.0);
    assert_eq!(
        number((1u64 << 53).into_js(&rt).unwrap()),
        9007199254740992.0
    );
    assert_eq!(number(i64::MIN.into_js(&rt).unwrap()), -(2f64.powi(63)));
    assert_eq!(number((1usize << 30).into_js(&rt).unwrap()), 2f64.powi(30));

    assert!(is_range_error(((1u64 << 53) + 1).into_js(&rt)));
    assert!(is_range_error((-(1i64 << 53) - 1).into_js(&rt)));
    assert!(is_range_error(i64::MAX.into_js(&rt)));
    assert!(is_range_error(u64::MAX.into_js(&rt)));
    // The lossless route for the full range.
    assert_eq!(
        BigInt::from_u64(&rt, u64::MAX).unwrap().as_u64().unwrap(),
        u64::MAX
    );
}

#[test]
fn host_function_rejects_a_lossy_integer_argument() {
    let rt = Runtime::new().unwrap();
    let byte = Function::from_closure(&rt, "byte", 1, |rt, _this, args| {
        u8::from_js(rt, &args[0])?.into_js(rt)
    })
    .unwrap();
    rt.global().set("byte", byte).unwrap();
    assert_eq!(rt.eval("byte(7)").unwrap().as_number(), Some(7.0));
    let caught = rt
        .eval("try { byte(300); 'no error' } catch (e) { e.name }")
        .unwrap();
    assert_eq!(String::from_js(&rt, &caught).unwrap(), "RangeError");
}

// -- #31: ArrayBuffer size --------------------------------------------------------

#[cfg(target_pointer_width = "64")]
#[test]
fn array_buffer_over_4_gib_is_an_error_not_a_truncation() {
    let rt = Runtime::new().unwrap();
    // Would have become a 16-byte buffer backed by a 4 GiB allocation.
    assert!(is_range_error(ArrayBuffer::new(&rt, (1 << 32) + 16)));
    assert!(is_range_error(ArrayBuffer::new(&rt, 1 << 32)));
    assert_eq!(ArrayBuffer::new(&rt, 16).unwrap().size(), 16);
}

// -- #29: ArrayBuffer bytes across a detach ---------------------------------------

#[test]
fn mutable_buffer_outlives_a_detach() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    buf.write(0, &[1, 2, 3, 4]).unwrap();
    let memory = buf.try_get_mutable_buffer().unwrap().unwrap();
    let bytes = memory.data();

    rt.global().set("buf", buf.duplicate().unwrap()).unwrap();
    rt.eval("globalThis.moved = buf.transfer()").unwrap();
    for _ in 0..3 {
        rt.collect_garbage("test").unwrap();
    }

    // The ArrayBuffer is detached and reads as empty through the safe
    // accessors, while the MutableBuffer still owns the original bytes.
    assert!(buf.is_detached().unwrap());
    assert!(buf.to_vec().is_empty());
    let mut out = [0u8; 1];
    assert!(buf.read(0, &mut out).is_err());
    assert!(buf.write(0, &[9]).is_err());
    assert_eq!(
        bytes.iter().map(Cell::get).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    bytes[0].set(7);
    assert_eq!(memory.to_vec(), [7, 2, 3, 4]);
}

#[test]
fn array_buffer_read_copies_a_range() {
    let rt = Runtime::new().unwrap();
    let buf = rt
        .eval("new Uint8Array([10, 20, 30, 40]).buffer")
        .unwrap()
        .into_array_buffer()
        .unwrap();
    let mut out = [0u8; 2];
    buf.read(1, &mut out).unwrap();
    assert_eq!(out, [20, 30]);
    buf.read(4, &mut []).unwrap();
    assert!(buf.read(3, &mut out).is_err());
    assert!(buf.read(usize::MAX, &mut out).is_err());
}

// -- #30: finalizers and threads --------------------------------------------------

/// Records the thread it is dropped on. Not `Send`, like the state the
/// native-state, host-object and closure APIs accept.
struct DropThread {
    dropped_on: Rc<std::cell::RefCell<Vec<ThreadId>>>,
}

impl Drop for DropThread {
    fn drop(&mut self) {
        // A data race if this ran on the collector's thread.
        self.dropped_on.borrow_mut().push(thread::current().id());
    }
}

impl HostObject for DropThread {
    fn get<'a>(&self, rt: &'a Runtime, _: &PropNameId<'a>) -> rusty_hermes::Result<Value<'a>> {
        Ok(Value::undefined(rt))
    }
}

#[test]
fn gc_owned_rust_values_are_dropped_on_the_runtime_thread() {
    const ROUNDS: usize = 20;
    const PER_ROUND: usize = 300;

    let dropped_on = Rc::new(std::cell::RefCell::new(Vec::new()));
    let token = || DropThread {
        dropped_on: dropped_on.clone(),
    };
    let rt = Runtime::new().unwrap();

    for _ in 0..ROUNDS {
        // Root the objects across a collection so they reach the old
        // generation, which is the part Hades sweeps on its own thread.
        let keep = Array::new(&rt, PER_ROUND).unwrap();
        rt.global().set("keep", &keep).unwrap();
        for i in 0..PER_ROUND {
            let object: Value<'_> = match i % 3 {
                0 => {
                    let object = Object::new(&rt).unwrap();
                    object.set_native_state(token()).unwrap();
                    object.into()
                }
                1 => Object::from_host_object(&rt, token()).unwrap().into(),
                _ => {
                    let token = token();
                    Function::from_closure(&rt, "f", 0, move |rt, _this, _args| {
                        let _ = &token;
                        Ok(Value::undefined(rt))
                    })
                    .unwrap()
                    .into()
                }
            };
            keep.set(i, object).unwrap();
        }
        drop(keep);
        rt.collect_garbage("promote").unwrap();
        rt.eval("keep = null; var junk = []; for (var i = 0; i < 20000; i++) junk.push({i: i}); junk = null;")
            .unwrap();
        rt.collect_garbage("sweep").unwrap();
    }
    for _ in 0..50 {
        rt.collect_garbage("settle").unwrap();
        if dropped_on.borrow().len() == ROUNDS * PER_ROUND {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(rt);

    let dropped_on = dropped_on.borrow();
    assert_eq!(
        dropped_on.len(),
        ROUNDS * PER_ROUND,
        "every value is dropped"
    );
    let here = thread::current().id();
    assert!(dropped_on.iter().all(|&id| id == here));
}

#[test]
fn values_parked_by_the_collector_are_dropped_with_the_runtime() {
    let dropped_on = Rc::new(std::cell::RefCell::new(Vec::new()));
    let rt = Runtime::new().unwrap();
    for _ in 0..100 {
        let object = Object::new(&rt).unwrap();
        object
            .set_native_state(DropThread {
                dropped_on: dropped_on.clone(),
            })
            .unwrap();
    }
    drop(rt);
    assert_eq!(dropped_on.borrow().len(), 100);
    assert_eq!(Rc::strong_count(&dropped_on), 1);
}
