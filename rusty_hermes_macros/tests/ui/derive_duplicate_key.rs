use rusty_hermes_macros::IntoJs;

#[derive(IntoJs)]
struct S {
    a: f64,
    #[hermes(rename = "a")]
    b: f64,
}

fn main() {}
