// These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{
    Array, ArrayBuffer, BigInt, Function, JsString, Object, PropNameId, Runtime, RuntimeConfig,
    Value, WeakObject, hermes_op,
};

#[test]
fn eval_number() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("1 + 2").unwrap();
    assert_eq!(val.as_number(), Some(3.0));
}

#[test]
fn eval_string() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("'hello' + ' ' + 'world'").unwrap();
    let js_str: JsString = val.into_string().unwrap();
    assert_eq!(js_str.to_rust_string().unwrap(), "hello world");
}

#[test]
fn eval_boolean() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("true").unwrap();
    assert_eq!(val.as_bool(), Some(true));

    let val2 = rt.eval("1 > 2").unwrap();
    assert_eq!(val2.as_bool(), Some(false));
}

#[test]
fn eval_undefined_null() {
    let rt = Runtime::new().unwrap();
    let u = rt.eval("undefined").unwrap();
    assert!(u.is_undefined());

    let n = rt.eval("null").unwrap();
    assert!(n.is_null());
}

#[test]
fn eval_bytes_accepts_source() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval_bytes(b"6 * 7", "bytes.js").unwrap();
    assert_eq!(val.as_number(), Some(42.0));
}

#[test]
fn global_property() {
    let rt = Runtime::new().unwrap();
    let global = rt.global();

    // Set a number directly; anything IntoJs works.
    global.set("x", 42.0).unwrap();
    let val = rt.eval("x").unwrap();
    assert_eq!(val.as_number(), Some(42.0));

    // Set a string
    let js_str = JsString::new(&rt, "hello from rust").unwrap();
    global.set("greeting", js_str).unwrap();
    let val2 = rt.eval("greeting").unwrap();
    let s: JsString = val2.into_string().unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "hello from rust");

    // &str and bool too
    global.set("label", "plain").unwrap();
    global.set("flag", true).unwrap();
    let ok = rt.eval("label === 'plain' && flag === true").unwrap();
    assert_eq!(ok.as_bool(), Some(true));
}

#[test]
fn object_get_set() {
    let rt = Runtime::new().unwrap();
    let obj: Object = rt
        .eval("({a: 1, b: 'two'})")
        .unwrap()
        .into_object()
        .unwrap();

    let a = obj.get("a").unwrap();
    assert_eq!(a.as_number(), Some(1.0));

    let b = obj.get("b").unwrap();
    let b_str: JsString = b.into_string().unwrap();
    assert_eq!(b_str.to_rust_string().unwrap(), "two");

    assert!(obj.has("a").unwrap());
    assert!(!obj.has("nonexistent").unwrap());
}

#[test]
fn object_property_names() {
    let rt = Runtime::new().unwrap();
    let obj: Object = rt
        .eval("({x: 1, y: 2, z: 3})")
        .unwrap()
        .into_object()
        .unwrap();
    let names = obj.property_names().unwrap();
    assert_eq!(names.len().unwrap(), 3);
}

#[test]
fn array_ops() {
    let rt = Runtime::new().unwrap();
    let arr: Array = rt.eval("[10, 20, 30]").unwrap().into_array().unwrap();

    assert_eq!(arr.len().unwrap(), 3);
    assert!(!arr.is_empty().unwrap());

    assert_eq!(arr.get(0).unwrap().as_number(), Some(10.0));
    assert_eq!(arr.get(1).unwrap().as_number(), Some(20.0));
    assert_eq!(arr.get(2).unwrap().as_number(), Some(30.0));

    // Set a value
    arr.set(1, 99.0).unwrap();
    let check = rt.eval("[10, 20, 30]").unwrap().into_array().unwrap();
    // Original array was mutated
    assert_eq!(arr.get(1).unwrap().as_number(), Some(99.0));
    // New array is independent
    assert_eq!(check.get(1).unwrap().as_number(), Some(20.0));

    let all: Vec<f64> = arr
        .to_vec()
        .unwrap()
        .iter()
        .map(|v| v.as_number().unwrap())
        .collect();
    assert_eq!(all, vec![10.0, 99.0, 30.0]);
}

#[test]
fn create_array() {
    let rt = Runtime::new().unwrap();
    let arr = Array::new(&rt, 3).unwrap();
    assert_eq!(arr.len().unwrap(), 3);
    arr.set(0, 1.0).unwrap();
    arr.set(1, 2.0).unwrap();
    arr.set(2, 3.0).unwrap();

    // Put it on global and read back
    let global = rt.global();
    global.set("myArr", arr).unwrap();
    let sum = rt.eval("myArr[0] + myArr[1] + myArr[2]").unwrap();
    assert_eq!(sum.as_number(), Some(6.0));
}

#[hermes_op]
fn host_add(a: f64, b: f64) -> f64 {
    a + b
}

#[test]
fn host_function_add() {
    let rt = Runtime::new().unwrap();
    host_add::register(&rt).unwrap();
    let result = rt.eval("host_add(10, 20)").unwrap();
    assert_eq!(result.as_number(), Some(30.0));
}

#[hermes_op(name = "greet")]
fn host_greet(name: String) -> String {
    format!("Hello, {name}!")
}

#[test]
fn host_function_string() {
    let rt = Runtime::new().unwrap();
    host_greet::register(&rt).unwrap();
    let result = rt.eval("greet('Rust')").unwrap();
    let s: JsString = result.into_string().unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "Hello, Rust!");
}

#[hermes_op(name = "getFortyTwo")]
fn get_forty_two() -> f64 {
    42.0
}

#[test]
fn host_function_no_args() {
    let rt = Runtime::new().unwrap();
    get_forty_two::register(&rt).unwrap();
    let result = rt.eval("getFortyTwo()").unwrap();
    assert_eq!(result.as_number(), Some(42.0));
}

#[hermes_op]
fn sum3(a: f64, b: f64, c: f64) -> f64 {
    a + b + c
}

#[test]
fn host_function_three_args() {
    let rt = Runtime::new().unwrap();
    sum3::register(&rt).unwrap();
    let result = rt.eval("sum3(1, 2, 3)").unwrap();
    assert_eq!(result.as_number(), Some(6.0));
}

