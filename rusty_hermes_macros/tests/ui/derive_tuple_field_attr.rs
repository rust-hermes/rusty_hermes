use rusty_hermes_macros::FromJs;

#[derive(FromJs)]
struct S(#[hermes(default)] f64, f64);

fn main() {}
