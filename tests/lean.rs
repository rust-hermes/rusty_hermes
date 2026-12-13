//! The lean engine, without the `compiler` feature: bytecode runs, source
//! does not, and the crate's own helpers (shipped as bytecode) still work.
//!
//! Run with `cargo test --no-default-features --test lean`.
#![cfg(not(feature = "compiler"))]

use rusty_hermes::{Function, Runtime, Value};

/// Bytecode of the linked engine's version: the crate's helper script, which
/// evaluates to an object holding `constructorFactory`.
const BYTECODE: &[u8] = include_bytes!("../src/helpers.hbc");

#[test]
fn runs_bytecode() {
    let rt = Runtime::new().unwrap();
    assert!(Runtime::is_hermes_bytecode(BYTECODE));
    let helpers = rt.eval_bytes(BYTECODE, "helpers.js").unwrap();
    let helpers = helpers.into_object().unwrap();
    assert!(helpers.get("constructorFactory").unwrap().is_object());

    let prepared = rt.prepare_javascript_bytes(BYTECODE, "helpers.js").unwrap();
    let again = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert!(again.is_object());
}

#[test]
fn source_is_an_error() {
    let rt = Runtime::new().unwrap();
    assert!(rt.eval_bytes(b"1 + 2", "a.js").is_err());
    assert!(rt.prepare_javascript_bytes(b"1 + 2", "a.js").is_err());
    // The runtime is still usable afterwards.
    assert!(rt.global().has("Object").unwrap());
}

#[test]
fn js_eval_and_function_throw() {
    let rt = Runtime::new().unwrap();
    for name in ["eval", "Function"] {
        let f = rt.global().get(name).unwrap().into_function().unwrap();
        let src = rusty_hermes::JsString::new(&rt, "1").unwrap();
        assert!(f.call(&[src.into()]).is_err(), "{name}");
    }
}

#[test]
fn constructors_work_without_a_compiler() {
    let rt = Runtime::new().unwrap();
    let point = Function::from_constructor(&rt, "Point", 2, |rt, this, args| {
        let this = this.duplicate()?.into_object()?;
        this.set("x", &args[0])?;
        Ok(Value::undefined(rt))
    })
    .unwrap();
    let p = point
        .call_as_constructor(&[Value::from_number(&rt, 3.0)])
        .unwrap()
        .into_object()
        .unwrap();
    assert_eq!(p.get("x").unwrap().as_number(), Some(3.0));
    // Without `new` it throws, as the helper script makes it.
    assert!(point.call(&[Value::from_number(&rt, 3.0)]).is_err());
}
