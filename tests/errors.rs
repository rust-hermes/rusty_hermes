//! Error propagation and reporting: identity of errors rethrown through host
//! functions (#37), NUL-safe messages, `Display` and `strict_equals` (#42),
//! and no stale pending errors after sentinel-returning wrappers (#43).
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{Error, Function, Runtime, Value};

/// Install `callIt(f)`, a host function that calls `f` and propagates its
/// error with `?`.
fn install_call_it(rt: &Runtime) {
    let call = Function::from_closure(rt, "callIt", 1, |_rt, _this, args| {
        args[0].duplicate()?.into_function()?.call(&[])
    })
    .unwrap();
    rt.global().set("callIt", call).unwrap();
}

// -- #37: errors propagated through a host function ---------------------------

#[test]
fn propagated_js_error_keeps_identity_class_and_properties() {
    let rt = Runtime::new().unwrap();
    install_call_it(&rt);
    let out = rt
        .eval(
            r#"
            class MyError extends Error {
                constructor(m) { super(m); this.name = "MyError"; this.code = 7; }
            }
            const thrown = new MyError("boom");
            let e;
            try { callIt(() => { throw thrown; }); } catch (x) { e = x; }
            [e === thrown, e instanceof MyError, e.name, e.code, e.message].join(",")
            "#,
        )
        .unwrap();
    assert_eq!(
        out.into_string().unwrap().to_rust_string().unwrap(),
        "true,true,MyError,7,boom"
    );
}

#[test]
fn propagated_primitive_throw_is_rethrown_unchanged() {
    let rt = Runtime::new().unwrap();
    install_call_it(&rt);
    let out = rt
        .eval(
            r#"
            let e;
            try { callIt(() => { throw 42; }); } catch (x) { e = x; }
            [typeof e, String(e)].join(",")
            "#,
        )
        .unwrap();
    assert_eq!(
        out.into_string().unwrap().to_rust_string().unwrap(),
        "number,42"
    );

    let out = rt
        .eval(
            r#"
            const o = {code: 1};
            let e2;
            try { callIt(() => { throw o; }); } catch (x) { e2 = x; }
            e2 === o && e2.code === 1
            "#,
        )
        .unwrap();
    assert_eq!(out.as_bool(), Some(true));

    let out = rt
        .eval(
            r#"
            let e3 = "unset";
            try { callIt(() => { throw undefined; }); } catch (x) { e3 = x; }
            e3 === undefined
            "#,
        )
        .unwrap();
    assert_eq!(out.as_bool(), Some(true));
}

#[test]
fn propagated_error_reaches_rust_caller_with_original_value() {
    let rt = Runtime::new().unwrap();
    install_call_it(&rt);
    let err = rt
        .eval("var orig = new RangeError('deep'); callIt(() => { throw orig; })")
        .unwrap_err();
    match &err {
        Error::JsException { message, name, .. } => {
            assert_eq!(message, "deep");
            assert_eq!(name.as_deref(), Some("RangeError"));
        }
        other => panic!("unexpected {other:?}"),
    }
    let thrown = rt.take_last_exception().unwrap();
    let orig = rt.global().get("orig").unwrap();
    assert!(thrown.strict_equals(&orig));
}

#[test]
fn stale_js_exception_is_not_rethrown_as_a_different_value() {
    // An error whose thrown value was taken is thrown as a new error object.
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "f", 0, |rt, _this, _args| {
        let err = rt.eval("throw 5").unwrap_err();
        let _ = rt.take_last_exception();
        Err(err)
    })
    .unwrap();
    rt.global().set("f", f).unwrap();
    let out = rt
        .eval("let e; try { f() } catch (x) { e = x } [e instanceof Error, e.message].join()")
        .unwrap();
    assert_eq!(
        out.into_string().unwrap().to_rust_string().unwrap(),
        "true,5"
    );

    // A Rust-made error that merely looks like the last exception is not
    // replaced by it unless it is equal to what was reported.
    let g = Function::from_closure(&rt, "g", 0, |rt, _this, _args| {
        let _ = rt.eval("throw 6").unwrap_err();
        Err(Error::js("different"))
    })
    .unwrap();
    rt.global().set("g", g).unwrap();
    let out = rt
        .eval("let e2; try { g() } catch (x) { e2 = x } [e2 instanceof Error, e2.message].join()")
        .unwrap();
    assert_eq!(
        out.into_string().unwrap().to_rust_string().unwrap(),
        "true,different"
    );
}

