use rusty_hermes::{Error, FromJs, IntoJs, Object, Runtime, hermes_op};

// -- Basic hermes_op ---------------------------------------------------------

#[hermes_op]
fn add(a: f64, b: f64) -> f64 {
    a + b
}

#[test]
fn hermes_op_basic() {
    let rt = Runtime::new().unwrap();
    add::register(&rt).unwrap();
    let val = rt.eval("add(10, 20)").unwrap();
    assert_eq!(val.as_number(), Some(30.0));
    assert_eq!(add::NAME, "add");
}

#[test]
fn hermes_op_call_from_rust() {
    assert_eq!(add::call(1.0, 2.0), 3.0);
}

#[test]
fn hermes_op_create_and_register_on() {
    let rt = Runtime::new().unwrap();
    let f = add::create(&rt).unwrap();
    assert!(f.is_host_function());
    let ns = Object::new(&rt);
    add::register_on(&ns).unwrap();
    rt.global().set("ns", ns).unwrap();
    assert_eq!(rt.eval("ns.add(2, 3)").unwrap().as_number(), Some(5.0));
    // `add` was never registered globally.
    assert!(rt.eval("add(1, 1)").is_err());
}

// -- hermes_op with custom name ----------------------------------------------

#[hermes_op(name = "greet")]
fn greet_impl(name: String) -> String {
    format!("Hello, {name}!")
}

#[test]
fn hermes_op_custom_name() {
    let rt = Runtime::new().unwrap();
    greet_impl::register(&rt).unwrap();
    let val = rt.eval("greet('World')").unwrap();
    let s = val.into_string().unwrap().to_rust_string().unwrap();
    assert_eq!(s, "Hello, World!");
    assert_eq!(greet_impl::NAME, "greet");
}

// -- hermes_op with Result return type (error propagation) -------------------

#[hermes_op]
fn divide(a: f64, b: f64) -> rusty_hermes::Result<f64> {
    if b == 0.0 {
        Err(rusty_hermes::Error::RuntimeError("division by zero".into()))
    } else {
        Ok(a / b)
    }
}

#[test]
fn hermes_op_result_ok() {
    let rt = Runtime::new().unwrap();
    divide::register(&rt).unwrap();
    let val = rt.eval("divide(10, 2)").unwrap();
    assert_eq!(val.as_number(), Some(5.0));
}

#[test]
fn hermes_op_result_err() {
    let rt = Runtime::new().unwrap();
    divide::register(&rt).unwrap();
    let result = rt.eval("divide(10, 0)");
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(err_msg.contains("division by zero"), "error: {err_msg}");
}

#[test]
fn hermes_op_result_err_is_catchable_in_js() {
    let rt = Runtime::new().unwrap();
    divide::register(&rt).unwrap();
    let val = rt
        .eval("var after = false; var msg = ''; try { divide(1, 0); after = true } catch (e) { msg = e.message } msg + '|' + after")
        .unwrap();
    assert_eq!(val.to_rust_string().unwrap(), "division by zero|false");
}

// -- custom error types via Into<Error> --------------------------------------

#[derive(Debug)]
struct MyError(&'static str);

impl From<MyError> for Error {
    fn from(e: MyError) -> Self {
        Error::js_named("RangeError", e.0)
    }
}

#[hermes_op]
fn checked(n: f64) -> Result<f64, MyError> {
    if n < 0.0 {
        Err(MyError("negative"))
    } else {
        Ok(n)
    }
}

#[test]
fn hermes_op_custom_error_class() {
    let rt = Runtime::new().unwrap();
    checked::register(&rt).unwrap();
    let val = rt
        .eval(
            "try { checked(-1) } catch (e) { e instanceof RangeError && e.message === 'negative' }",
        )
        .unwrap();
    assert_eq!(val.as_bool(), Some(true));
    assert_eq!(rt.eval("checked(2)").unwrap().as_number(), Some(2.0));
}

// -- string errors -------------------------------------------------------------

#[hermes_op]
fn shout(s: String) -> Result<String, String> {
    if s.is_empty() {
        Err("empty".to_string())
    } else {
        Ok(s.to_uppercase())
    }
}

#[test]
fn hermes_op_string_error() {
    let rt = Runtime::new().unwrap();
    shout::register(&rt).unwrap();
    assert_eq!(
        rt.eval("shout('hi')").unwrap().to_rust_string().unwrap(),
        "HI"
    );
    let err = rt.eval("shout('')").unwrap_err();
    assert!(matches!(err, Error::JsException { ref message, .. } if message == "empty"));
}

// -- hermes_op with derived type args/returns --------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Vec2 {
    x: f64,
    y: f64,
}

