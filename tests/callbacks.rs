//! Host callbacks: values from other runtimes, panics in callbacks the engine
//! makes, and the crate's JavaScript helpers under tampered globals.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::cell::RefCell;
use std::rc::Rc;

use rusty_hermes::{
    Function, HostObject, JsString, Object, PromiseRejectionTracker, PropNameId, Runtime, Value,
};

/// Runs `f` with a second runtime that lives as long as `f` runs, then frees
/// it. `f` gets it as `&'static`, so closures can capture it and return its
/// values with any lifetime; everything that refers to it must be dropped
/// before `f` returns (the runtimes and closures `f` creates are).
fn with_foreign_runtime(f: impl FnOnce(&'static Runtime)) {
    let other: &'static Runtime = Box::leak(Box::new(Runtime::new().unwrap()));
    f(other);
    // SAFETY: `other` came from `Box::leak` above, and nothing `f` created
    // outlives `f`.
    drop(unsafe { Box::from_raw(std::ptr::from_ref(other).cast_mut()) });
}

fn error_message(rt: &Runtime, code: &str) -> String {
    rt.eval(&format!(
        "(() => {{ try {{ {code}; return 'no error'; }} catch (e) {{ return String(e.message); }} }})()"
    ))
    .unwrap()
    .to_rust_string()
    .unwrap()
}

// -- values from another runtime (#38) -------------------------------------------------------

#[test]
fn closure_returning_a_foreign_value_throws() {
    with_foreign_runtime(|other| {
        let rt = Runtime::new().unwrap();
        let f = Function::from_closure(&rt, "foreign", 0, move |_rt, _this, _args| {
            Ok(JsString::new(other, "from the other runtime")?.into())
        })
        .unwrap();
        rt.global().set("foreign", f).unwrap();
        let message = error_message(&rt, "foreign()");
        assert!(message.contains("different runtime"), "{message}");

        // An object from the other runtime too, and the call from Rust fails.
        let g = Function::from_closure(&rt, "foreignObject", 0, move |_rt, _this, _args| {
            Ok(Object::new(other)?.into())
        })
        .unwrap();
        assert!(g.call(&[]).is_err());
        // Both runtimes still work.
        assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
        assert_eq!(other.eval("2 + 2").unwrap().as_number(), Some(4.0));
    });
}

#[test]
fn closure_returning_its_own_value_still_works() {
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "own", 0, |rt, _this, _args| {
        Ok(JsString::new(rt, "mine")?.into())
    })
    .unwrap();
    rt.global().set("own", f).unwrap();
    assert_eq!(rt.eval("own()").unwrap().to_rust_string().unwrap(), "mine");
}

struct ForeignHost(&'static Runtime);

impl HostObject for ForeignHost {
    fn get<'a>(&self, rt: &'a Runtime, name: &PropNameId<'a>) -> rusty_hermes::Result<Value<'a>> {
        match name.to_rust_string()?.as_str() {
            "foreign" => Ok(Object::new(self.0)?.into()),
            _ => Ok(Value::from_number(rt, 1.0)),
        }
    }

    fn property_names<'a>(&self, rt: &'a Runtime) -> rusty_hermes::Result<Vec<PropNameId<'a>>> {
        Ok(vec![
            PropNameId::from_utf8(rt, "own")?,
            PropNameId::from_utf8(self.0, "foreign")?,
        ])
    }
}

#[test]
fn host_object_returning_foreign_values_throws() {
    with_foreign_runtime(|other| {
        let rt = Runtime::new().unwrap();
        let obj = Object::from_host_object(&rt, ForeignHost(other)).unwrap();
        rt.global().set("host", obj).unwrap();

        assert_eq!(rt.eval("host.own").unwrap().as_number(), Some(1.0));
        let message = error_message(&rt, "host.foreign");
        assert!(message.contains("different runtime"), "{message}");
        let message = error_message(&rt, "Object.keys(host)");
        assert!(message.contains("different runtime"), "{message}");
        assert_eq!(other.eval("2 + 2").unwrap().as_number(), Some(4.0));
    });
}

// -- panics in engine callbacks (#44) --------------------------------------------------------

// Without unwinding (wasm targets) a panic aborts the process instead.
#[cfg(panic = "unwind")]
mod panics {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use rusty_hermes::{EventLoopControl, Runtime, RuntimeConfig, Task};

    #[derive(Clone, Default)]
    struct PanickingLoop {
        scheduled: Arc<AtomicUsize>,
        kept: Arc<Mutex<Vec<Task>>>,
    }

    impl EventLoopControl for PanickingLoop {
        fn schedule_task(&self, task: Task) {
            // Keep every other task, so both paths are exercised.
            if self.scheduled.fetch_add(1, Ordering::SeqCst) % 2 == 1 {
                self.kept.lock().unwrap().push(task);
            }
            panic!("schedule_task panicked");
        }

        fn register_task_queue_source(&self) -> u64 {
            panic!("register_task_queue_source panicked");
        }

        fn unregister_task_queue_source(&self, _source_id: u64) {
            panic!("unregister_task_queue_source panicked");
        }
    }

