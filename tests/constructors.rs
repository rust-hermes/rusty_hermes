// These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{Error, Function, Object, Runtime, Value};

fn point(rt: &Runtime) -> Function<'_> {
    Function::from_constructor(rt, "Point", 2, |rt, this, args| {
        let this = this.duplicate()?.into_object()?;
        let arg = |i: usize| {
            args.get(i)
                .map_or(Ok(Value::undefined(rt)), Value::duplicate)
        };
        this.set("x", arg(0)?)?;
        this.set("y", arg(1)?)?;
        Ok(Value::undefined(rt))
    })
    .unwrap()
}

fn eval_string(rt: &Runtime, code: &str) -> String {
    rt.eval(code).unwrap().to_rust_string().unwrap()
}

#[test]
fn new_creates_instances() {
    let rt = Runtime::new().unwrap();
    rt.global().set("Point", point(&rt)).unwrap();
    let out = eval_string(
        &rt,
        "const p = new Point(1, 2); [p.x, p.y, p instanceof Point, p.constructor === Point].join()",
    );
    assert_eq!(out, "1,2,true,true");
}

#[test]
fn has_name_length_and_a_prototype() {
    let rt = Runtime::new().unwrap();
    rt.global().set("Point", point(&rt)).unwrap();
    rt.eval("Point.prototype.sum = function () { return this.x + this.y; }")
        .unwrap();
    let out = eval_string(
        &rt,
        "[Point.name, Point.length, new Point(3, 4).sum()].join()",
    );
    assert_eq!(out, "Point,2,7");
}

#[test]
fn calling_without_new_throws_a_type_error() {
    let rt = Runtime::new().unwrap();
    rt.global().set("Point", point(&rt)).unwrap();
    let out = eval_string(
        &rt,
        "try { Point(1, 2); 'no' } catch (e) { e.constructor.name }",
    );
    assert_eq!(out, "TypeError");
}

#[test]
fn subclasses_get_the_derived_prototype() {
    let rt = Runtime::new().unwrap();
    rt.global().set("Point", point(&rt)).unwrap();
    let out = eval_string(
        &rt,
        r#"
        class Point3 extends Point {
            constructor(x, y, z) { super(x, y); this.z = z; }
            sum() { return this.x + this.y + this.z; }
        }
        const q = new Point3(1, 2, 3);
        [q.sum(), q instanceof Point3, q instanceof Point].join()
        "#,
    );
    assert_eq!(out, "6,true,true");
}

#[test]
fn a_returned_object_replaces_this() {
    let rt = Runtime::new().unwrap();
    let boxed = Function::from_constructor(&rt, "Boxed", 1, |rt, _this, args| {
        let inner = Object::new(rt)?;
        inner.set("inner", &args[0])?;
        Ok(inner.into())
    })
    .unwrap();
    rt.global().set("Boxed", boxed).unwrap();
    let out = eval_string(
        &rt,
        "const b = new Boxed(9); [b.inner, b instanceof Boxed].join()",
    );
    assert_eq!(out, "9,false");
}

#[test]
fn errors_from_the_closure_propagate() {
    let rt = Runtime::new().unwrap();
    let strict = Function::from_constructor(&rt, "Strict", 0, |_rt, _this, _args| {
        Err(Error::js_named("RangeError", "bad"))
    })
    .unwrap();
    rt.global().set("Strict", strict).unwrap();
    let out = rt
        .eval("try { new Strict() } catch (e) { e instanceof RangeError && e.message === 'bad' }")
        .unwrap();
    assert_eq!(out.as_bool(), Some(true));
}

#[test]
fn can_be_called_as_a_constructor_from_rust() {
    let rt = Runtime::new().unwrap();
    let ctor = point(&rt);
    let instance = ctor
        .call_as_constructor(&[Value::from_number(&rt, 5.0), Value::from_number(&rt, 6.0)])
        .unwrap()
        .into_object()
        .unwrap();
    assert_eq!(instance.get("y").unwrap().as_number(), Some(6.0));
}