#[hermes_op]
fn vec2_add(a: Vec2, b: Vec2) -> Vec2 {
    Vec2 {
        x: a.x + b.x,
        y: a.y + b.y,
    }
}

#[test]
fn hermes_op_with_derived_types() {
    let rt = Runtime::new().unwrap();
    vec2_add::register(&rt).unwrap();
    let val = rt
        .eval("var r = vec2_add({x: 1, y: 2}, {x: 3, y: 4}); r.x + r.y")
        .unwrap();
    assert_eq!(val.as_number(), Some(10.0));
}

// -- Option / Vec / HashMap arguments ------------------------------------------

#[hermes_op]
fn maybe_double(n: Option<f64>) -> Option<f64> {
    n.map(|n| n * 2.0)
}

#[test]
fn hermes_op_option_args() {
    let rt = Runtime::new().unwrap();
    maybe_double::register(&rt).unwrap();
    assert_eq!(rt.eval("maybe_double(4)").unwrap().as_number(), Some(8.0));
    assert!(rt.eval("maybe_double()").unwrap().is_null());
    assert!(rt.eval("maybe_double(null)").unwrap().is_null());
}

#[hermes_op]
fn total(items: Vec<f64>) -> f64 {
    items.iter().sum()
}

#[hermes_op]
fn keys(map: std::collections::BTreeMap<String, f64>) -> Vec<String> {
    map.into_keys().collect()
}

#[test]
fn hermes_op_collection_args() {
    let rt = Runtime::new().unwrap();
    total::register(&rt).unwrap();
    keys::register(&rt).unwrap();
    assert_eq!(
        rt.eval("total([1, 2, 3.5])").unwrap().as_number(),
        Some(6.5)
    );
    assert_eq!(
        rt.eval("keys({b: 1, a: 2}).join()")
            .unwrap()
            .to_rust_string()
            .unwrap(),
        "a,b"
    );
}

// -- hermes_op with no args --------------------------------------------------

#[hermes_op]
fn get_answer() -> i32 {
    42
}

#[test]
fn hermes_op_no_args() {
    let rt = Runtime::new().unwrap();
    get_answer::register(&rt).unwrap();
    let val = rt.eval("get_answer()").unwrap();
    assert_eq!(val.as_number(), Some(42.0));
}

// -- hermes_op with many args (proves no 8-arg limit) ------------------------

#[hermes_op]
fn sum10(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64, g: f64, h: f64, i: f64, j: f64) -> f64 {
    a + b + c + d + e + f + g + h + i + j
}

#[test]
fn hermes_op_ten_args() {
    let rt = Runtime::new().unwrap();
    sum10::register(&rt).unwrap();
    let val = rt.eval("sum10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10)").unwrap();
    assert_eq!(val.as_number(), Some(55.0));
}

// -- panics -----------------------------------------------------------------------

#[hermes_op]
fn boom() -> f64 {
    panic!("rust panic inside op")
}

// Without unwinding (wasm targets) a panic aborts the process instead.
#[cfg(panic = "unwind")]
#[test]
fn hermes_op_panic_becomes_js_error() {
    let rt = Runtime::new().unwrap();
    boom::register(&rt).unwrap();
    let val = rt
        .eval("try { boom() } catch (e) { e.message }")
        .unwrap()
        .to_rust_string()
        .unwrap();
    assert!(val.contains("rust panic inside op"), "got: {val}");
    // The runtime is still usable afterwards.
    assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
}