#[test]
fn js_named_with_custom_name_sets_the_name() {
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "validate", 0, |_rt, _this, _args| {
        Err(Error::js_named("ValidationError", "bad input"))
    })
    .unwrap();
    rt.global().set("validate", f).unwrap();
    let out = rt
        .eval(
            "let e; try { validate() } catch (x) { e = x } \
             [e instanceof Error, e.name, e.message, String(e)].join('|')",
        )
        .unwrap();
    assert_eq!(
        out.into_string().unwrap().to_rust_string().unwrap(),
        "true|ValidationError|bad input|ValidationError: bad input"
    );

    // Built-in names still pick the class.
    let g = Function::from_closure(&rt, "g", 0, |_rt, _this, _args| {
        Err(Error::js_named("TypeError", "nope"))
    })
    .unwrap();
    rt.global().set("g", g).unwrap();
    let out = rt
        .eval("let e2; try { g() } catch (x) { e2 = x } e2 instanceof TypeError")
        .unwrap();
    assert_eq!(out.as_bool(), Some(true));
}

// -- #42: error reporting -------------------------------------------------------

#[test]
fn error_message_and_stack_keep_embedded_nul() {
    let rt = Runtime::new().unwrap();
    let err = rt.eval("throw new Error('a\\0b')").unwrap_err();
    match err {
        Error::JsException { message, stack, .. } => {
            assert_eq!(message, "a\0b");
            let stack = stack.expect("stack");
            assert!(stack.starts_with("Error: a\0b"), "{stack:?}");
        }
        other => panic!("unexpected {other:?}"),
    }

    // A non-object throw goes through `String(value)`.
    let err = rt.eval("throw 'x\\0y'").unwrap_err();
    match err {
        Error::JsException { message, .. } => assert_eq!(message, "x\0y"),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn rust_error_message_with_nul_reaches_js_intact() {
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "f", 0, |_rt, _this, _args| {
        Err(Error::RuntimeError("p\0q".into()))
    })
    .unwrap();
    rt.global().set("f", f).unwrap();
    let out = rt
        .eval("let e; try { f() } catch (x) { e = x } e.message === 'p\\0q'")
        .unwrap();
    assert_eq!(out.as_bool(), Some(true));
}

#[test]
fn display_keeps_class_name_unless_message_has_prefix() {
    let rt = Runtime::new().unwrap();
    let err = rt
        .eval("throw new TypeError('TypeErrors happen')")
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "JavaScript exception: TypeError: TypeErrors happen"
    );

    let err = Error::js_named("TypeError", "TypeError: already prefixed");
    assert_eq!(
        err.to_string(),
        "JavaScript exception: TypeError: already prefixed"
    );
    let err = Error::js_named("RangeError", "out of range");
    assert_eq!(
        err.to_string(),
        "JavaScript exception: RangeError: out of range"
    );
    assert_eq!(
        Error::js("plain").to_string(),
        "JavaScript exception: plain"
    );
}

#[test]
fn strict_equals_is_false_across_runtimes_for_primitives() {
    let a = Runtime::new().unwrap();
    let b = Runtime::new().unwrap();
    assert!(!Value::from_number(&a, 1.0).strict_equals(&Value::from_number(&b, 1.0)));
    assert!(!Value::from_bool(&a, true).strict_equals(&Value::from_bool(&b, true)));
    assert!(!Value::null(&a).strict_equals(&Value::null(&b)));
    assert!(Value::from_number(&a, 1.0).strict_equals(&Value::from_number(&a, 1.0)));
}

// -- #43: no stale pending errors ----------------------------------------------

#[test]
fn predicate_on_revoked_proxy_leaves_no_stale_error() {
    let rt = Runtime::new().unwrap();
    let obj = rt
        .eval("var r = Proxy.revocable([], {}); r.revoke(); r.proxy")
        .unwrap()
        .into_object()
        .unwrap();
    // Predicates on an exotic object report a plain answer; whatever the
    // engine does internally, no error may be left behind for the next call.
    // (The sentinel paths themselves are covered by unit tests in
    // `src/error.rs`, which inject a pending error directly.)
    let _ = obj.is_array();
    let _ = Value::from(obj).into_array();
    let v = rt.eval("1 + 1").unwrap();
    assert_eq!(v.as_number(), Some(2.0));
    let g = rt.global().get("r").unwrap();
    assert!(g.is_object());
}
