//! Tests for per-runtime data (`Runtime::set_data` / `Runtime::data`).
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rusty_hermes::{Function, Persistent, Runtime, RuntimeDataKey, Value};

const KEY_A: RuntimeDataKey =
    RuntimeDataKey::new(0x7c0e1d2a, 0x9b4f, 0x4c1e, 0x8a57, 0x3f2b6d9e0c41);
const KEY_B: RuntimeDataKey = RuntimeDataKey::from_u128(0x0b5d7a16_2f3c_4e89_b1a4_c6d8e0f2a735);

/// Records its label in a shared log when dropped.
struct Tracked {
    label: &'static str,
    log: Rc<RefCell<Vec<&'static str>>>,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.log.borrow_mut().push(self.label);
    }
}

fn tracked(label: &'static str, log: &Rc<RefCell<Vec<&'static str>>>) -> Tracked {
    Tracked {
        label,
        log: log.clone(),
    }
}

// -- keys ---------------------------------------------------------------------

#[test]
fn key_fields_match_u128() {
    assert_eq!(
        KEY_A,
        RuntimeDataKey::from_u128(0x7c0e1d2a_9b4f_4c1e_8a57_3f2b6d9e0c41)
    );
    assert_eq!(KEY_A.as_u128(), 0x7c0e1d2a_9b4f_4c1e_8a57_3f2b6d9e0c41);
    assert_eq!(KEY_A.to_string(), "7c0e1d2a-9b4f-4c1e-8a57-3f2b6d9e0c41");
    assert_eq!(
        format!("{KEY_B:?}"),
        "RuntimeDataKey(0b5d7a16-2f3c-4e89-b1a4-c6d8e0f2a735)"
    );
    assert_ne!(KEY_A, KEY_B);
}

#[test]
#[should_panic(expected = "reserved")]
fn nil_key_is_rejected() {
    let _ = RuntimeDataKey::from_u128(std::hint::black_box(0));
}

#[test]
#[should_panic(expected = "reserved")]
fn tombstone_key_is_rejected() {
    let _ = RuntimeDataKey::new(0xffffffff, 0xffff, 0xffff, 0xffff, 0x0fffffffffff);
}

#[test]
#[should_panic(expected = "48 bits")]
fn oversized_node_is_rejected() {
    let _ = RuntimeDataKey::new(1, 2, 3, 4, std::hint::black_box(1 << 48));
}

#[test]
fn keys_next_to_the_reserved_ones_work() {
    let rt = Runtime::new().unwrap();
    let keys = [
        RuntimeDataKey::from_u128(1),
        RuntimeDataKey::from_u128(1 << 64),
        RuntimeDataKey::from_u128(u128::MAX),
        RuntimeDataKey::from_u128(0xffffffff_ffff_ffff_ffff_0ffffffffffe),
    ];
    for (i, key) in keys.into_iter().enumerate() {
        rt.set_data(key, i);
    }
    for (i, key) in keys.into_iter().enumerate() {
        assert_eq!(rt.data::<usize>(key).as_deref(), Some(&i));
    }
}

// -- set / get ------------------------------------------------------------------

#[test]
fn set_and_get() {
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, String::from("hello"));
    rt.set_data(KEY_B, 7u32);
    assert_eq!(rt.data::<String>(KEY_A).unwrap().as_str(), "hello");
    assert_eq!(*rt.data::<u32>(KEY_B).unwrap(), 7);
    // Every read hands out the same allocation.
    let first = rt.data::<String>(KEY_A).unwrap();
    let second = rt.data::<String>(KEY_A).unwrap();
    assert!(Rc::ptr_eq(&first, &second));
}

#[test]
fn missing_key_is_none() {
    let rt = Runtime::new().unwrap();
    assert!(rt.data::<u32>(KEY_A).is_none());
    rt.set_data(KEY_A, 1u32);
    assert!(rt.data::<u32>(KEY_B).is_none());
}

