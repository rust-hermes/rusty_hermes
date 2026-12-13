//! Regression tests for the defects found in the December 2026 audit. Each
//! test is named after the behavior it guarantees.
//!
//! These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use std::cell::RefCell;

use rusty_hermes::{
    ArrayBuffer, BigInt, Error, Function, HostObject, Object, PropNameId, Runtime, RuntimeConfig,
    Value, hermes_op,
};

#[hermes_op]
fn fail(_a: f64) -> rusty_hermes::Result<f64> {
    Err(Error::RuntimeError("boom".into()))
}

#[hermes_op]
fn need_num(n: f64) -> f64 {
    n
}

// -- host function errors ------------------------------------------------------

#[test]
fn op_error_is_caught_by_js_and_stops_execution() {
    let rt = Runtime::new().unwrap();
    fail::register(&rt).unwrap();
    let out = rt
        .eval(
            "var caught = 'no'; var after = 'no'; \
             try { fail(1); after = 'yes' } catch (e) { caught = e.message } \
             caught + '/' + after",
        )
        .unwrap();
    assert_eq!(out.to_rust_string().unwrap(), "boom/no");
}

#[test]
fn op_error_rejects_promises() {
    let rt = Runtime::new().unwrap();
    fail::register(&rt).unwrap();
    rt.eval("var pr = 'pending'; Promise.resolve().then(() => fail(1)).then(() => pr = 'resolved', e => pr = 'rejected:' + e.message)")
        .unwrap();
    assert!(rt.drain_microtasks().unwrap());
    assert_eq!(
        rt.eval("pr").unwrap().to_rust_string().unwrap(),
        "rejected:boom"
    );
}

#[test]
fn op_argument_type_error_is_a_type_error() {
    let rt = Runtime::new().unwrap();
    need_num::register(&rt).unwrap();
    let out = rt
        .eval("try { need_num('x') } catch (e) { e.constructor.name + ':' + e.message }")
        .unwrap();
    assert_eq!(
        out.to_rust_string().unwrap(),
        "TypeError:expected number, got string"
    );
}

