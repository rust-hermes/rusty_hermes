// These tests run JavaScript source, which needs the `compiler` feature.
#![cfg(feature = "compiler")]

use rusty_hermes::{FromJs, IntoJs, Runtime, hermes_op};

// -- IntoJs / FromJs derive for structs ---------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

#[test]
fn roundtrip_named_struct() {
    let rt = Runtime::new().unwrap();
    let p = Point { x: 1.0, y: 2.0 };
    let val = rusty_hermes::IntoJs::into_js(p, &rt).unwrap();
    let p2: Point = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(p2, Point { x: 1.0, y: 2.0 });
}

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Wrapper(i32);

#[test]
fn roundtrip_newtype_struct() {
    let rt = Runtime::new().unwrap();
    let w = Wrapper(42);
    let val = rusty_hermes::IntoJs::into_js(w, &rt).unwrap();
    let w2: Wrapper = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(w2, Wrapper(42));
}

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Pair(f64, f64);

#[test]
fn roundtrip_tuple_struct() {
    let rt = Runtime::new().unwrap();
    let p = Pair(3.0, 4.0);
    let val = rusty_hermes::IntoJs::into_js(p, &rt).unwrap();
    let p2: Pair = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(p2, Pair(3.0, 4.0));
}

// -- Nested struct -----------------------------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Line {
    start: Point,
    end: Point,
}

#[test]
fn roundtrip_nested_struct() {
    let rt = Runtime::new().unwrap();
    let line = Line {
        start: Point { x: 0.0, y: 0.0 },
        end: Point { x: 10.0, y: 20.0 },
    };
    let val = rusty_hermes::IntoJs::into_js(line, &rt).unwrap();
    let l2: Line = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(
        l2,
        Line {
            start: Point { x: 0.0, y: 0.0 },
            end: Point { x: 10.0, y: 20.0 },
        }
    );
}

// -- Enum: unit variants -----------------------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
enum Color {
    Red,
    Green,
    Blue,
}

#[test]
fn roundtrip_enum_unit_variant() {
    let rt = Runtime::new().unwrap();

    let val = rusty_hermes::IntoJs::into_js(Color::Red, &rt).unwrap();
    let c: Color = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(c, Color::Red);

    let val = rusty_hermes::IntoJs::into_js(Color::Green, &rt).unwrap();
    let c: Color = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(c, Color::Green);

    let val = rusty_hermes::IntoJs::into_js(Color::Blue, &rt).unwrap();
    let c: Color = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(c, Color::Blue);
}

// -- Enum: struct variant ----------------------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
enum Shape {
    Point,
    Circle { radius: f64 },
    Rectangle { width: f64, height: f64 },
}

#[test]
fn roundtrip_enum_struct_variant() {
    let rt = Runtime::new().unwrap();
    let shape = Shape::Circle { radius: 5.0 };
    let val = rusty_hermes::IntoJs::into_js(shape, &rt).unwrap();
    let s2: Shape = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(s2, Shape::Circle { radius: 5.0 });
}

#[test]
fn roundtrip_enum_unit_variant_mixed() {
    let rt = Runtime::new().unwrap();
    let val = rusty_hermes::IntoJs::into_js(Shape::Point, &rt).unwrap();
    let s2: Shape = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(s2, Shape::Point);
}

// -- Enum: newtype variant ---------------------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
enum Message {
    Text(String),
    Coords(f64, f64),
}

#[test]
fn roundtrip_enum_newtype_variant() {
    let rt = Runtime::new().unwrap();
    let msg = Message::Text("hello".into());
    let val = rusty_hermes::IntoJs::into_js(msg, &rt).unwrap();
    let m2: Message = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(m2, Message::Text("hello".into()));
}

#[test]
fn roundtrip_enum_tuple_variant() {
    let rt = Runtime::new().unwrap();
    let msg = Message::Coords(1.0, 2.0);
    let val = rusty_hermes::IntoJs::into_js(msg, &rt).unwrap();
    let m2: Message = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(m2, Message::Coords(1.0, 2.0));
}