#[test]
fn wrong_type_is_none() {
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, 1u32);
    assert!(rt.data::<i32>(KEY_A).is_none());
    assert!(rt.data::<String>(KEY_A).is_none());
    assert_eq!(*rt.data::<u32>(KEY_A).unwrap(), 1);
}

#[test]
fn data_is_per_runtime() {
    let a = Runtime::new().unwrap();
    let b = Runtime::new().unwrap();
    a.set_data(KEY_A, 1u32);
    assert!(b.data::<u32>(KEY_A).is_none());
    b.set_data(KEY_A, 2u32);
    assert_eq!(*a.data::<u32>(KEY_A).unwrap(), 1);
    assert_eq!(*b.data::<u32>(KEY_A).unwrap(), 2);
}

#[test]
fn many_keys_survive_map_growth() {
    let rt = Runtime::new().unwrap();
    let key = |i: u64| RuntimeDataKey::new(0x1234_5678, 0x9abc, 0x4def, 0x8000, i + 1);
    let first = {
        rt.set_data(key(0), 0u64);
        rt.data::<u64>(key(0)).unwrap()
    };
    for i in 1..500 {
        rt.set_data(key(i), i);
    }
    for i in 0..500 {
        assert_eq!(*rt.data::<u64>(key(i)).unwrap(), i);
    }
    assert!(Rc::ptr_eq(&first, &rt.data::<u64>(key(0)).unwrap()));
}

// -- release --------------------------------------------------------------------

#[test]
fn overwrite_drops_the_old_value() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, tracked("first", &log));
    assert!(log.borrow().is_empty());
    rt.set_data(KEY_A, tracked("second", &log));
    assert_eq!(*log.borrow(), ["first"]);
    assert_eq!(rt.data::<Tracked>(KEY_A).unwrap().label, "second");
    // Overwriting with another type changes what `data` accepts.
    rt.set_data(KEY_A, 5u8);
    assert_eq!(*log.borrow(), ["first", "second"]);
    assert!(rt.data::<Tracked>(KEY_A).is_none());
    assert_eq!(*rt.data::<u8>(KEY_A).unwrap(), 5);
}

#[test]
fn runtime_drop_drops_values() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, tracked("a", &log));
    rt.set_data(KEY_B, tracked("b", &log));
    assert!(log.borrow().is_empty());
    drop(rt);
    let mut dropped = log.borrow().clone();
    dropped.sort_unstable();
    assert_eq!(dropped, ["a", "b"]);
}

#[test]
fn held_rc_outlives_overwrite_and_runtime() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, tracked("first", &log));
    let first = rt.data::<Tracked>(KEY_A).unwrap();
    rt.set_data(KEY_A, tracked("second", &log));
    let second = rt.data::<Tracked>(KEY_A).unwrap();
    drop(rt);
    // The runtime let go of both, but the values are still held here.
    assert!(log.borrow().is_empty());
    assert_eq!(first.label, "first");
    assert_eq!(second.label, "second");
    drop(first);
    assert_eq!(*log.borrow(), ["first"]);
    drop(second);
    assert_eq!(*log.borrow(), ["first", "second"]);
}

#[test]
fn persistent_in_data_is_released_with_the_runtime() {
    let rt = Runtime::new().unwrap();
    let kept = Persistent::new(rt.eval("({ answer: 42 })").unwrap());
    rt.set_data(KEY_A, kept);
    {
        let obj = rt.data::<Persistent>(KEY_A).unwrap().get(&rt).unwrap();
        let answer = obj.into_object().unwrap().get("answer").unwrap();
        assert_eq!(answer.as_number(), Some(42.0));
    }
    // Overwriting releases the handle while the runtime is in use.
    rt.set_data(KEY_A, Persistent::new(rt.eval("'text'").unwrap()));
    rt.collect_garbage("test").unwrap();
    // Dropping the runtime releases the remaining handle from the deleter.
    rt.set_data(KEY_B, Persistent::new(rt.eval("({})").unwrap()));
    drop(rt);
}

// -- reentrancy -------------------------------------------------------------------