#[test]
fn op_uncaught_error_carries_class_and_stack() {
    let rt = Runtime::new().unwrap();
    fail::register(&rt).unwrap();
    match rt.eval("function outer() { fail(1) } outer()").unwrap_err() {
        Error::JsException {
            message,
            name,
            stack,
        } => {
            assert_eq!(message, "boom");
            assert_eq!(name.as_deref(), Some("Error"));
            assert!(stack.unwrap().contains("outer"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

// -- stale errors ---------------------------------------------------------------

#[test]
fn instance_of_non_callable_is_an_error_and_does_not_poison() {
    let rt = Runtime::new().unwrap();
    let obj = rt.eval("({})").unwrap().into_object().unwrap();
    let not_fn = rt.eval("({})").unwrap().into_object().unwrap();
    assert!(obj.instance_of(&not_fn).is_err());
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));

    let ctor = rt.eval("Object").unwrap().into_object().unwrap();
    assert!(obj.instance_of(&ctor).unwrap());
}

#[test]
fn has_on_throwing_proxy_is_an_error_and_does_not_poison() {
    let rt = Runtime::new().unwrap();
    let proxy = rt
        .eval("new Proxy({}, { has() { throw new Error('trap') } })")
        .unwrap()
        .into_object()
        .unwrap();
    let err = proxy.has("k").unwrap_err();
    assert!(err.to_string().contains("trap"));
    assert_eq!(rt.eval("2 + 2").unwrap().as_number(), Some(4.0));
}

#[test]
fn memory_pressure_on_proxy_is_an_error_not_an_abort() {
    let rt = Runtime::new().unwrap();
    let proxy = rt.eval("new Proxy({}, {})").unwrap().into_object().unwrap();
    assert!(proxy.set_external_memory_pressure(16).is_err());
    assert_eq!(rt.eval("3").unwrap().as_number(), Some(3.0));
}

// -- null handles -----------------------------------------------------------------

#[test]
fn bigint_bad_radix_is_a_range_error() {
    let rt = Runtime::new().unwrap();
    let bi = BigInt::from_i64(&rt, 5).unwrap();
    match bi.to_js_string(1).unwrap_err() {
        Error::JsException { name, .. } => assert_eq!(name.as_deref(), Some("RangeError")),
        other => panic!("unexpected {other:?}"),
    }
    assert!(bi.to_js_string(37).is_err());
    assert_eq!(bi.to_js_string(2).unwrap().to_rust_string().unwrap(), "101");
}

#[test]
fn huge_array_is_an_error() {
    let rt = Runtime::new().unwrap();
    assert!(Array_new_huge(&rt).is_err());
    assert_eq!(rt.eval("1").unwrap().as_number(), Some(1.0));
}

#[allow(non_snake_case)]
fn Array_new_huge(rt: &Runtime) -> rusty_hermes::Result<rusty_hermes::Array<'_>> {
    rusty_hermes::Array::new(rt, usize::MAX)
}

#[test]
fn huge_array_buffer_is_an_error() {
    let rt = Runtime::new().unwrap();
    assert!(ArrayBuffer::new(&rt, usize::MAX / 2).is_err());
}

// -- guarded getters ------------------------------------------------------------------

#[test]
fn host_object_and_native_state_getters_on_plain_objects() {
    let rt = Runtime::new().unwrap();
    let obj = rt.eval("({})").unwrap().into_object().unwrap();
    assert!(obj.host_object_data().is_none());
    assert!(obj.native_state_raw().is_none());
    assert!(obj.native_state::<u32>().is_none());
    struct Nope;
    impl HostObject for Nope {
        fn get<'a>(&self, rt: &'a Runtime, _: &PropNameId<'a>) -> rusty_hermes::Result<Value<'a>> {
            Ok(Value::undefined(rt))
        }
    }
    assert!(obj.host_object::<Nope>().is_none());
}

// -- cross-runtime ----------------------------------------------------------------------

#[test]
fn values_from_another_runtime_are_rejected() {
    let a = Runtime::new().unwrap();
    let b = Runtime::new().unwrap();
    let v = b.eval("({x: 1})").unwrap();
    let err = a.global().set("v", v).unwrap_err();
    assert!(err.to_string().contains("different runtime"), "{err}");

    let f = a.eval("(x => x)").unwrap().into_function().unwrap();
    assert!(f.call(&[b.eval("1").unwrap()]).is_err());
    assert!(
        !a.eval("({})")
            .unwrap()
            .strict_equals(&b.eval("({})").unwrap())
    );
    assert!(!Value::from_number(&a, 1.0).strict_equals(&Value::from_number(&b, 1.0)));
    assert!(!Value::undefined(&a).strict_equals(&Value::undefined(&b)));
}

// -- errors carry the thrown value ----------------------------------------------------

#[test]
fn thrown_value_is_retrievable() {
    let rt = Runtime::new().unwrap();
    let err = rt.eval("throw {code: 42}").unwrap_err();
    assert!(matches!(err, Error::JsException { ref name, .. } if name.is_none()));
    let thrown = rt.take_last_exception().unwrap().into_object().unwrap();
    assert_eq!(thrown.get("code").unwrap().as_number(), Some(42.0));
    assert!(rt.take_last_exception().is_none());

    let err = rt.eval("throw 42").unwrap_err();
    assert!(matches!(err, Error::JsException { ref message, .. } if message == "42"));
    assert_eq!(rt.last_exception().unwrap().as_number(), Some(42.0));
    // `last_exception` leaves the value in place.
    assert_eq!(rt.take_last_exception().unwrap().as_number(), Some(42.0));
}

#[test]
fn custom_error_subclass_keeps_its_name() {
    let rt = Runtime::new().unwrap();
    let err = rt
        .eval("class MyErr extends Error { constructor() { super('m'); this.name = 'MyErr' } }; throw new MyErr()")
        .unwrap_err();
    match err {
        Error::JsException { message, name, .. } => {
            assert_eq!(message, "m");
            assert_eq!(name.as_deref(), Some("MyErr"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(err_display(&rt), "JavaScript exception: MyErr: m");
}

fn err_display(rt: &Runtime) -> String {
    rt.eval("class MyErr extends Error { constructor() { super('m'); this.name = 'MyErr' } }; throw new MyErr()")
        .unwrap_err()
        .to_string()
}

// -- closures -----------------------------------------------------------------------------

#[test]
fn closures_capture_state_and_throw_errors() {
    let rt = Runtime::new().unwrap();
    let log = std::rc::Rc::new(RefCell::new(Vec::new()));
    let log2 = log.clone();
    let f = Function::from_closure(&rt, "push", 1, move |rt, _this, args| {
        let s = args
            .first()
            .map(|v| v.to_rust_string())
            .transpose()?
            .unwrap_or_default();
        if s.is_empty() {
            return Err(Error::js_named("TypeError", "empty"));
        }
        log2.borrow_mut().push(s);
        Ok(Value::from_number(rt, log2.borrow().len() as f64))
    })
    .unwrap();
    rt.global().set("push", f).unwrap();
    assert_eq!(
        rt.eval("push('a'); push('b')").unwrap().as_number(),
        Some(2.0)
    );
    assert_eq!(*log.borrow(), vec!["a".to_string(), "b".to_string()]);
    let caught = rt
        .eval("try { push('') } catch (e) { e instanceof TypeError }")
        .unwrap();
    assert_eq!(caught.as_bool(), Some(true));
}

#[test]
fn closure_receives_this() {
    let rt = Runtime::new().unwrap();
    let f = Function::from_closure(&rt, "whoami", 0, |_rt, this, _args| {
        this.duplicate()?.into_object()?.get("id")
    })
    .unwrap();
    rt.global().set("whoami", f).unwrap();
    assert_eq!(
        rt.eval("({id: 7, whoami}).whoami()").unwrap().as_number(),
        Some(7.0)
    );
}

// Without unwinding (wasm targets) a panic aborts the process instead.
#[cfg(panic = "unwind")]
#[test]
fn closure_panic_becomes_js_error() {
    let rt = Runtime::new().unwrap();
    let f =
        Function::from_closure(&rt, "p", 0, |_rt, _this, _args| panic!("closure panic")).unwrap();
    rt.global().set("p", f).unwrap();
    let msg = rt
        .eval("try { p() } catch (e) { e.message }")
        .unwrap()
        .to_rust_string()
        .unwrap();
    assert!(msg.contains("closure panic"), "{msg}");
}

#[test]
fn closure_is_dropped_with_the_function() {
    let rt = Runtime::new().unwrap();
    let dropped = std::rc::Rc::new(std::cell::Cell::new(false));
    struct Flag(std::rc::Rc<std::cell::Cell<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let flag = Flag(dropped.clone());
    let f = Function::from_closure(&rt, "f", 0, move |rt, _, _| {
        let _ = &flag;
        Ok(Value::undefined(rt))
    })
    .unwrap();
    drop(f);
    // Finalizers run during collection, which Hades may complete on a
    // background thread; allow a few cycles.
    for _ in 0..20 {
        rt.collect_garbage("test").unwrap();
        if dropped.get() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(dropped.get());
}

// -- host objects ---------------------------------------------------------------------------

struct Counter {
    hits: RefCell<u32>,
}

impl HostObject for Counter {
    fn get<'a>(&self, rt: &'a Runtime, name: &PropNameId<'a>) -> rusty_hermes::Result<Value<'a>> {
        *self.hits.borrow_mut() += 1;
        match name.to_rust_string()?.as_str() {
            "hits" => Ok(Value::from_number(rt, *self.hits.borrow() as f64)),
            "fail" => Err(Error::js_named("RangeError", "no such property")),
            _ => Ok(Value::undefined(rt)),
        }
    }

    fn set<'a>(
        &self,
        _rt: &'a Runtime,
        name: &PropNameId<'a>,
        value: &Value<'a>,
    ) -> rusty_hermes::Result<()> {
        if name.to_rust_string()? == "hits" {
            *self.hits.borrow_mut() = value.as_number().unwrap_or(0.0) as u32;
            Ok(())
        } else {
            Err(Error::js("read-only"))
        }
    }

    fn property_names<'a>(&self, rt: &'a Runtime) -> rusty_hermes::Result<Vec<PropNameId<'a>>> {
        Ok(vec![PropNameId::from_utf8(rt, "hits")?])
    }
}

#[test]
fn host_object_trait_round_trips() {
    let rt = Runtime::new().unwrap();
    let obj = Object::from_host_object(
        &rt,
        Counter {
            hits: RefCell::new(0),
        },
    )
    .unwrap();
    assert!(obj.is_host_object());
    assert!(obj.host_object::<Counter>().is_some());
    rt.global().set("c", &obj).unwrap();

    assert_eq!(rt.eval("c.hits").unwrap().as_number(), Some(1.0));
    assert_eq!(
        rt.eval("c.hits = 10; c.hits").unwrap().as_number(),
        Some(11.0)
    );
    assert_eq!(
        rt.eval("Object.keys(c).join()")
            .unwrap()
            .to_rust_string()
            .unwrap(),
        "hits"
    );
    let caught = rt
        .eval("try { c.fail } catch (e) { e instanceof RangeError }")
        .unwrap();
    assert_eq!(caught.as_bool(), Some(true));
    let caught = rt
        .eval("try { c.other = 1; 'no' } catch (e) { e.message }")
        .unwrap();
    assert_eq!(caught.to_rust_string().unwrap(), "read-only");
    // get: c.hits, c.hits (after set), c.fail => 3 reads on top of the set to 10.
    assert_eq!(*obj.host_object::<Counter>().unwrap().hits.borrow(), 12);
}

// -- primitives know their runtime ---------------------------------------------------------

#[test]
fn primitives_can_be_stringified_and_compared() {
    let rt = Runtime::new().unwrap();
    use rusty_hermes::IntoJs;
    let v = 5.0f64.into_js(&rt).unwrap();
    assert_eq!(v.to_rust_string().unwrap(), "5");
    assert!(v.strict_equals(&Value::from_number(&rt, 5.0)));
    // Primitives have an id too (the engine's singleton id); it must not crash.
    let _ = Value::undefined(&rt).unique_id();
}

// -- misc ----------------------------------------------------------------------------------------

#[cfg(not(target_family = "wasm"))]
#[test]
fn interrupt_handle_stops_a_running_script_from_another_thread() {
    let rt = Runtime::new().unwrap();
    let handle = rt.interrupt_handle();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(handle.trigger_timeout());
    });
    let err = rt.eval("while (true) {}").unwrap_err();
    assert!(err.to_string().contains("timed out"), "{err}");
    t.join().unwrap();
    assert_eq!(rt.eval("1").unwrap().as_number(), Some(1.0));
}

#[test]
fn interrupt_handle_after_runtime_drop_is_a_noop() {
    let handle = {
        let rt = Runtime::new().unwrap();
        rt.interrupt_handle()
    };
    assert!(!handle.trigger_timeout());
}

#[test]
fn config_defaults_come_from_the_engine() {
    let rt = Runtime::with_config(RuntimeConfig::default()).unwrap();
    assert_eq!(
        rt.eval("typeof Proxy").unwrap().to_rust_string().unwrap(),
        "function"
    );
    assert_eq!(rt.eval("eval('2')").unwrap().as_number(), Some(2.0));
}

#[test]
fn set_accepts_borrowed_values() {
    let rt = Runtime::new().unwrap();
    let v = rt.eval("({a: 1})").unwrap();
    rt.global().set("x", &v).unwrap();
    rt.global().set("y", &v).unwrap();
    assert_eq!(rt.eval("x === y && x.a").unwrap().as_number(), Some(1.0));
    // v is still usable.
    assert!(v.is_object());
}