#[test]
fn function_call() {
    let rt = Runtime::new().unwrap();
    let func: Function = rt
        .eval("(function(x) { return x * 2; })")
        .unwrap()
        .into_function()
        .unwrap();

    let result = func.call(&[Value::from_number(&rt, 21.0)]).unwrap();
    assert_eq!(result.as_number(), Some(42.0));
}

#[test]
fn eval_error() {
    let rt = Runtime::new().unwrap();
    let result = rt.eval("throw new Error('oops')");
    assert!(result.is_err());
    let err = result.unwrap_err();
    match err {
        rusty_hermes::Error::JsException {
            message,
            name,
            stack,
        } => {
            assert_eq!(message, "oops");
            assert_eq!(name.as_deref(), Some("Error"));
            assert!(stack.is_some());
        }
        other => panic!("expected JsException, got: {other:?}"),
    }
}

#[test]
fn eval_syntax_error() {
    let rt = Runtime::new().unwrap();
    let result = rt.eval("function(");
    assert!(result.is_err());
}

#[test]
fn type_error_conversion() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("42").unwrap();
    let err = val.into_string().unwrap_err();
    match err {
        rusty_hermes::Error::TypeError { expected, got } => {
            assert_eq!(expected, "string");
            assert_eq!(got, "number");
        }
        other => panic!("expected TypeError, got: {other:?}"),
    }
}

#[test]
fn value_kind() {
    let rt = Runtime::new().unwrap();

    assert_eq!(
        rt.eval("undefined").unwrap().kind(),
        rusty_hermes::ValueKind::Undefined
    );
    assert_eq!(
        rt.eval("null").unwrap().kind(),
        rusty_hermes::ValueKind::Null
    );
    assert_eq!(
        rt.eval("true").unwrap().kind(),
        rusty_hermes::ValueKind::Boolean
    );
    assert_eq!(
        rt.eval("42").unwrap().kind(),
        rusty_hermes::ValueKind::Number
    );
    assert_eq!(
        rt.eval("'hi'").unwrap().kind(),
        rusty_hermes::ValueKind::String
    );
    assert_eq!(
        rt.eval("({})").unwrap().kind(),
        rusty_hermes::ValueKind::Object
    );
}

#[test]
fn value_constructors() {
    let rt = Runtime::new().unwrap();
    let u = Value::undefined(&rt);
    assert!(u.is_undefined());

    let n = Value::null(&rt);
    assert!(n.is_null());

    let b = Value::from_bool(&rt, true);
    assert_eq!(b.as_bool(), Some(true));

    let num = Value::from_number(&rt, 3.125);
    assert_eq!(num.as_number(), Some(3.125));
    assert!(std::ptr::eq(num.runtime(), &rt));
}

#[test]
fn object_is_checks() {
    let rt = Runtime::new().unwrap();
    let arr_obj: Object = rt.eval("[1,2,3]").unwrap().into_object().unwrap();
    assert!(arr_obj.is_array());
    assert!(!arr_obj.is_function());

    let func_obj: Object = rt.eval("(function(){})").unwrap().into_object().unwrap();
    assert!(func_obj.is_function());
    assert!(!func_obj.is_array());
}

#[test]
fn js_string_operations() {
    let rt = Runtime::new().unwrap();
    let s1 = JsString::new(&rt, "hello").unwrap();
    let s2 = JsString::new(&rt, "hello").unwrap();
    let s3 = JsString::new(&rt, "world").unwrap();

    assert!(s1.strict_equals(&s2));
    assert!(!s1.strict_equals(&s3));
    assert_eq!(s1.to_rust_string().unwrap(), "hello");
    assert!(s1.duplicate().unwrap().strict_equals(&s1));
}

#[test]
fn runtime_with_config_default() {
    let config = RuntimeConfig::builder().build();
    let rt = Runtime::with_config(config).unwrap();
    let val = rt.eval("1 + 2").unwrap();
    assert_eq!(val.as_number(), Some(3.0));

    let rt = Runtime::with_config(RuntimeConfig::default()).unwrap();
    assert_eq!(rt.eval("2 + 2").unwrap().as_number(), Some(4.0));
}

#[test]
fn runtime_with_config_no_eval() {
    let config = RuntimeConfig::builder().enable_eval(false).build();
    let rt = Runtime::with_config(config).unwrap();
    // Direct eval should still work (it's top-level evaluation, not JS eval())
    let val = rt.eval("1 + 2").unwrap();
    assert_eq!(val.as_number(), Some(3.0));
    // But eval() inside JS should fail
    let result = rt.eval("eval('1 + 2')");
    assert!(result.is_err());
}

#[test]
fn runtime_with_config_no_intl() {
    let config = RuntimeConfig::builder().intl(false).build();
    let rt = Runtime::with_config(config).unwrap();
    let val = rt.eval("1 + 2").unwrap();
    assert_eq!(val.as_number(), Some(3.0));
}

#[test]
fn runtime_with_gc_config() {
    let config = RuntimeConfig::builder()
        .init_heap_size(4 << 20)
        .max_heap_size(256 << 20)
        .gc_name("test-gc")
        .record_gc_stats(true)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    assert_eq!(rt.eval("1 + 2").unwrap().as_number(), Some(3.0));
}

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

#[test]
fn value_to_js_string() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("42").unwrap();
    let s = val.to_js_string().unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "42");

    let val2 = rt.eval("true").unwrap();
    assert_eq!(val2.to_rust_string().unwrap(), "true");

    // Primitives built in Rust know their runtime too.
    assert_eq!(
        Value::from_number(&rt, 1.5).to_rust_string().unwrap(),
        "1.5"
    );
}

#[test]
fn value_duplicate() {
    let rt = Runtime::new().unwrap();
    // Primitive
    let v1 = rt.eval("42").unwrap();
    let v2 = v1.duplicate().unwrap();
    assert_eq!(v2.as_number(), Some(42.0));

    // String (pointer type)
    let s1 = rt.eval("'hello'").unwrap();
    let s2 = s1.duplicate().unwrap();
    assert!(s1.strict_equals(&s2));
}

