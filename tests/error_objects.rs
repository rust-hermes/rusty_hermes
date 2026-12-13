//! Tests for JavaScript error objects, among the JSI APIs added in the 2026
//! Hermes static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{Error, Function, JsErrorKind, Runtime};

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