// -- FromJs from JS eval -----------------------------------------------------

#[test]
fn from_js_eval_object() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("({x: 3.125, y: 2.75})").unwrap();
    let p: Point = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(p, Point { x: 3.125, y: 2.75 });
}

// -- Derived types as host function args/returns -----------------------------

#[hermes_op]
fn get_x(p: Point) -> f64 {
    p.x
}

#[test]
fn derived_type_as_host_func_arg() {
    let rt = Runtime::new().unwrap();
    get_x::register(&rt).unwrap();
    let val = rt.eval("get_x({x: 42, y: 0})").unwrap();
    assert_eq!(val.as_number(), Some(42.0));
}

#[hermes_op]
fn make_point(x: f64, y: f64) -> Point {
    Point { x, y }
}

#[test]
fn derived_type_as_host_func_return() {
    let rt = Runtime::new().unwrap();
    make_point::register(&rt).unwrap();
    let val = rt.eval("var p = make_point(10, 20); p.x + p.y").unwrap();
    assert_eq!(val.as_number(), Some(30.0));
}

// -- Vec<T> FromJs -----------------------------------------------------------

#[test]
fn from_js_vec() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("[1, 2, 3, 4, 5]").unwrap();
    let v: Vec<i32> = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(v, vec![1, 2, 3, 4, 5]);
}

// -- HashMap FromJs ----------------------------------------------------------

#[test]
fn from_js_hashmap() {
    let rt = Runtime::new().unwrap();
    let val = rt.eval("({a: 1, b: 2, c: 3})").unwrap();
    let map: std::collections::HashMap<String, i32> =
        rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(map.len(), 3);
    assert_eq!(map["a"], 1);
    assert_eq!(map["b"], 2);
    assert_eq!(map["c"], 3);
}

// -- Error propagation in trampoline -----------------------------------------

#[hermes_op]
fn fail() -> rusty_hermes::Result<i32> {
    Err(rusty_hermes::Error::RuntimeError("boom".into()))
}

#[test]
fn trampoline_error_becomes_js_exception() {
    let rt = Runtime::new().unwrap();
    fail::register(&rt).unwrap();
    let result = rt.eval("fail()");
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
        err_msg.contains("boom"),
        "error should contain 'boom': {err_msg}"
    );

    // It is a real JS exception: catchable, and an Error instance.
    let caught = rt
        .eval("try { fail(); 'not thrown' } catch (e) { (e instanceof Error) + ':' + e.message }")
        .unwrap();
    assert_eq!(caught.to_rust_string().unwrap(), "true:boom");
}

#[hermes_op]
fn need_num(n: f64) -> f64 {
    n * 2.0
}

#[test]
fn trampoline_type_error_becomes_js_exception() {
    let rt = Runtime::new().unwrap();
    need_num::register(&rt).unwrap();
    let result = rt.eval("need_num('hello')");
    assert!(result.is_err());

    // Argument mismatches throw a TypeError that JS can catch.
    let caught = rt
        .eval("try { need_num('hello') } catch (e) { e instanceof TypeError && /expected number/.test(e.message) }")
        .unwrap();
    assert_eq!(caught.as_bool(), Some(true));
}

// -- Generic types -----------------------------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Boxed<T> {
    inner: T,
    tag: String,
}

#[test]
fn roundtrip_generic_struct() {
    let rt = Runtime::new().unwrap();
    let b = Boxed {
        inner: vec![1.0, 2.0],
        tag: "t".into(),
    };
    let val = rusty_hermes::IntoJs::into_js(b, &rt).unwrap();
    let b2: Boxed<Vec<f64>> = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(
        b2,
        Boxed {
            inner: vec![1.0, 2.0],
            tag: "t".into()
        }
    );
}

// -- Small integer types -----------------------------------------------------

