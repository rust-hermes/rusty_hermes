use rusty_hermes_macros::FromJs;

#[derive(FromJs)]
struct S {
    #[hermes(default = "not a path")]
    a: f64,
}

fn main() {}
