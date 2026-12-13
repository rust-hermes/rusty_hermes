// These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::cell::RefCell;
use std::rc::Rc;

use rusty_hermes::{Function, Persistent, Runtime, Value, ValueKind};

#[test]
fn keeps_a_function_usable_after_the_local_handle_is_gone() {
    let rt = Runtime::new().unwrap();
    let kept = {
        let f = rt.eval("(x) => x * 2").unwrap();
        Persistent::new(f)
    };
    rt.collect_garbage("test").unwrap();
    let f = kept.get(&rt).unwrap().into_function().unwrap();
    let out = f.call(&[Value::from_number(&rt, 21.0)]).unwrap();
    assert_eq!(out.as_number(), Some(42.0));
    // `get` can be repeated.
    assert!(kept.get(&rt).unwrap().is_object());
    assert_eq!(kept.kind(), ValueKind::Object);
}

#[test]
fn primitives_round_trip() {
    let rt = Runtime::new().unwrap();
    let n = Persistent::new(Value::from_number(&rt, 7.0));
    assert_eq!(n.get(&rt).unwrap().as_number(), Some(7.0));
    assert!(n.is_alive());
    let u = Persistent::new(Value::undefined(&rt));
    assert!(u.get(&rt).unwrap().is_undefined());
    let s = Persistent::new(rt.eval("'str'").unwrap());
    assert_eq!(s.get(&rt).unwrap().to_rust_string().unwrap(), "str");
}

#[test]
fn preserves_identity_across_garbage_collection() {
    let rt = Runtime::new().unwrap();
    let kept = Persistent::new(rt.eval("globalThis.o = {a: 1}; o").unwrap());
    rt.collect_garbage("test").unwrap();
    let again = rt.eval("o").unwrap();
    assert!(kept.get(&rt).unwrap().strict_equals(&again));
}

#[test]
fn rejects_a_different_runtime() {
    let a = Runtime::new().unwrap();
    let b = Runtime::new().unwrap();
    let kept = Persistent::new(a.eval("({})").unwrap());
    let err = kept.get(&b).unwrap_err();
    assert!(err.to_string().contains("different runtime"), "{err}");
    assert!(kept.belongs_to(&a));
    assert!(!kept.belongs_to(&b));
}

#[test]
fn outlives_its_runtime_safely() {
    let kept = {
        let rt = Runtime::new().unwrap();
        Persistent::new(rt.eval("({big: 'x'.repeat(1000)})").unwrap())
    };
    assert!(!kept.is_alive());
    let other = Runtime::new().unwrap();
    assert!(kept.get(&other).is_err());
    assert!(!kept.belongs_to(&other));
    let copy = kept.clone();
    assert!(!copy.is_alive());
    assert_eq!(format!("{copy:?}"), "Persistent(Object, dead)");
    drop(copy);
    // Must not touch the freed runtime.
    drop(kept);
}

#[test]
fn clone_and_into_value_share_the_object() {
    let rt = Runtime::new().unwrap();
    let kept = Persistent::new(rt.eval("({v: 3})").unwrap());
    let copy = kept.clone();
    let obj = kept.into_value(&rt).unwrap().into_object().unwrap();
    assert_eq!(obj.get("v").unwrap().as_number(), Some(3.0));
    let obj2 = copy.get(&rt).unwrap();
    assert!(Value::from(obj).strict_equals(&obj2));
}

#[test]
fn into_value_rejects_the_wrong_runtime() {
    let a = Runtime::new().unwrap();
    let b = Runtime::new().unwrap();
    let kept = Persistent::new(a.eval("({})").unwrap());
    assert!(kept.clone().into_value(&b).is_err());
    assert!(kept.into_value(&a).unwrap().is_object());
}

#[test]
fn stores_a_callback_for_a_later_turn() {
    // The event-loop case: JavaScript hands a callback to Rust, which calls
    // it after the host function has returned.
    let rt = Runtime::new().unwrap();
    let slot: Rc<RefCell<Option<Persistent>>> = Rc::new(RefCell::new(None));
    let later = {
        let slot = Rc::clone(&slot);
        Function::from_closure(&rt, "later", 1, move |rt, _this, args| {
            *slot.borrow_mut() = Some(Persistent::new(args[0].duplicate()?));
            Ok(Value::undefined(rt))
        })
        .unwrap()
    };
    rt.global().set("later", later).unwrap();
    rt.eval("globalThis.got = null; later((v) => { got = v; })")
        .unwrap();
    let callback = slot.borrow_mut().take().unwrap();
    let f = callback.into_value(&rt).unwrap().into_function().unwrap();
    f.call(&[Value::from_number(&rt, 5.0)]).unwrap();
    assert_eq!(rt.eval("got").unwrap().as_number(), Some(5.0));
}