#[test]
fn roundtrip_small_integers() {
    let rt = Runtime::new().unwrap();

    let val = rusty_hermes::IntoJs::into_js(42i8, &rt).unwrap();
    assert_eq!(i8::from_js(&rt, &val).unwrap(), 42i8);

    let val = rusty_hermes::IntoJs::into_js(200u8, &rt).unwrap();
    assert_eq!(u8::from_js(&rt, &val).unwrap(), 200u8);

    let val = rusty_hermes::IntoJs::into_js(-1000i16, &rt).unwrap();
    assert_eq!(i16::from_js(&rt, &val).unwrap(), -1000i16);

    let val = rusty_hermes::IntoJs::into_js(50000u16, &rt).unwrap();
    assert_eq!(u16::from_js(&rt, &val).unwrap(), 50000u16);

    let val = rusty_hermes::IntoJs::into_js(42usize, &rt).unwrap();
    assert_eq!(usize::from_js(&rt, &val).unwrap(), 42usize);

    let val = rusty_hermes::IntoJs::into_js(-7isize, &rt).unwrap();
    assert_eq!(isize::from_js(&rt, &val).unwrap(), -7isize);
}

#[hermes_op]
fn add_u8(a: u8, b: u8) -> u8 {
    a + b
}

#[test]
fn hermes_op_small_integers() {
    let rt = Runtime::new().unwrap();
    add_u8::register(&rt).unwrap();
    let val = rt.eval("add_u8(10, 20)").unwrap();
    assert_eq!(val.as_number(), Some(30.0));
}

// -- HashMap IntoJs ----------------------------------------------------------

#[test]
fn roundtrip_hashmap() {
    let rt = Runtime::new().unwrap();
    let mut map = std::collections::HashMap::new();
    map.insert("x".to_string(), 10i32);
    map.insert("y".to_string(), 20i32);
    let val = rusty_hermes::IntoJs::into_js(map, &rt).unwrap();
    let map2: std::collections::HashMap<String, i32> =
        rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(map2["x"], 10);
    assert_eq!(map2["y"], 20);
}

// -- BTreeMap ----------------------------------------------------------------

#[test]
fn roundtrip_btreemap() {
    let rt = Runtime::new().unwrap();
    let mut map = std::collections::BTreeMap::new();
    map.insert("a".to_string(), 1.0f64);
    map.insert("b".to_string(), 2.0);
    let val = rusty_hermes::IntoJs::into_js(map, &rt).unwrap();
    let map2: std::collections::BTreeMap<String, f64> =
        rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(map2["a"], 1.0);
    assert_eq!(map2["b"], 2.0);
}

// -- HashSet -----------------------------------------------------------------

#[test]
fn roundtrip_hashset() {
    let rt = Runtime::new().unwrap();
    let set: std::collections::HashSet<i32> = [1, 2, 3].into_iter().collect();
    let val = rusty_hermes::IntoJs::into_js(set, &rt).unwrap();
    let set2: std::collections::HashSet<i32> = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(set2.len(), 3);
    assert!(set2.contains(&1));
    assert!(set2.contains(&2));
    assert!(set2.contains(&3));
}

// -- BTreeSet ----------------------------------------------------------------

#[test]
fn roundtrip_btreeset() {
    let rt = Runtime::new().unwrap();
    let set: std::collections::BTreeSet<i32> = [10, 20, 30].into_iter().collect();
    let val = rusty_hermes::IntoJs::into_js(set, &rt).unwrap();
    let set2: std::collections::BTreeSet<i32> = rusty_hermes::FromJs::from_js(&rt, &val).unwrap();
    assert_eq!(set2, [10, 20, 30].into_iter().collect());
}

// -- raw identifiers (#40) -----------------------------------------------------

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct RawFields {
    r#type: f64,
    r#async: bool,
}

#[allow(non_camel_case_types)]
#[derive(IntoJs, FromJs, Debug, PartialEq)]
enum RawVariants {
    r#type,
    r#match { r#ref: f64 },
    r#async(f64),
}

fn js_keys(rt: &Runtime, val: rusty_hermes::Value<'_>) -> String {
    rt.global().set("__keys_of", val).unwrap();
    rt.eval("Object.keys(__keys_of).join()")
        .unwrap()
        .to_rust_string()
        .unwrap()
}

