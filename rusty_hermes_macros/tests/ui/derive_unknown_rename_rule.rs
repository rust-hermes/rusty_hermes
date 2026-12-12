use rusty_hermes_macros::IntoJs;

#[derive(IntoJs)]
#[hermes(rename_all = "camel_case")]
struct S {
    a: f64,
}

fn main() {}