/// Calls back into the runtime's data from `Drop`, as a value holding a raw
/// runtime pointer could.
struct Reentrant {
    rt: *mut libhermes_sys::HermesRt,
    seen: Rc<RefCell<Vec<Option<u32>>>>,
    set_on_drop: Option<u32>,
}

impl Drop for Reentrant {
    fn drop(&mut self) {
        let rt = unsafe { Runtime::borrow_raw(self.rt) };
        self.seen
            .borrow_mut()
            .push(rt.data::<u32>(KEY_A).map(|v| *v));
        if let Some(v) = self.set_on_drop {
            rt.set_data(KEY_A, v);
        }
        rt.set_data(KEY_B, 99u32);
    }
}

#[test]
fn drop_may_use_runtime_data_during_overwrite() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let rt = Runtime::new().unwrap();
    rt.set_data(
        KEY_A,
        Reentrant {
            rt: rt.as_raw(),
            seen: seen.clone(),
            set_on_drop: Some(3),
        },
    );
    rt.set_data(KEY_A, 1u32);
    // The old value saw the new one already in place, then replaced it.
    assert_eq!(*seen.borrow(), [Some(1)]);
    assert_eq!(*rt.data::<u32>(KEY_A).unwrap(), 3);
    assert_eq!(*rt.data::<u32>(KEY_B).unwrap(), 99);
}

#[test]
fn drop_during_runtime_teardown_sees_no_data() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let dropped = Rc::new(Cell::new(0));
    struct CountDrop(Rc<Cell<u32>>);
    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let rt = Runtime::new().unwrap();
    rt.set_data(
        KEY_B,
        Reentrant {
            rt: rt.as_raw(),
            seen: seen.clone(),
            set_on_drop: None,
        },
    );
    rt.set_data(KEY_A, CountDrop(dropped.clone()));
    drop(rt);
    // The read found nothing, whichever entry the engine released first, and
    // the value set from `Drop` was not stored in the dying runtime.
    assert_eq!(*seen.borrow(), [None]);
    assert_eq!(dropped.get(), 1);
}

// -- host functions ---------------------------------------------------------------

#[test]
fn shared_between_host_functions() {
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, RefCell::new(Vec::<f64>::new()));

    let push = Function::from_closure(&rt, "push", 1, |rt, _this, args| {
        let items = rt.data::<RefCell<Vec<f64>>>(KEY_A).unwrap();
        items.borrow_mut().push(args[0].as_number().unwrap());
        Ok(Value::undefined(rt))
    })
    .unwrap();
    let sum = Function::from_closure(&rt, "sum", 0, |rt, _this, _args| {
        let items = rt.data::<RefCell<Vec<f64>>>(KEY_A).unwrap();
        let total = items.borrow().iter().sum();
        Ok(Value::from_number(rt, total))
    })
    .unwrap();
    rt.global().set("push", push).unwrap();
    rt.global().set("sum", sum).unwrap();

    let total = rt.eval("push(1); push(2); push(39); sum()").unwrap();
    assert_eq!(total.as_number(), Some(42.0));
    assert_eq!(
        *rt.data::<RefCell<Vec<f64>>>(KEY_A).unwrap().borrow(),
        [1.0, 2.0, 39.0]
    );
}

#[test]
fn host_function_can_replace_data_it_is_reading() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let rt = Runtime::new().unwrap();
    rt.set_data(KEY_A, tracked("old", &log));

    let log_in = log.clone();
    let swap = Function::from_closure(&rt, "swap", 0, move |rt, _this, _args| {
        let old = rt.data::<Tracked>(KEY_A).unwrap();
        rt.set_data(KEY_A, tracked("new", &log_in));
        // Still readable: the `Rc` keeps it alive past the overwrite.
        assert_eq!(old.label, "old");
        assert!(log_in.borrow().is_empty());
        Ok(Value::undefined(rt))
    })
    .unwrap();
    rt.global().set("swap", swap).unwrap();
    rt.eval("swap()").unwrap();

    assert_eq!(*log.borrow(), ["old"]);
    assert_eq!(rt.data::<Tracked>(KEY_A).unwrap().label, "new");
}
