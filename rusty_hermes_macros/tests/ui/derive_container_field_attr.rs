use rusty_hermes_macros::FromJs;

#[derive(FromJs)]
#[hermes(default)]
struct S {
    a: f64,
}

fn main() {}
