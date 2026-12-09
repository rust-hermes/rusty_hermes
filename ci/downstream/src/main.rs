use rusty_hermes::{FromJs, IntoJs, Runtime, hermes_op};

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(IntoJs, FromJs, Debug, PartialEq)]
struct Tagged<T> {
    inner: T,
    tag: String,
}

#[hermes_op]
fn shift(p: Point, dx: f64) -> Point {
    Point {
        x: p.x + dx,
        y: p.y,
    }
}

fn main() {
    let rt = Runtime::new().unwrap();
    shift::register(&rt).unwrap();
    let moved = rt.eval("shift({x: 1, y: 2}, 10)").unwrap();
    let p: Point = rusty_hermes::FromJs::from_js(&rt, &moved).unwrap();
    assert_eq!(p, Point { x: 11.0, y: 2.0 });

    let t = Tagged {
        inner: vec![1.0, 2.0],
        tag: "t".to_string(),
    };
    let v = rusty_hermes::IntoJs::into_js(t, &rt).unwrap();
    let back: Tagged<Vec<f64>> = rusty_hermes::FromJs::from_js(&rt, &v).unwrap();
    assert_eq!(back.inner, vec![1.0, 2.0]);
    println!("downstream smoke test OK");
}
