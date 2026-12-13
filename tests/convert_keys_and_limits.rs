//! Regression tests for #41 (map/enum `FromJs` keys) and #39 (strings over
//! the engine's length limit).
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::collections::{BTreeMap, HashMap};

use rusty_hermes::{Error, FromJs, JsString, Object, PropNameId, Runtime, hermes_op};

// -- #41: own keys only, lone-surrogate keys ----------------------------------

#[derive(FromJs, Debug, PartialEq)]
enum Shape {
    Circle(f64),
    Empty,
}

#[test]
fn object_keys_excludes_inherited_properties() {
    let rt = Runtime::new().unwrap();
    rt.eval("Object.prototype.polyfill = 1;").unwrap();
    let obj = rt.eval("({a: 1, b: 2})").unwrap().into_object().unwrap();

    assert_eq!(obj.property_names().unwrap().len().unwrap(), 3);
    let keys = obj.keys().unwrap();
    assert_eq!(keys.len().unwrap(), 2);
    let names: Vec<String> = (0..2)
        .map(|i| String::from_js(&rt, &keys.get(i).unwrap()).unwrap())
        .collect();
    assert_eq!(names, ["a", "b"]);
}

#[test]
fn object_keys_skips_non_enumerable_and_symbols() {
    let rt = Runtime::new().unwrap();
    let obj = rt
        .eval(
            "var o = {a: 1, [Symbol('s')]: 2};
             Object.defineProperty(o, 'hidden', {value: 3, enumerable: false});
             o",
        )
        .unwrap()
        .into_object()
        .unwrap();
    assert_eq!(obj.keys().unwrap().len().unwrap(), 1);
}

#[test]
fn object_keys_is_not_affected_by_replacing_the_global() {
    let rt = Runtime::new().unwrap();
    rt.eval("Object.keys = function () { return ['x', 'y', 'z']; };")
        .unwrap();
    let obj = rt.eval("({a: 1})").unwrap().into_object().unwrap();
    assert_eq!(obj.keys().unwrap().len().unwrap(), 1);
    let map = HashMap::<String, f64>::from_js(&rt, &obj.into()).unwrap();
    assert_eq!(map, HashMap::from([("a".to_string(), 1.0)]));

    rt.eval("delete Object.keys;").unwrap();
    let obj = Object::new(&rt).unwrap();
    obj.set("k", 2.0).unwrap();
    assert_eq!(obj.keys().unwrap().len().unwrap(), 1);
}

#[test]
fn maps_ignore_inherited_properties() {
    let rt = Runtime::new().unwrap();
    rt.eval("Object.prototype.polyfill = 1;").unwrap();
    let v = rt.eval("({a: 1})").unwrap();
    let map = HashMap::<String, f64>::from_js(&rt, &v).unwrap();
    assert_eq!(map, HashMap::from([("a".to_string(), 1.0)]));
    let map = BTreeMap::<String, f64>::from_js(&rt, &v).unwrap();
    assert_eq!(map, BTreeMap::from([("a".to_string(), 1.0)]));

    // Inherited from a non-Object.prototype parent as well.
    let v = rt
        .eval("var o = Object.create({inherited: 5}); o.own = 6; o")
        .unwrap();
    let map = HashMap::<String, f64>::from_js(&rt, &v).unwrap();
    assert_eq!(map, HashMap::from([("own".to_string(), 6.0)]));
}

#[test]
fn enums_ignore_inherited_properties() {
    let rt = Runtime::new().unwrap();
    rt.eval("Object.prototype.polyfill = 1;").unwrap();
    let v = rt.eval("({Circle: 2})").unwrap();
    assert_eq!(Shape::from_js(&rt, &v).unwrap(), Shape::Circle(2.0));
    let v = rt.eval("'Empty'").unwrap();
    assert_eq!(Shape::from_js(&rt, &v).unwrap(), Shape::Empty);
}

#[test]
fn maps_read_values_of_lone_surrogate_keys() {
    let rt = Runtime::new().unwrap();
    let v = rt.eval("({'\\ud800': 1, b: 2})").unwrap();
    let map = HashMap::<String, f64>::from_js(&rt, &v).unwrap();
    assert_eq!(map.len(), 2);
    assert_eq!(map["\u{FFFD}"], 1.0);
    assert_eq!(map["b"], 2.0);
}

#[test]
fn enum_with_lone_surrogate_key_reports_unknown_variant() {
    let rt = Runtime::new().unwrap();
    let v = rt.eval("({'\\ud800': 1})").unwrap();
    match Shape::from_js(&rt, &v) {
        Err(Error::UnknownVariant(name)) => assert_eq!(name, "\u{FFFD}"),
        other => panic!("unexpected {other:?}"),
    }
}

// -- #39: strings over the engine limit ---------------------------------------

/// Longer than Hermes's string length limit (2^28 code units). The buffers
/// are zeroed allocations, so untouched pages cost no real memory.
const TOO_LONG: usize = (1 << 28) + 16;

fn assert_range_error<T: std::fmt::Debug>(r: rusty_hermes::Result<T>) {
    match r {
        Err(Error::JsException { name, .. }) => assert_eq!(name.as_deref(), Some("RangeError")),
        other => panic!("expected RangeError, got {other:?}"),
    }
}

#[hermes_op]
fn huge_string() -> String {
    String::from_utf8(vec![0u8; TOO_LONG]).unwrap()
}

#[test]
fn strings_over_the_limit_are_errors_not_panics() {
    let rt = Runtime::new().unwrap();

    {
        let bytes = vec![0u8; TOO_LONG];
        let big = std::str::from_utf8(&bytes).unwrap();
        assert_range_error(JsString::new(&rt, big));
        assert_range_error(PropNameId::from_utf8(&rt, big));
        assert_range_error(rt.global().set("big", big));
        let arr = rusty_hermes::Array::new(&rt, 1).unwrap();
        assert_range_error(arr.set(0, big));
        // Setting a property with an over-long key fails as well.
        assert_range_error(rt.global().set(big, 1.0));
    }
    {
        let units = vec![0u16; TOO_LONG];
        assert_range_error(JsString::from_utf16(&rt, &units));
        assert_range_error(PropNameId::from_utf16(&rt, &units));
    }

    // The runtime is still usable.
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
    assert!(JsString::new(&rt, "ok").is_ok());

    // An op returning an over-long string throws a RangeError into JS.
    huge_string::register(&rt).unwrap();
    let caught = rt
        .eval("try { huge_string(); 'no error' } catch (e) { e.name }")
        .unwrap();
    assert_eq!(String::from_js(&rt, &caught).unwrap(), "RangeError");
}
