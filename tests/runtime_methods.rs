//! Tests for Hermes-specific runtime methods, among the JSI APIs added in the
//! 2026 Hermes static_h update.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{JsString, Runtime, RuntimeConfig};

// -- Hermes-specific runtime methods ------------------------------------------

#[test]
fn object_for_id_round_trips() {
    let rt = Runtime::new().unwrap();
    let obj = rt.eval("({ answer: 42 })").unwrap().into_object().unwrap();
    let id = obj.unique_id();

    let found = rt.object_for_id(id).expect("object is alive");
    assert_eq!(found.unique_id(), id);
    assert!(found.strict_equals(&obj));
}

#[test]
fn object_for_id_is_none_for_unknown_and_non_object_ids() {
    let rt = Runtime::new().unwrap();
    assert!(rt.object_for_id(0).is_none());
    assert!(rt.object_for_id(u64::MAX).is_none());

    // A string has an ID too, but it is not an object.
    let s = JsString::new(&rt, "not an object").unwrap();
    assert!(rt.object_for_id(s.unique_id()).is_none());
}

#[test]
fn object_for_id_is_none_after_collection() {
    let rt = Runtime::new().unwrap();
    let id = rt
        .eval("({ gone: true })")
        .unwrap()
        .into_object()
        .unwrap()
        .unique_id();
    rt.collect_garbage("test").unwrap();
    assert!(rt.object_for_id(id).is_none());
}

#[test]
fn io_tracking_info_is_a_json_array() {
    // The open-source engine has no page-access tracker, so nothing is
    // recorded with or without `track_io`.
    for track_io in [false, true] {
        let config = RuntimeConfig::builder().track_io(track_io).build();
        let rt = Runtime::with_config(config).unwrap();
        rt.eval("1 + 1").unwrap();
        assert_eq!(rt.io_tracking_info_json().unwrap(), "[]");
    }
}
