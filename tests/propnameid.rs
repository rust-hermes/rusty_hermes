//! Tests for `PropNameId`, among the JSI APIs added in the 2026 Hermes static_h
//! update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{HostObject, Object, PropNameId, Runtime, Value};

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