#[test]
fn value_strict_equals_primitives() {
    let rt = Runtime::new().unwrap();
    assert!(Value::from_number(&rt, 1.0).strict_equals(&Value::from_number(&rt, 1.0)));
    assert!(!Value::from_number(&rt, 1.0).strict_equals(&Value::from_number(&rt, 2.0)));
    assert!(!Value::from_number(&rt, f64::NAN).strict_equals(&Value::from_number(&rt, f64::NAN)));
    assert!(Value::null(&rt).strict_equals(&Value::null(&rt)));
    assert!(!Value::null(&rt).strict_equals(&Value::undefined(&rt)));
    assert!(!Value::from_bool(&rt, true).strict_equals(&Value::from_number(&rt, 1.0)));
}

#[test]
fn value_from_js_clone_pointer() {
    use rusty_hermes::FromJs;
    let rt = Runtime::new().unwrap();
    let s = rt.eval("'hello'").unwrap();
    let cloned = Value::from_js(&rt, &s).unwrap();
    assert!(s.strict_equals(&cloned));
}

#[test]
fn bigint_operations() {
    let rt = Runtime::new().unwrap();
    let bi = BigInt::from_i64(&rt, -42).unwrap();
    assert!(bi.is_i64());
    assert_eq!(bi.truncate_to_i64(), -42);

    let s = bi.to_js_string(10).unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "-42");

    let bi2 = BigInt::from_u64(&rt, 100).unwrap();
    assert!(bi2.is_u64());
    assert_eq!(bi2.truncate_to_u64(), 100);

    let s2 = bi2.to_js_string(16).unwrap();
    assert_eq!(s2.to_rust_string().unwrap(), "64");
}

#[test]
fn bigint_strict_equals() {
    let rt = Runtime::new().unwrap();
    let a = BigInt::from_i64(&rt, 42).unwrap();
    let b = BigInt::from_i64(&rt, 42).unwrap();
    let c = BigInt::from_i64(&rt, 99).unwrap();
    assert!(a.strict_equals(&b));
    assert!(!a.strict_equals(&c));
    assert!(a.duplicate().unwrap().strict_equals(&a));
}

#[test]
fn function_call_with_this() {
    let rt = Runtime::new().unwrap();
    rt.eval("var obj = { x: 10 }").unwrap();
    let func: Function = rt
        .eval("(function() { return this.x; })")
        .unwrap()
        .into_function()
        .unwrap();
    let obj = rt.eval("obj").unwrap();
    let result = func.call_with_this(&obj, &[]).unwrap();
    assert_eq!(result.as_number(), Some(10.0));
}

#[test]
fn object_external_memory_pressure() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    obj.set_external_memory_pressure(1024).unwrap();
}

#[test]
fn object_native_state_typed() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();

    assert!(!obj.has_native_state());
    assert!(obj.native_state::<u64>().is_none());

    obj.set_native_state(42u64).unwrap();
    assert!(obj.has_native_state());
    assert_eq!(*obj.native_state::<u64>().unwrap(), 42);
    // Wrong type → None, not a crash.
    assert!(obj.native_state::<String>().is_none());

    // Replacing drops the old value.
    let dropped = std::rc::Rc::new(std::cell::Cell::new(false));
    struct Flag(std::rc::Rc<std::cell::Cell<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    obj.set_native_state(Flag(dropped.clone())).unwrap();
    assert!(!dropped.get());
    obj.set_native_state(1u8).unwrap();
    // The old state is a GC-managed cell. Hades may finalize it on a
    // background thread, so allow a few collections.
    for _ in 0..20 {
        rt.collect_garbage("test").unwrap();
        if dropped.get() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(dropped.get());
    assert_eq!(*obj.native_state::<u8>().unwrap(), 1);
}

#[test]
fn object_native_state_raw() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();

    unsafe extern "C" fn free_u64(data: *mut std::ffi::c_void) {
        drop(unsafe { Box::from_raw(data as *mut u64) });
    }

    let data = Box::into_raw(Box::new(42u64)) as *mut std::ffi::c_void;
    unsafe { obj.set_native_state_raw(data, free_u64).unwrap() };

    assert!(obj.has_native_state());
    let ptr = obj.native_state_raw().unwrap();
    assert_eq!(unsafe { *(ptr.as_ptr() as *const u64) }, 42);
    // Raw state is never misread as typed state.
    assert!(obj.native_state::<u64>().is_none());
}

#[test]
fn object_is_host_object() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    assert!(!obj.is_host_object());
    assert!(obj.host_object_data().is_none());
}

#[test]
fn propnameid_from_utf8() {
    let rt = Runtime::new().unwrap();
    let name = PropNameId::from_utf8(&rt, "hello").unwrap();
    assert_eq!(name.to_rust_string().unwrap(), "hello");
}

#[test]
fn propnameid_equals() {
    let rt = Runtime::new().unwrap();
    let a = PropNameId::from_utf8(&rt, "foo").unwrap();
    let b = PropNameId::from_utf8(&rt, "foo").unwrap();
    let c = PropNameId::from_utf8(&rt, "bar").unwrap();
    assert!(a.equals(&b));
    assert!(!a.equals(&c));
}

#[test]
fn propnameid_from_string() {
    let rt = Runtime::new().unwrap();
    let s = JsString::new(&rt, "test").unwrap();
    let name = PropNameId::from_string(&rt, &s).unwrap();
    assert_eq!(name.to_rust_string().unwrap(), "test");
}

#[test]
fn propnameid_from_ascii_rejects_non_ascii() {
    let rt = Runtime::new().unwrap();
    assert!(PropNameId::from_ascii(&rt, "héllo").is_err());
    assert_eq!(
        PropNameId::from_ascii(&rt, "hello")
            .unwrap()
            .to_rust_string()
            .unwrap(),
        "hello"
    );
}

#[test]
fn array_buffer_create() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 16).unwrap();
    assert_eq!(buf.size(), 16);

    buf.write(0, &[0xAA, 0xBB]).unwrap();
    let mut first = [0u8; 2];
    buf.read(0, &mut first).unwrap();
    assert_eq!(first, [0xAA, 0xBB]);
    assert!(buf.read(15, &mut first).is_err());
    assert_eq!(&buf.to_vec()[..2], &[0xAA, 0xBB]);

    // Out-of-range writes are errors, not memory corruption.
    assert!(buf.write(15, &[1, 2]).is_err());
}

