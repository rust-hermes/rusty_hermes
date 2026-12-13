// These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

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
    let ns = Object::new(&rt).unwrap();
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

// -- raw identifiers (#51) ----------------------------------------------------

#[hermes_op]
fn r#type(a: f64) -> String {
    format!("type:{a}")
}

#[test]
fn hermes_op_raw_ident_js_name() {
    assert_eq!(r#type::NAME, "type");
    let rt = Runtime::new().unwrap();
    r#type::register(&rt).unwrap();
    let val = rt.eval("type(1)").unwrap().to_rust_string().unwrap();
    assert_eq!(val, "type:1");
    let has_raw = rt
        .eval("Object.getOwnPropertyNames(globalThis).includes('r#type')")
        .unwrap();
    assert_eq!(has_raw.as_bool(), Some(false));
}

// -- the op name does not occupy the value namespace (#49) ---------------------

#[test]
fn hermes_op_name_usable_as_local() {
    // `add` and `total` are ops in scope; these must be fresh bindings.
    let add = 3.0_f64;
    let total = add + 1.0;
    assert_eq!(total, 4.0);
    assert_eq!(add::call(add, total), 7.0);
}

#[hermes_op]
fn id(id: f64) -> f64 {
    id
}

#[hermes_op]
fn area(add: f64, total: f64) -> f64 {
    add * total
}

#[test]
fn hermes_op_param_named_like_an_op() {
    assert_eq!(id::call(5.0), 5.0);
    assert_eq!(area::call(2.0, 3.0), 6.0);
    let rt = Runtime::new().unwrap();
    id::register(&rt).unwrap();
    area::register(&rt).unwrap();
    assert_eq!(
        rt.eval("id(4) + area(2, 5)").unwrap().as_number(),
        Some(14.0)
    );
}

#[hermes_op]
fn fact(n: f64) -> f64 {
    if n <= 1.0 { 1.0 } else { n * fact(n - 1.0) }
}

#[test]
fn hermes_op_recursive() {
    assert_eq!(fact::call(5.0), 120.0);
    let rt = Runtime::new().unwrap();
    fact::register(&rt).unwrap();
    assert_eq!(rt.eval("fact(6)").unwrap().as_number(), Some(720.0));
}

/// Ops named like the locals of the expansion, next to items with the same
/// names in the value namespace.
mod expansion_names {
    #![allow(non_upper_case_globals, non_camel_case_types, dead_code)]
    use rusty_hermes::hermes_op;

    const v: f64 = -1.0;
    const e: f64 = -1.0;
    const args: f64 = -1.0;
    const result: f64 = -1.0;

    #[hermes_op]
    pub fn f(a: f64) -> f64 {
        a + 1.0
    }
    #[hermes_op]
    pub fn e(a: f64) -> f64 {
        a + 2.0
    }
    #[hermes_op]
    pub fn payload(a: f64) -> f64 {
        a + 3.0
    }
    #[hermes_op]
    pub fn result(a: f64) -> f64 {
        a + 4.0
    }
}

#[test]
fn hermes_op_named_like_expansion_locals() {
    use expansion_names::{e, f, payload, result};
    let rt = Runtime::new().unwrap();
    f::register(&rt).unwrap();
    e::register(&rt).unwrap();
    payload::register(&rt).unwrap();
    result::register_on(&rt.global()).unwrap();
    let val = rt.eval("f(0) + e(0) + payload(0) + result(0)").unwrap();
    assert_eq!(val.as_number(), Some(10.0));
}

// -- parameters named like the trampoline's internals (#52) --------------------

#[hermes_op]
#[allow(clippy::too_many_arguments)]
fn internals(
    __rt: f64,
    __this: f64,
    __args: f64,
    __argc: f64,
    __user_data: f64,
    __args_slice: f64,
    __undef: f64,
    __result: f64,
) -> f64 {
    __rt + __this + __args + __argc + __user_data + __args_slice + __undef + __result
}

#[test]
fn hermes_op_params_named_like_internals() {
    let rt = Runtime::new().unwrap();
    internals::register(&rt).unwrap();
    let val = rt.eval("internals(1, 2, 3, 4, 5, 6, 7, 8)").unwrap();
    assert_eq!(val.as_number(), Some(36.0));
}

// -- attributes reach the right items (#52) -----------------------------------

mod attributes {
    #![deny(warnings)]
    use rusty_hermes::hermes_op;

    /// A deprecated op: the expansion itself must not trip the lint.
    #[hermes_op]
    #[deprecated = "use something else"]
    pub fn old(a: f64) -> f64 {
        a
    }

    /// `expect` must be fulfilled by the body and not leak elsewhere.
    #[hermes_op]
    #[expect(unused_variables)]
    pub fn ignores(a: f64, unused: f64) -> f64 {
        a
    }

    /// `cfg` removes the whole op, not just `call`.
    #[hermes_op]
    #[cfg(any())]
    pub fn gone(a: f64) -> f64 {
        a
    }
}

#[test]
#[allow(deprecated)]
fn hermes_op_attributes() {
    use attributes::{ignores, old};
    assert_eq!(old::call(1.0), 1.0);
    assert_eq!(ignores::call(2.0, 3.0), 2.0);
    let rt = Runtime::new().unwrap();
    old::register(&rt).unwrap();
    assert_eq!(rt.eval("old(4)").unwrap().as_number(), Some(4.0));
}

// -- handle arguments, the runtime and `this` (#45) ----------------------------

mod handle_ops {
    use rusty_hermes::{
        Error, Function, JsString, Object, Result, Runtime, This, Value, hermes_op,
    };

    /// Handle arguments tied to the runtime's lifetime.
    #[hermes_op]
    pub fn get_prop<'rt>(obj: Object<'rt>, key: String) -> Result<Value<'rt>> {
        obj.get(key.as_str())
    }

    /// A `Function` argument, called back from the op.
    #[hermes_op]
    pub fn apply<'rt>(f: Function<'rt>, x: f64) -> Result<Value<'rt>> {
        f.call(&[Value::from_number(f.runtime(), x)])
    }

    /// Any `Value`, with elided lifetimes.
    #[hermes_op]
    pub fn type_name(v: Value<'_>) -> String {
        format!("{:?}", v.kind())
    }

    /// The runtime, anywhere in the parameter list.
    #[hermes_op]
    pub fn make_point<'rt>(x: f64, rt: &'rt Runtime, y: f64) -> Result<Object<'rt>> {
        let point = Object::new(rt)?;
        point.set("x", x)?;
        point.set("y", y)?;
        Ok(point)
    }

    /// `this` as an object; throws without an object receiver.
    #[hermes_op]
    pub fn sum_xy<'rt>(this: This<Object<'rt>>, scale: Option<f64>) -> Result<f64> {
        let get = |k: &str| -> Result<f64> {
            this.get(k)?
                .as_number()
                .ok_or_else(|| Error::js_named("TypeError", format!("{k} is not a number")))
        };
        Ok((get("x")? + get("y")?) * scale.unwrap_or(1.0))
    }

    /// `this` as any value, together with the runtime.
    #[hermes_op]
    pub fn describe_this<'rt>(rt: &'rt Runtime, this: This<Value<'rt>>) -> Result<JsString<'rt>> {
        JsString::new(rt, &format!("{:?}", this.kind()))
    }

    thread_local! {
        /// The runtime `foreign` takes its object from, set by the test.
        pub static OTHER: std::cell::Cell<Option<&'static Runtime>> =
            const { std::cell::Cell::new(None) };
    }

    /// Returns an object of another runtime: the shared wrapper rejects it.
    #[hermes_op]
    pub fn foreign<'rt>(_rt: &'rt Runtime) -> Value<'rt> {
        let other = OTHER.get().expect("the test sets OTHER");
        Object::new(other).unwrap().into()
    }
}

