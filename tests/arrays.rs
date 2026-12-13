//! Tests for arrays, typed arrays and handle conversions, among the JSI APIs
//! added in the 2026 Hermes static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{Array, ArrayBuffer, JsString, Runtime, Uint8Array, Value};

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