#[test]
fn array_buffer_from_js() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("new ArrayBuffer(8)").unwrap();
    assert!(val.is_object());
    let buf: ArrayBuffer = val.into_array_buffer().unwrap();
    assert_eq!(buf.size(), 8);
}

#[test]
fn array_buffer_into_value() {
    let rt = Runtime::new().unwrap();
    let buf = ArrayBuffer::new(&rt, 4).unwrap();
    let val: Value = buf.into();
    assert!(val.is_object());
}

#[test]
fn weak_object_lock() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    let weak = WeakObject::new(&rt, &obj).unwrap();
    // Object is still alive, so lock should succeed
    let locked = weak.lock().unwrap();
    assert!(locked.is_some());
    assert!(locked.unwrap().is_object());
}

#[test]
fn prepared_javascript() {
    let rt = Runtime::new().unwrap();
    let prepared = rt.prepare_javascript("1 + 2", "test.js").unwrap();
    let result = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(result.as_number(), Some(3.0));

    // Evaluate again (reuse)
    let result2 = rt.evaluate_prepared_javascript(&prepared).unwrap();
    assert_eq!(result2.as_number(), Some(3.0));
}

#[test]
fn create_value_from_json() {
    let rt = Runtime::new().unwrap();
    let val = rt
        .create_value_from_json(r#"{"a": 1, "b": "two"}"#)
        .unwrap();
    let obj = val.into_object().unwrap();
    assert_eq!(obj.get("a").unwrap().as_number(), Some(1.0));
    let b = obj.get("b").unwrap().into_string().unwrap();
    assert_eq!(b.to_rust_string().unwrap(), "two");
}

#[test]
fn runtime_description() {
    let rt = Runtime::new().unwrap();
    let desc = rt.description();
    assert!(!desc.is_empty());
}

#[test]
fn runtime_is_inspectable() {
    let rt = Runtime::new().unwrap();
    // Just verify it doesn't crash; result depends on build config
    let _ = rt.is_inspectable();
}

#[test]
fn bytecode_version() {
    let version = Runtime::bytecode_version();
    assert!(version > 0);
}

#[test]
fn bytecode_checks() {
    // Random bytes are not valid bytecode
    let data = b"not bytecode";
    assert!(!Runtime::is_hermes_bytecode(data));
    assert!(!Runtime::bytecode_sanity_check(data));
}

#[test]
fn watch_time_limit() {
    let rt = Runtime::new().unwrap();
    rt.watch_time_limit(5000);
    let val = rt.eval("1 + 1").unwrap();
    assert_eq!(val.as_number(), Some(2.0));
    rt.unwatch_time_limit();
}

#[test]
fn watch_time_limit_stops_infinite_loop() {
    let rt = Runtime::new().unwrap();
    rt.watch_time_limit(200);
    let err = rt.eval("while (true) {}").unwrap_err();
    assert!(
        err.to_string().contains("timed out"),
        "unexpected error: {err}"
    );
    rt.unwatch_time_limit();
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}

#[test]
fn drain_microtasks() {
    let rt = Runtime::new().unwrap();
    let drained = rt.drain_microtasks().unwrap();
    assert!(drained); // nothing to drain
}

#[test]
fn object_get_set_with_propname() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    let key = PropNameId::from_utf8(&rt, "myProp").unwrap();

    obj.set(&key, 99.0).unwrap();
    assert!(obj.has(&key).unwrap());

    let val = obj.get(&key).unwrap();
    assert_eq!(val.as_number(), Some(99.0));
}

#[test]
fn js_string_from_ascii() {
    let rt = Runtime::new().unwrap();
    let s = JsString::from_ascii(&rt, "hello ascii").unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "hello ascii");
    assert!(JsString::from_ascii(&rt, "héllo").is_err());
}

#[test]
fn host_object_create_raw() {
    unsafe extern "C" fn get_cb(
        _rt: *mut libhermes_sys::HermesRt,
        _name: *const std::ffi::c_void,
        _user_data: *mut std::ffi::c_void,
    ) -> libhermes_sys::HermesValue {
        libhermes_sys::HermesValue {
            kind: libhermes_sys::HermesValueKind_Number,
            data: libhermes_sys::HermesValueData { number: 42.0 },
        }
    }

    let rt = Runtime::new().unwrap();
    let host_obj = unsafe {
        Object::create_host_object(&rt, get_cb, None, None, std::ptr::null_mut(), None).unwrap()
    };

    assert!(host_obj.is_host_object());

    // Getting any property should return 42
    let val = host_obj.get("anything").unwrap();
    assert_eq!(val.as_number(), Some(42.0));

    // The JSI default `set` throws a TypeError, which surfaces as an error.
    assert!(host_obj.set("x", 1.0).is_err());
    // And no enumerable names by default.
    assert_eq!(host_obj.property_names().unwrap().len().unwrap(), 0);
}

// =============================================================================
// Properties
// =============================================================================

#[test]
fn delete_property() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    obj.set("foo", 1.0).unwrap();
    assert!(obj.has("foo").unwrap());
    obj.delete("foo").unwrap();
    assert!(!obj.has("foo").unwrap());
}

#[test]
fn delete_property_with_propname() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    let key = PropNameId::from_utf8(&rt, "bar").unwrap();
    obj.set("bar", 2.0).unwrap();
    assert!(obj.has("bar").unwrap());
    obj.delete(&key).unwrap();
    assert!(!obj.has("bar").unwrap());
}

#[test]
fn delete_property_with_value() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    obj.set("baz", 3.0).unwrap();
    let key = Value::from(JsString::new(&rt, "baz").unwrap());
    obj.delete(&key).unwrap();
    assert!(!obj.has("baz").unwrap());
}

#[test]
fn computed_property_access() {
    let rt = Runtime::new().unwrap();
    // Use an array to test numeric index access via Value key
    let val = rt.eval("[10, 20, 30]").unwrap();
    let obj: Object = val.into_object().unwrap();

    let key = Value::from_number(&rt, 1.0);
    let elem = obj.get(&key).unwrap();
    assert_eq!(elem.as_number(), Some(20.0));

    assert!(obj.has(&key).unwrap());

    obj.set(&key, 99.0).unwrap();
    let updated = obj.get(&key).unwrap();
    assert_eq!(updated.as_number(), Some(99.0));
}