#[test]
fn hermes_op_handle_arguments() {
    use handle_ops::{apply, get_prop, type_name};
    let rt = Runtime::new().unwrap();
    get_prop::register(&rt).unwrap();
    apply::register(&rt).unwrap();
    type_name::register(&rt).unwrap();
    assert_eq!(
        rt.eval("get_prop({ a: 41 }, 'a') + 1").unwrap().as_number(),
        Some(42.0)
    );
    assert_eq!(
        rt.eval("apply(x => x * 2, 21)").unwrap().as_number(),
        Some(42.0)
    );
    let s = rt.eval("type_name(null) + ',' + type_name({})").unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "Null,Object");
    // A wrong handle type is a TypeError, as for any other argument.
    let caught = rt
        .eval("try { get_prop(1, 'a'); 'no error' } catch (e) { e instanceof TypeError }")
        .unwrap();
    assert_eq!(caught.as_bool(), Some(true));
}

#[test]
fn hermes_op_runtime_and_this() {
    use handle_ops::{describe_this, make_point, sum_xy};
    let rt = Runtime::new().unwrap();
    make_point::register(&rt).unwrap();
    sum_xy::register(&rt).unwrap();
    describe_this::register(&rt).unwrap();

    // `&Runtime` and `This<T>` take no JavaScript argument position.
    let lengths = rt
        .eval("[make_point.length, sum_xy.length, describe_this.length].join()")
        .unwrap();
    assert_eq!(lengths.to_rust_string().unwrap(), "2,1,0");

    let v = rt
        .eval("const p = make_point(1, 2); p.x * 10 + p.y")
        .unwrap();
    assert_eq!(v.as_number(), Some(12.0));
    assert_eq!(
        rt.eval("sum_xy.call({ x: 3, y: 4 }, 2)")
            .unwrap()
            .as_number(),
        Some(14.0)
    );
    assert_eq!(
        rt.eval("({ x: 1, y: 1, sum_xy }).sum_xy()")
            .unwrap()
            .as_number(),
        Some(2.0)
    );
    let caught = rt
        .eval("try { sum_xy(); 'no error' } catch (e) { e instanceof TypeError }")
        .unwrap();
    assert_eq!(caught.as_bool(), Some(true));
    let s = rt.eval("describe_this.call({})").unwrap();
    assert_eq!(s.to_rust_string().unwrap(), "Object");

    // `call` keeps the Rust signature.
    let p = make_point::call(5.0, &rt, 6.0).unwrap();
    assert_eq!(p.get("y").unwrap().as_number(), Some(6.0));
}

#[test]
fn hermes_op_returning_a_foreign_value_throws() {
    // A second runtime for `foreign`, freed again at the end of the test.
    let other: &'static Runtime = Box::leak(Box::new(Runtime::new().unwrap()));
    handle_ops::OTHER.set(Some(other));
    {
        let rt = Runtime::new().unwrap();
        handle_ops::foreign::register(&rt).unwrap();
        let message = rt
            .eval("try { foreign(); 'no error' } catch (e) { String(e.message) }")
            .unwrap()
            .to_rust_string()
            .unwrap();
        assert!(message.contains("different runtime"), "{message}");
        assert_eq!(rt.eval("1 + 1").unwrap().as_number(), Some(2.0));
    }
    handle_ops::OTHER.set(None);
    // SAFETY: `other` came from `Box::leak` above, and `rt` and its
    // functions, the only users, are gone.
    drop(unsafe { Box::from_raw(std::ptr::from_ref(other).cast_mut()) });
}