#[test]
fn raw_ident_fields_use_unraw_keys() {
    let rt = Runtime::new().unwrap();
    let val = RawFields {
        r#type: 1.0,
        r#async: true,
    }
    .into_js(&rt)
    .unwrap();
    assert_eq!(js_keys(&rt, val), "type,async");

    let from = rt.eval("({type: 2, async: false})").unwrap();
    assert_eq!(
        RawFields::from_js(&rt, &from).unwrap(),
        RawFields {
            r#type: 2.0,
            r#async: false
        }
    );
}

#[test]
fn raw_ident_variants_use_unraw_names() {
    let rt = Runtime::new().unwrap();
    let unit = RawVariants::r#type.into_js(&rt).unwrap();
    assert_eq!(unit.to_rust_string().unwrap(), "type");

    let val = RawVariants::r#match { r#ref: 1.0 }.into_js(&rt).unwrap();
    rt.global().set("__m", val).unwrap();
    let s = rt
        .eval("JSON.stringify(__m)")
        .unwrap()
        .to_rust_string()
        .unwrap();
    assert_eq!(s, r#"{"match":{"ref":1}}"#);

    let cases = [
        ("'type'", RawVariants::r#type),
        ("({match: {ref: 3}})", RawVariants::r#match { r#ref: 3.0 }),
        ("({async: 4})", RawVariants::r#async(4.0)),
    ];
    for (src, expected) in cases {
        let v = rt.eval(src).unwrap();
        assert_eq!(RawVariants::from_js(&rt, &v).unwrap(), expected, "{src}");
    }
}

// Variant fields named like the derive's own locals.
#[derive(IntoJs, FromJs, Debug, PartialEq)]
enum LocalNames {
    V { rt: f64, inner: f64, outer: f64 },
}

#[test]
fn variant_fields_named_like_derive_locals() {
    let rt = Runtime::new().unwrap();
    let val = LocalNames::V {
        rt: 1.0,
        inner: 2.0,
        outer: 3.0,
    }
    .into_js(&rt)
    .unwrap();
    let back = LocalNames::from_js(&rt, &val).unwrap();
    assert_eq!(
        back,
        LocalNames::V {
            rt: 1.0,
            inner: 2.0,
            outer: 3.0
        }
    );
}

// -- #[hermes(...)] attributes (#46) -------------------------------------------

fn json(rt: &Runtime, val: rusty_hermes::Value<'_>) -> String {
    rt.global().set("__json_of", val).unwrap();
    rt.eval("JSON.stringify(__json_of)")
        .unwrap()
        .to_rust_string()
        .unwrap()
}

fn default_port() -> u16 {
    8080
}

#[derive(IntoJs, FromJs, Debug, PartialEq)]
#[hermes(rename_all = "camelCase")]
struct Settings {
    user_name: String,
    #[hermes(rename = "max-retries")]
    max_retries: u32,
    #[hermes(default)]
    verbose: bool,
    #[hermes(default = "default_port")]
    port: u16,
    #[hermes(skip)]
    cache: Vec<u8>,
}

#[test]
fn field_attributes_into_js() {
    let rt = Runtime::new().unwrap();
    let val = Settings {
        user_name: "ann".into(),
        max_retries: 3,
        verbose: true,
        port: 1,
        cache: vec![1, 2],
    }
    .into_js(&rt)
    .unwrap();
    assert_eq!(
        json(&rt, val),
        r#"{"userName":"ann","max-retries":3,"verbose":true,"port":1}"#
    );
}

#[test]
fn field_attributes_from_js() {
    let rt = Runtime::new().unwrap();
    let full = rt
        .eval("({userName: 'bo', 'max-retries': 2, verbose: true, port: 9, cache: [7]})")
        .unwrap();
    assert_eq!(
        Settings::from_js(&rt, &full).unwrap(),
        Settings {
            user_name: "bo".into(),
            max_retries: 2,
            verbose: true,
            port: 9,
            // Skipped fields ignore the JS value.
            cache: vec![],
        }
    );

    // Missing (or undefined) properties take their defaults.
    let sparse = rt
        .eval("({userName: 'cy', 'max-retries': 0, port: undefined})")
        .unwrap();
    assert_eq!(
        Settings::from_js(&rt, &sparse).unwrap(),
        Settings {
            user_name: "cy".into(),
            max_retries: 0,
            verbose: false,
            port: 8080,
            cache: vec![],
        }
    );

    // Fields without a default are still required, under their JS name.
    let old_names = rt.eval("({user_name: 'x', max_retries: 1})").unwrap();
    assert!(Settings::from_js(&rt, &old_names).is_err());

    // A present value of the wrong type is an error, not the default.
    let wrong = rt
        .eval("({userName: 'x', 'max-retries': 1, verbose: 'yes'})")
        .unwrap();
    assert!(matches!(
        Settings::from_js(&rt, &wrong),
        Err(rusty_hermes::Error::TypeError {
            expected: "boolean",
            ..
        })
    ));
}

fn seven() -> u8 {
    7
}

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct SkipWithDefaultPath {
    kept: u8,
    #[hermes(skip, default = "seven")]
    derived: u8,
}

#[test]
fn skip_with_default_path() {
    let rt = Runtime::new().unwrap();
    let val = SkipWithDefaultPath {
        kept: 1,
        derived: 2,
    }
    .into_js(&rt)
    .unwrap();
    assert_eq!(json(&rt, val.duplicate().unwrap()), r#"{"kept":1}"#);
    assert_eq!(
        SkipWithDefaultPath::from_js(&rt, &val).unwrap(),
        SkipWithDefaultPath {
            kept: 1,
            derived: 7
        }
    );
}

#[derive(IntoJs, FromJs, Debug, PartialEq)]
#[hermes(rename_all = "snake_case")]
enum Event {
    KeyDown,
    #[hermes(rename = "click")]
    MouseClick {
        x: f64,
    },
    #[hermes(rename_all = "camelCase")]
    Scroll {
        delta_x: f64,
        #[hermes(rename = "dy")]
        delta_y: f64,
        #[hermes(default)]
        is_inertial: bool,
    },
    TextInput(String),
}

#[test]
fn enum_rename_attributes() {
    let rt = Runtime::new().unwrap();
    let cases = [
        (Event::KeyDown, r#""key_down""#),
        (Event::MouseClick { x: 1.0 }, r#"{"click":{"x":1}}"#),
        (
            Event::Scroll {
                delta_x: 1.0,
                delta_y: 2.0,
                is_inertial: true,
            },
            r#"{"scroll":{"deltaX":1,"dy":2,"isInertial":true}}"#,
        ),
        (Event::TextInput("hi".into()), r#"{"text_input":"hi"}"#),
    ];
    for (event, expected) in cases {
        let val = event.into_js(&rt).unwrap();
        assert_eq!(json(&rt, val), expected);
    }

    let from = [
        ("'key_down'", Event::KeyDown),
        ("({click: {x: 3}})", Event::MouseClick { x: 3.0 }),
        (
            "({scroll: {deltaX: 1, dy: 2}})",
            Event::Scroll {
                delta_x: 1.0,
                delta_y: 2.0,
                is_inertial: false,
            },
        ),
        ("({text_input: 'yo'})", Event::TextInput("yo".into())),
    ];
    for (src, expected) in from {
        let v = rt.eval(src).unwrap();
        assert_eq!(Event::from_js(&rt, &v).unwrap(), expected, "{src}");
    }

    // The Rust names are no longer accepted.
    for src in ["'KeyDown'", "({MouseClick: {x: 3}})"] {
        let v = rt.eval(src).unwrap();
        match Event::from_js(&rt, &v) {
            Err(rusty_hermes::Error::UnknownVariant(name)) => {
                assert!(name == "KeyDown" || name == "MouseClick", "{name}")
            }
            other => panic!("{src}: unexpected {other:?}"),
        }
    }
}

#[test]
fn rename_all_rules() {
    #[derive(IntoJs)]
    #[hermes(rename_all = "PascalCase")]
    struct Pascal {
        some_field: u8,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "SCREAMING_SNAKE_CASE")]
    struct Screaming {
        some_field: u8,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "kebab-case")]
    struct Kebab {
        some_field: u8,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "SCREAMING-KEBAB-CASE")]
    struct ScreamingKebab {
        some_field: u8,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "UPPERCASE")]
    struct Upper {
        some_field: u8,
        r#type: u8,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "lowercase")]
    enum Lower {
        SomeVariant,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "kebab-case")]
    enum KebabEnum {
        SomeVariant,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "camelCase")]
    enum CamelEnum {
        SomeVariant,
    }
    #[derive(IntoJs)]
    #[hermes(rename_all = "SCREAMING_SNAKE_CASE")]
    enum ScreamingEnum {
        SomeVariant,
    }

    let rt = Runtime::new().unwrap();
    let check = |val: rusty_hermes::Value<'_>, expected: &str| {
        assert_eq!(json(&rt, val), expected);
    };
    check(
        Pascal { some_field: 1 }.into_js(&rt).unwrap(),
        r#"{"SomeField":1}"#,
    );
    check(
        Screaming { some_field: 1 }.into_js(&rt).unwrap(),
        r#"{"SOME_FIELD":1}"#,
    );
    check(
        Kebab { some_field: 1 }.into_js(&rt).unwrap(),
        r#"{"some-field":1}"#,
    );
    check(
        ScreamingKebab { some_field: 1 }.into_js(&rt).unwrap(),
        r#"{"SOME-FIELD":1}"#,
    );
    check(
        Upper {
            some_field: 1,
            r#type: 2,
        }
        .into_js(&rt)
        .unwrap(),
        r#"{"SOME_FIELD":1,"TYPE":2}"#,
    );
    check(Lower::SomeVariant.into_js(&rt).unwrap(), r#""somevariant""#);
    check(
        KebabEnum::SomeVariant.into_js(&rt).unwrap(),
        r#""some-variant""#,
    );
    check(
        CamelEnum::SomeVariant.into_js(&rt).unwrap(),
        r#""someVariant""#,
    );
    check(
        ScreamingEnum::SomeVariant.into_js(&rt).unwrap(),
        r#""SOME_VARIANT""#,
    );
}

// -- Enum type errors name only the accepted kinds -----------------------------

#[derive(FromJs, Debug, PartialEq)]
enum OnlyPayloads {
    A(f64),
    B { x: f64 },
}

#[derive(FromJs, Debug, PartialEq)]
enum OnlyUnits {
    A,
}

#[derive(FromJs, Debug)]
enum NoVariants {}

fn type_error<T: std::fmt::Debug>(r: rusty_hermes::Result<T>) -> (&'static str, &'static str) {
    match r {
        Err(rusty_hermes::Error::TypeError { expected, got }) => (expected, got),
        other => panic!("expected a type error, got {other:?}"),
    }
}

#[test]
fn enum_type_errors_name_accepted_kinds() {
    let rt = Runtime::new().unwrap();
    let s = rt.eval("'A'").unwrap();
    let o = rt.eval("({A: 1})").unwrap();
    let n = rt.eval("1").unwrap();

    assert_eq!(
        type_error(OnlyPayloads::from_js(&rt, &s)),
        ("object (enum)", "string")
    );
    assert_eq!(
        OnlyPayloads::from_js(&rt, &o).unwrap(),
        OnlyPayloads::A(1.0)
    );

    assert_eq!(
        type_error(OnlyUnits::from_js(&rt, &o)),
        ("string (enum)", "object")
    );
    assert_eq!(OnlyUnits::from_js(&rt, &s).unwrap(), OnlyUnits::A);

    assert_eq!(
        type_error(Shape::from_js(&rt, &n)),
        ("string or object (enum)", "number")
    );
    assert_eq!(
        type_error(NoVariants::from_js(&rt, &s)),
        ("nothing (enum has no variants)", "string")
    );
}