#[test]
fn property_keys_of_every_kind() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    // UTF-8 text, borrowed and owned.
    obj.set("a", 1).unwrap();
    let owned = String::from("b");
    obj.set(&owned, 2).unwrap();
    obj.set(owned.clone(), 3).unwrap();
    assert_eq!(obj.get("b").unwrap().as_number(), Some(3.0));
    // A JS string handle.
    let js = JsString::new(&rt, "a").unwrap();
    assert_eq!(obj.get(&js).unwrap().as_number(), Some(1.0));
    // An index, which names the same property as its string form.
    obj.set(7u32, "seven").unwrap();
    assert!(obj.has("7").unwrap());
    obj.set(0, "zero").unwrap();
    assert_eq!(obj.get("0").unwrap().to_rust_string().unwrap(), "zero");
    // A symbol, by reference and through a Value.
    let sym = rt.eval("Symbol('s')").unwrap().into_symbol().unwrap();
    obj.set(&sym, 4).unwrap();
    assert!(!obj.has("s").unwrap());
    let sym_value: Value = sym.duplicate().unwrap().into();
    assert_eq!(obj.get(&sym_value).unwrap().as_number(), Some(4.0));
    obj.delete(sym).unwrap();
    assert!(!obj.has(&sym_value).unwrap());
    // The keys reach JavaScript as ordinary properties.
    rt.global().set("o", &obj).unwrap();
    assert_eq!(
        rt.eval("Object.keys(o).join()")
            .unwrap()
            .to_rust_string()
            .unwrap(),
        "0,7,a,b"
    );
}

#[test]
fn property_keys_from_another_runtime_are_rejected() {
    let rt = Runtime::new().unwrap();
    let other = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    let name = PropNameId::from_utf8(&other, "x").unwrap();
    let js = JsString::new(&other, "x").unwrap();
    let value = Value::from_number(&other, 1.0);
    let sym = other.eval("Symbol()").unwrap().into_symbol().unwrap();
    assert_eq!(
        obj.get(&name).unwrap_err(),
        rusty_hermes::Error::WrongRuntime
    );
    assert_eq!(
        obj.set(&js, 1).unwrap_err(),
        rusty_hermes::Error::WrongRuntime
    );
    assert_eq!(
        obj.has(&value).unwrap_err(),
        rusty_hermes::Error::WrongRuntime
    );
    assert_eq!(
        obj.delete(&sym).unwrap_err(),
        rusty_hermes::Error::WrongRuntime
    );
    assert_eq!(
        rusty_hermes::Error::WrongRuntime.to_string(),
        "runtime error: value belongs to a different runtime"
    );
}

#[test]
fn every_handle_type_has_strict_equals_unique_id_and_debug() {
    let rt = Runtime::new().unwrap();
    let arr = Array::new(&rt, 2).unwrap();
    let same = arr.duplicate().unwrap();
    let other = Array::new(&rt, 2).unwrap();
    assert!(arr.strict_equals(&same));
    assert!(!arr.strict_equals(&other));
    assert_eq!(arr.unique_id(), same.unique_id());
    assert_eq!(format!("{arr:?}"), "Array(len=2)");

    let f = rt
        .eval("(function f() {})")
        .unwrap()
        .into_function()
        .unwrap();
    assert!(f.strict_equals(&f.duplicate().unwrap()));
    assert_ne!(f.unique_id(), 0);
    assert!(format!("{f:?}").starts_with("Function("));

    let buf = ArrayBuffer::new(&rt, 3).unwrap();
    assert!(buf.strict_equals(&buf.duplicate().unwrap()));
    assert_eq!(format!("{buf:?}"), "ArrayBuffer(size=3)");

    let s = JsString::new(&rt, "hi").unwrap();
    assert_eq!(format!("{s:?}"), "JsString(\"hi\")");

    // Handles from different runtimes are never equal.
    let rt2 = Runtime::new().unwrap();
    let a = Object::new(&rt).unwrap();
    let b = Object::new(&rt2).unwrap();
    assert!(!a.strict_equals(&b));
}

#[test]
fn prototype_operations() {
    let rt = Runtime::new().unwrap();
    let proto = Object::new(&rt).unwrap();
    proto.set("inherited", 42.0).unwrap();

    let proto_val: Value = proto.into();
    let child = Object::create_with_prototype(&rt, &proto_val).unwrap();

    // Child should see inherited property
    let val = child.get("inherited").unwrap();
    assert_eq!(val.as_number(), Some(42.0));

    // Get prototype and check it's an object
    let retrieved_proto = child.get_prototype().unwrap();
    assert!(retrieved_proto.is_object());
}

#[test]
fn set_prototype() {
    let rt = Runtime::new().unwrap();
    let obj = Object::new(&rt).unwrap();
    let new_proto = Object::new(&rt).unwrap();
    new_proto.set("x", 7.0).unwrap();

    let proto_val: Value = new_proto.into();
    obj.set_prototype(&proto_val).unwrap();

    let val = obj.get("x").unwrap();
    assert_eq!(val.as_number(), Some(7.0));
}

#[test]
fn object_duplicate_shares_identity() {
    let rt = Runtime::new().unwrap();
    let a = Object::new(&rt).unwrap();
    let b = a.duplicate().unwrap();
    b.set("k", 1.0).unwrap();
    assert_eq!(a.get("k").unwrap().as_number(), Some(1.0));
    assert!(a.strict_equals(&b));
    // Setting the same object on two keys needs no manual cloning.
    rt.global().set("a1", &a).unwrap();
    rt.global().set("a2", &a).unwrap();
    assert_eq!(rt.eval("a1 === a2").unwrap().as_bool(), Some(true));
}

