use rusty_hermes_macros::FromJs;

#[derive(FromJs)]
struct S {
    #[hermes(flatten)]
    a: f64,
}

fn main() {}
