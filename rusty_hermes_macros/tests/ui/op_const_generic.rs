use rusty_hermes_macros::hermes_op;

#[hermes_op]
fn pick<'rt, const N: usize>(a: f64) -> f64 {
    a
}

fn main() {}