#[test]
fn queue_microtask() {
    let rt = Runtime::new().unwrap();

    // Set up a global variable and a function that modifies it
    rt.eval("var result = 0;").unwrap();
    let func = rt.eval("(function() { result = 42; })").unwrap();
    let func: Function = func.into_function().unwrap();

    rt.queue_microtask(&func).unwrap();
    let drained = rt.drain_microtasks().unwrap();
    assert!(drained);

    let val = rt.eval("result").unwrap();
    assert_eq!(val.as_number(), Some(42.0));
}

#[test]
fn promises_resolve_after_drain() {
    let rt = Runtime::new().unwrap();
    rt.eval("var out = 'pending'; Promise.resolve(7).then(v => { out = 'got ' + v })")
        .unwrap();
    assert_eq!(rt.eval("out").unwrap().to_rust_string().unwrap(), "pending");
    assert!(rt.drain_microtasks().unwrap());
    assert_eq!(rt.eval("out").unwrap().to_rust_string().unwrap(), "got 7");
}

#[test]
fn drain_microtasks_bounded_on_empty_queue() {
    let rt = Runtime::new().unwrap();
    assert!(rt.drain_microtasks_bounded(0).unwrap());
    assert!(rt.drain_microtasks_bounded(1).unwrap());
}

#[test]
fn drain_microtasks_bounded_hint_is_ignored_by_hermes() {
    let rt = Runtime::new().unwrap();
    // Three queued microtasks, plus one that queues another while draining.
    rt.eval(
        "var ran = 0;
         for (var i = 0; i < 3; i++) Promise.resolve().then(() => { ran++ });
         Promise.resolve().then(() => { ran++ }).then(() => { ran++ });",
    )
    .unwrap();
    assert_eq!(rt.eval("ran").unwrap().as_number(), Some(0.0));

    // Hermes does not implement the hint: a bound of one still runs the whole
    // queue, including the microtask queued while draining, and reports it
    // drained.
    assert!(rt.drain_microtasks_bounded(1).unwrap());
    assert_eq!(rt.eval("ran").unwrap().as_number(), Some(5.0));
    assert!(rt.drain_microtasks_bounded(1).unwrap());
    assert_eq!(rt.eval("ran").unwrap().as_number(), Some(5.0));
}

#[test]
fn drain_microtasks_bounded_zero_still_drains() {
    let rt = Runtime::new().unwrap();
    rt.eval("var ran = 0; Promise.resolve().then(() => { ran++ });")
        .unwrap();
    assert!(rt.drain_microtasks_bounded(0).unwrap());
    assert_eq!(rt.eval("ran").unwrap().as_number(), Some(1.0));
}

#[test]
fn drain_microtasks_bounded_clamps_large_values() {
    let rt = Runtime::new().unwrap();
    // Values above i32::MAX must not wrap to a negative hint or fail.
    for max in [i32::MAX as u32, i32::MAX as u32 + 1, u32::MAX] {
        rt.eval("var ran = 0; Promise.resolve().then(() => { ran++ });")
            .unwrap();
        assert!(rt.drain_microtasks_bounded(max).unwrap(), "{max}");
        assert_eq!(rt.eval("ran").unwrap().as_number(), Some(1.0), "{max}");
    }
}

#[test]
fn drain_microtasks_bounded_stops_on_throwing_microtask() {
    let rt = Runtime::new().unwrap();
    rt.eval("var ran = 0;").unwrap();
    let throws: Function = rt
        .eval("(function() { throw new Error('boom'); })")
        .unwrap()
        .into_function()
        .unwrap();
    let counts: Function = rt
        .eval("(function() { ran++; })")
        .unwrap()
        .into_function()
        .unwrap();
    rt.queue_microtask(&throws).unwrap();
    rt.queue_microtask(&counts).unwrap();

    // The throwing microtask is discarded and the rest stay queued.
    let err = rt.drain_microtasks_bounded(10).unwrap_err();
    assert!(err.to_string().contains("boom"), "unexpected error: {err}");
    assert_eq!(rt.eval("ran").unwrap().as_number(), Some(0.0));

    assert!(rt.drain_microtasks_bounded(10).unwrap());
    assert_eq!(rt.eval("ran").unwrap().as_number(), Some(1.0));
}

// =============================================================================
// Hermes-specific
// =============================================================================

#[test]
fn unique_id_object() {
    let rt = Runtime::new().unwrap();
    let obj1 = Object::new(&rt).unwrap();
    let obj2 = Object::new(&rt).unwrap();
    let id1 = obj1.unique_id();
    let id2 = obj2.unique_id();
    assert_ne!(id1, 0);
    assert_ne!(id2, 0);
    assert_ne!(id1, id2);
}

#[test]
fn unique_id_string() {
    let rt = Runtime::new().unwrap();
    let s1 = JsString::new(&rt, "hello").unwrap();
    let s2 = JsString::new(&rt, "world").unwrap();
    let id1 = s1.unique_id();
    let id2 = s2.unique_id();
    assert_ne!(id1, 0);
    assert_ne!(id2, 0);
    assert_ne!(id1, id2);
}

#[test]
fn unique_id_propnameid() {
    let rt = Runtime::new().unwrap();
    let p1 = PropNameId::from_utf8(&rt, "alpha").unwrap();
    let p2 = PropNameId::from_utf8(&rt, "beta").unwrap();
    let id1 = p1.unique_id();
    let id2 = p2.unique_id();
    assert_ne!(id1, 0);
    assert_ne!(id2, 0);
    assert_ne!(id1, id2);
}

#[test]
fn bigint_get_int64() {
    let rt = Runtime::new().unwrap();
    let bi = BigInt::from_i64(&rt, -123).unwrap();
    assert!(bi.is_i64());
    assert_eq!(bi.truncate_to_i64(), -123);
}

