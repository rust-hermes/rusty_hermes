// These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::cell::RefCell;
use std::rc::Rc;

use rusty_hermes::{Object, PromiseRejectionTracker, Runtime, RuntimeConfig, Value};

#[derive(Default)]
struct Log {
    unhandled: Vec<(u64, String)>,
    handled: Vec<u64>,
}

struct Recorder(Rc<RefCell<Log>>);

impl PromiseRejectionTracker for Recorder {
    fn unhandled<'a>(&self, _rt: &'a Runtime, id: u64, reason: &Value<'a>, promise: &Object<'a>) {
        assert!(promise.get("then").unwrap().is_object(), "not a promise");
        let message = reason
            .duplicate()
            .and_then(Value::into_object)
            .and_then(|e| e.get("message"))
            .and_then(|m| m.to_rust_string())
            .unwrap_or_default();
        self.0.borrow_mut().unhandled.push((id, message));
    }

    fn handled<'a>(&self, _rt: &'a Runtime, id: u64, _reason: &Value<'a>, _promise: &Object<'a>) {
        self.0.borrow_mut().handled.push(id);
    }
}

// The engine's tracker waits for a handler with setTimeout; give it timers
// that the test fires explicitly.
const TIMERS: &str = r#"
    globalThis.__timers = [];
    globalThis.setTimeout = (f) => { __timers.push(f); return __timers.length; };
    globalThis.clearTimeout = (id) => { __timers[id - 1] = null; };
    globalThis.__fireTimers = () => { for (const f of __timers.splice(0)) if (f) f(); };
"#;

fn runtime_with_tracker() -> (Runtime, Rc<RefCell<Log>>) {
    let rt = Runtime::new().unwrap();
    rt.eval(TIMERS).unwrap();
    let log = Rc::new(RefCell::new(Log::default()));
    rt.set_promise_rejection_tracker(Recorder(Rc::clone(&log)))
        .unwrap();
    (rt, log)
}

#[test]
fn reports_an_unhandled_rejection_once_the_timer_fires() {
    let (rt, log) = runtime_with_tracker();
    rt.eval("Promise.reject(new Error('boom'))").unwrap();
    rt.drain_microtasks().unwrap();
    assert!(
        log.borrow().unhandled.is_empty(),
        "reported before the timer fired"
    );
    rt.eval("__fireTimers()").unwrap();
    assert_eq!(log.borrow().unhandled, vec![(0, "boom".to_string())]);
    assert!(log.borrow().handled.is_empty());
}

#[test]
fn a_late_handler_is_reported_as_handled() {
    let (rt, log) = runtime_with_tracker();
    rt.eval("globalThis.p = Promise.reject(new TypeError('late'))")
        .unwrap();
    rt.drain_microtasks().unwrap();
    rt.eval("__fireTimers()").unwrap();
    assert_eq!(log.borrow().unhandled.len(), 1);
    rt.eval("p.catch(() => {})").unwrap();
    rt.drain_microtasks().unwrap();
    assert_eq!(log.borrow().handled, vec![0]);
}

#[test]
fn a_handler_attached_in_time_is_not_reported() {
    let (rt, log) = runtime_with_tracker();
    rt.eval("Promise.reject(new Error('caught')).catch(() => {})")
        .unwrap();
    rt.drain_microtasks().unwrap();
    rt.eval("__fireTimers()").unwrap();
    assert!(log.borrow().unhandled.is_empty());
}

#[test]
fn non_error_reasons_are_reported_too() {
    let (rt, log) = runtime_with_tracker();
    rt.eval("Promise.reject(42)").unwrap();
    rt.drain_microtasks().unwrap();
    rt.eval("__fireTimers()").unwrap();
    assert_eq!(log.borrow().unhandled, vec![(0, String::new())]);
}

#[test]
fn works_with_hermes_internal_disabled() {
    let config = RuntimeConfig::builder()
        .enable_hermes_internal(false)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    rt.eval(TIMERS).unwrap();
    let log = Rc::new(RefCell::new(Log::default()));
    rt.set_promise_rejection_tracker(Recorder(Rc::clone(&log)))
        .unwrap();
    rt.eval("Promise.reject(new Error('still'))").unwrap();
    rt.drain_microtasks().unwrap();
    rt.eval("__fireTimers()").unwrap();
    assert_eq!(log.borrow().unhandled, vec![(0, "still".to_string())]);
}
