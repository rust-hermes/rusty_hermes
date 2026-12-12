use rusty_hermes_macros::IntoJs;

#[derive(IntoJs)]
struct S {
    #[hermes(skip, rename = "x")]
    a: f64,
}

fn main() {}
