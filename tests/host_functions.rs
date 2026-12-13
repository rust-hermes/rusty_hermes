//! Tests for host functions and the closures behind them, among the JSI APIs
//! added in the 2026 Hermes static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{Function, JsString, Runtime, Value, hermes_op};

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