#[test]
fn bigint_checked_conversions() {
    let rt = Runtime::new().unwrap();
    let big = |src: &str| rt.eval(src).unwrap().into_bigint().unwrap();
    let assert_range_error = |err: rusty_hermes::Error, method: &str| match err {
        rusty_hermes::Error::JsException { name, message, .. } => {
            assert_eq!(name.as_deref(), Some("RangeError"));
            assert!(message.contains(method), "unexpected message {message:?}");
        }
        other => panic!("unexpected {other:?}"),
    };

    let zero = big("0n");
    assert_eq!(zero.as_i64().unwrap(), 0);
    assert_eq!(zero.as_u64().unwrap(), 0);

    let min = BigInt::from_i64(&rt, i64::MIN).unwrap();
    assert_eq!(min.as_i64().unwrap(), i64::MIN);
    assert_range_error(min.as_u64().unwrap_err(), "as_u64");

    let max = BigInt::from_i64(&rt, i64::MAX).unwrap();
    assert_eq!(max.as_i64().unwrap(), i64::MAX);
    assert_eq!(max.as_u64().unwrap(), i64::MAX as u64);

    // i64::MAX + 1 fits a u64 but not an i64.
    let above_i64 = big("2n ** 63n");
    assert_range_error(above_i64.as_i64().unwrap_err(), "as_i64");
    assert_eq!(above_i64.as_u64().unwrap(), 1 << 63);

    let below_i64 = big("-(2n ** 63n) - 1n");
    assert_range_error(below_i64.as_i64().unwrap_err(), "as_i64");
    assert_range_error(below_i64.as_u64().unwrap_err(), "as_u64");

    let minus_one = BigInt::from_i64(&rt, -1).unwrap();
    assert_eq!(minus_one.as_i64().unwrap(), -1);
    assert_range_error(minus_one.as_u64().unwrap_err(), "as_u64");

    let u64_max = BigInt::from_u64(&rt, u64::MAX).unwrap();
    assert_eq!(u64_max.as_u64().unwrap(), u64::MAX);
    assert_range_error(u64_max.as_i64().unwrap_err(), "as_i64");

    let above_u64 = big("2n ** 64n");
    assert_range_error(above_u64.as_i64().unwrap_err(), "as_i64");
    assert_range_error(above_u64.as_u64().unwrap_err(), "as_u64");

    for src in ["2n ** 200n", "-(2n ** 200n)"] {
        let huge = big(src);
        assert_range_error(huge.as_i64().unwrap_err(), "as_i64");
        assert_range_error(huge.as_u64().unwrap_err(), "as_u64");
    }

    // The unchecked forms still truncate.
    assert_eq!(above_u64.truncate_to_u64(), 0);
    assert_eq!(u64_max.truncate_to_i64(), -1);
}

#[test]
fn bigint_unique_id() {
    let rt = Runtime::new().unwrap();
    let bi1 = BigInt::from_i64(&rt, 100).unwrap();
    let bi2 = BigInt::from_i64(&rt, 200).unwrap();
    let id1 = bi1.unique_id();
    let id2 = bi2.unique_id();
    assert_ne!(id1, 0);
    assert_ne!(id2, 0);
    assert_ne!(id1, id2);
}

#[test]
fn runtime_config_new_fields() {
    // Just verify that creating a runtime with new config fields doesn't crash
    let config = RuntimeConfig::builder()
        .enable_async_generators(true)
        .bytecode_warmup_percent(0)
        .randomize_memory_layout(false)
        .build();
    let rt = Runtime::with_config(config).unwrap();
    let val = rt.eval("1 + 1").unwrap();
    assert_eq!(val.as_number(), Some(2.0));
}

#[test]
fn reset_timezone_cache() {
    let rt = Runtime::new().unwrap();
    // Just verify it doesn't crash
    rt.reset_timezone_cache();
}

#[test]
fn code_coverage_profiler() {
    // Just verify the API calls don't crash
    let was_enabled = Runtime::is_code_coverage_profiler_enabled();
    Runtime::enable_code_coverage_profiler();
    assert!(Runtime::is_code_coverage_profiler_enabled());
    Runtime::disable_code_coverage_profiler();
    if !was_enabled {
        assert!(!Runtime::is_code_coverage_profiler_enabled());
    }
}

#[test]
fn register_for_profiling() {
    let rt = Runtime::new().unwrap();
    // Just verify it doesn't crash
    rt.register_for_profiling();
    rt.unregister_for_profiling();
}

#[test]
fn value_unique_id() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("({})").unwrap();
    let id = val.unique_id();
    assert_ne!(id, 0);
}

#[test]
fn symbol_unique_id() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("Symbol('test')").unwrap();
    let sym = val.into_symbol().unwrap();
    let id = sym.unique_id();
    assert_ne!(id, 0);
    assert_eq!(
        sym.to_js_string().unwrap().to_rust_string().unwrap(),
        "Symbol(test)"
    );
}

#[test]
fn heap_limit_turns_oom_into_an_error() {
    let rt =
        Runtime::with_config(RuntimeConfig::builder().max_heap_size(16 << 20).build()).unwrap();
    let err = rt
        .eval("var a = []; for (;;) a.push(new Array(1024).fill(1))")
        .unwrap_err();
    assert!(
        matches!(err, rusty_hermes::Error::Native(ref m) if m.starts_with("Out of memory: ")),
        "unexpected error: {err}"
    );
    // The runtime stays usable after the failed allocation.
    rt.eval("a = null").unwrap();
    rt.collect_garbage("after oom").unwrap();
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}

#[test]
fn collect_garbage_and_heap_info() {
    let rt = Runtime::new().unwrap();
    rt.eval("var keep = []; for (let i = 0; i < 1000; i++) keep.push({i})")
        .unwrap();
    let info = rt.heap_info(false).unwrap();
    assert!(
        info.contains_key("hermes_allocatedBytes"),
        "keys: {:?}",
        info.keys().collect::<Vec<_>>()
    );
    let before = info["hermes_allocatedBytes"];
    rt.eval("keep = null").unwrap();
    rt.collect_garbage("test").unwrap();
    let after = rt.heap_info(false).unwrap()["hermes_allocatedBytes"];
    assert!(after < before, "before={before} after={after}");
}

// wasmtime does not preopen the temporary directory.
#[cfg(all(feature = "memory-instrumentation", not(target_family = "wasm")))]
#[test]
fn heap_snapshot_to_file() {
    let rt = Runtime::new().unwrap();
    let path =
        std::env::temp_dir().join(format!("rusty_hermes_{}.heapsnapshot", std::process::id()));
    rt.create_heap_snapshot(path.to_str().unwrap()).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
    let _ = std::fs::remove_file(path);
}