    #[test]
    fn panic_in_schedule_task_does_not_abort() {
        let rt = Runtime::with_config(RuntimeConfig::builder().idle_time_gc(true).build()).unwrap();
        let control = PanickingLoop::default();
        rt.set_event_loop_control(control.clone()).unwrap();
        for _ in 0..3 {
            for _ in 0..20_000 {
                drop(rt.global());
            }
        }
        assert!(
            control.scheduled.load(Ordering::SeqCst) > 0,
            "expected an idle GC task to be scheduled"
        );
        for task in std::mem::take(&mut *control.kept.lock().unwrap()) {
            task.run(&rt).unwrap();
        }
        assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
    }

    struct PanicsOnDrop(Arc<AtomicUsize>);

    impl EventLoopControl for PanicsOnDrop {
        fn schedule_task(&self, _task: Task) {}
    }

    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("control dropped");
        }
    }

    #[test]
    fn panic_dropping_an_event_loop_control_does_not_abort() {
        let drops = Arc::new(AtomicUsize::new(0));
        let rt = Runtime::new().unwrap();
        rt.set_event_loop_control(PanicsOnDrop(Arc::clone(&drops)))
            .unwrap();
        rt.set_event_loop_control(PanicsOnDrop(Arc::clone(&drops)))
            .unwrap();
        drop(rt);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn heap_info_still_works() {
    let rt = Runtime::new().unwrap();
    let info = rt.heap_info(false).unwrap();
    assert!(!info.is_empty());
}

// -- helper scripts under tampered globals (#44) ---------------------------------------------

/// Replaces what the constructor helper used to look up at call time. An
/// inherited `get` would also turn a plain descriptor object into an invalid
/// accessor descriptor.
const TAMPER: &str = r#"
    Object.defineProperty(Object.prototype, 'get', {
        value: function () { return 'inherited getter'; },
        configurable: true,
    });
    Object.defineProperty = function () { throw new Error('tampered defineProperty'); };
    Reflect.apply = function () { throw new Error('tampered Reflect.apply'); };
    Function.prototype.apply = function () { throw new Error('tampered apply'); };
    globalThis.TypeError = function () { throw new Error('tampered TypeError'); };
"#;

fn point(rt: &Runtime) -> Function<'_> {
    Function::from_constructor(rt, "Point", 2, |rt, this, args| {
        let this = this.duplicate()?.into_object()?;
        this.set("x", &args[0])?;
        this.set("y", &args[1])?;
        Ok(Value::undefined(rt))
    })
    .unwrap()
}

#[test]
fn from_constructor_survives_tampered_globals() {
    let rt = Runtime::new().unwrap();
    // The issue's repro: tamper before the first constructor is made.
    rt.eval(TAMPER).unwrap();

    let point = point(&rt);
    rt.global().set("Point", point).unwrap();
    assert_eq!(
        rt.eval("var p = new Point(1, 2); p.x + p.y")
            .unwrap()
            .as_number(),
        Some(3.0)
    );
    assert_eq!(rt.eval("Point.length").unwrap().as_number(), Some(2.0));
    assert_eq!(
        rt.eval("Point.name").unwrap().to_rust_string().unwrap(),
        "Point"
    );
    assert_eq!(rt.eval("p instanceof Point").unwrap().as_bool(), Some(true));
    let message = error_message(&rt, "Point(1, 2)");
    assert!(message.contains("requires 'new'"), "{message}");

    // Many constructors reuse the helper.
    for i in 0..100 {
        let c = Function::from_constructor(&rt, &format!("C{i}"), i, |rt, _this, _args| {
            Ok(Value::undefined(rt))
        })
        .unwrap();
        let len = Value::from(c)
            .into_object()
            .unwrap()
            .get("length")
            .unwrap()
            .as_number();
        assert_eq!(len, Some(f64::from(i)));
    }
}

struct Recorder(Rc<RefCell<Vec<String>>>);

impl PromiseRejectionTracker for Recorder {
    fn unhandled<'a>(&self, _rt: &'a Runtime, _id: u64, reason: &Value<'a>, _promise: &Object<'a>) {
        let message = reason
            .duplicate()
            .and_then(Value::into_object)
            .and_then(|e| e.get("message"))
            .and_then(|m| m.to_rust_string())
            .unwrap_or_default();
        self.0.borrow_mut().push(message);
    }
}

#[test]
fn promise_rejection_tracker_survives_tampered_globals() {
    let rt = Runtime::new().unwrap();
    rt.eval(
        r#"
        globalThis.__timers = [];
        globalThis.setTimeout = (f) => { __timers.push(f); return __timers.length; };
        globalThis.clearTimeout = (id) => { __timers[id - 1] = null; };
        globalThis.__fireTimers = () => { for (const f of __timers.splice(0)) if (f) f(); };
        "#,
    )
    .unwrap();
    // The helper used to look up the global `HermesInternal` at call time,
    // and options inherited from `Object.prototype` must not leak in.
    rt.eval(
        r#"
        Object.prototype.allRejections = false;
        Object.prototype.onUnhandled = () => { throw new Error('tampered'); };
        try { globalThis.HermesInternal = {}; } catch (e) {}
        "#,
    )
    .unwrap();

    let log = Rc::new(RefCell::new(Vec::new()));
    rt.set_promise_rejection_tracker(Recorder(Rc::clone(&log)))
        .unwrap();
    rt.eval("Promise.reject({ message: 'boom' })").unwrap();
    rt.drain_microtasks().unwrap();
    rt.eval("__fireTimers()").unwrap();
    assert_eq!(*log.borrow(), vec!["boom".to_string()]);
}
