use rusty_hermes_macros::hermes_op;

#[hermes_op]
const fn konst(p: f64) -> f64 {
    p
}

fn main() {}