#[cfg(feature = "intl")]
#[test]
fn intl_is_available_with_the_feature() {
    let rt = Runtime::new().unwrap();
    assert_eq!(
        rt.eval("typeof Intl").unwrap().to_rust_string().unwrap(),
        "object"
    );
    assert_eq!(
        rt.eval("new Intl.NumberFormat('en-US').format(1234.5)")
            .unwrap()
            .to_rust_string()
            .unwrap(),
        "1,234.5"
    );
}

// -- previously uncovered public API -----------------------------------------

#[test]
fn function_call_as_constructor() {
    let rt = Runtime::new().unwrap();
    rt.eval("function Point(x, y) { this.x = x; this.y = y; }")
        .unwrap();
    let point = rt.global().get("Point").unwrap();
    let ctor = point.duplicate().unwrap().into_function().unwrap();
    let args = [Value::from_number(&rt, 1.0), Value::from_number(&rt, 2.0)];
    let obj = ctor
        .call_as_constructor(&args)
        .unwrap()
        .into_object()
        .unwrap();
    assert_eq!(obj.get("x").unwrap().as_number(), Some(1.0));
    assert_eq!(obj.get("y").unwrap().as_number(), Some(2.0));
    assert!(obj.instance_of(&point.into_object().unwrap()).unwrap());
}

#[test]
fn function_call_as_constructor_propagates_throws() {
    let rt = Runtime::new().unwrap();
    let ctor = rt
        .eval("(function() { throw new RangeError('nope'); })")
        .unwrap()
        .into_function()
        .unwrap();
    match ctor.call_as_constructor(&[]).unwrap_err() {
        rusty_hermes::Error::JsException { name, message, .. } => {
            assert_eq!(name.as_deref(), Some("RangeError"));
            assert_eq!(message, "nope");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn function_call_as_constructor_rejects_foreign_args() {
    let rt = Runtime::new().unwrap();
    let other = Runtime::new().unwrap();
    let ctor = rt.eval("(function() {})").unwrap().into_function().unwrap();
    let err = ctor
        .call_as_constructor(&[Value::from_number(&other, 1.0)])
        .unwrap_err();
    assert!(err.to_string().contains("different runtime"), "{err}");
}

#[test]
fn eval_with_url_names_the_script_in_stack_traces() {
    let rt = Runtime::new().unwrap();
    let err = rt
        .eval_with_url("throw new Error('boom')", "my-script.js")
        .unwrap_err();
    match err {
        rusty_hermes::Error::JsException {
            stack: Some(stack), ..
        } => assert!(stack.contains("my-script.js"), "{stack}"),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn eval_with_source_map() {
    let rt = Runtime::new().unwrap();
    // A minimal valid source map: generated line 1 maps to orig.ts line 1.
    let map =
        br#"{"version":3,"file":"out.js","sources":["orig.ts"],"names":[],"mappings":"AAAA"}"#;
    let v = rt.eval_with_source_map("20 + 22", map, "out.js").unwrap();
    assert_eq!(v.as_number(), Some(42.0));

    // Stack traces are mapped back through the source map.
    let err = rt
        .eval_with_source_map("throw new Error('boom')", map, "out.js")
        .unwrap_err();
    match err {
        rusty_hermes::Error::JsException {
            stack: Some(stack),
            message,
            ..
        } => {
            assert_eq!(message, "boom");
            assert!(stack.contains("orig.ts"), "{stack}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn eval_with_invalid_source_map_fails() {
    let rt = Runtime::new().unwrap();
    assert!(
        rt.eval_with_source_map("1", b"not a source map", "out.js")
            .is_err()
    );
}

#[test]
fn object_is_array_buffer() {
    let rt = Runtime::new().unwrap();
    let buf = rt
        .eval("new ArrayBuffer(4)")
        .unwrap()
        .into_object()
        .unwrap();
    assert!(buf.is_array_buffer());
    let plain = rt.eval("({})").unwrap().into_object().unwrap();
    assert!(!plain.is_array_buffer());
    let view = rt.eval("new Uint8Array(4)").unwrap().into_object().unwrap();
    assert!(!view.is_array_buffer());
    assert!(view.is_typed_array());
}

#[test]
fn runtime_as_raw_round_trips() {
    let rt = Runtime::new().unwrap();
    let raw = rt.as_raw();
    assert!(!raw.is_null());
    let borrowed = unsafe { Runtime::borrow_raw(raw) };
    assert_eq!(borrowed.eval("6 * 7").unwrap().as_number(), Some(42.0));
    assert_eq!(borrowed.as_raw(), raw);
}

#[test]
fn bytecode_helpers_ignore_non_bytecode() {
    // Neither helper may read past a buffer that is not Hermes bytecode.
    for data in [&b""[..], b"x", b"not bytecode"] {
        assert!(Runtime::get_bytecode_epilogue(data).is_none());
        Runtime::prefetch_bytecode(data);
    }
}

// The profiler needs signals and a sampling thread, and the test writes
// to the temporary directory, which wasmtime does not preopen.
#[cfg(not(target_family = "wasm"))]
#[test]
fn sampling_profiler_dumps_a_trace() {
    let rt = Runtime::new().unwrap();
    Runtime::enable_sampling_profiler().unwrap();
    rt.register_for_profiling();
    rt.eval("let s = 0; for (let i = 0; i < 100000; i++) { s += i; } s")
        .unwrap();
    let path = std::env::temp_dir().join(format!("rusty_hermes_trace_{}.json", std::process::id()));
    Runtime::dump_sampled_trace_to_file(path.to_str().unwrap()).unwrap();
    rt.unregister_for_profiling();
    Runtime::disable_sampling_profiler();
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
    std::fs::remove_file(&path).unwrap();
}

#[cfg(target_family = "wasm")]
#[test]
fn sampling_profiler_is_unavailable_on_wasm() {
    assert!(Runtime::enable_sampling_profiler().is_err());
    Runtime::disable_sampling_profiler();
}

#[test]
fn dump_sampled_trace_rejects_bad_paths() {
    assert!(Runtime::dump_sampled_trace_to_file("has\0nul").is_err());
    assert!(
        Runtime::dump_sampled_trace_to_file("/nonexistent-dir/rusty_hermes/trace.json").is_err()
    );
}
