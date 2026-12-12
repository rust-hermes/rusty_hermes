use rusty_hermes_macros::FromJs;

#[derive(FromJs)]
struct S {
    #[hermes(rename = "x")]
    #[hermes(rename = "y")]
    a: f64,
}

fn main() {}
