use rusty_hermes::hermes_op;

#[hermes_op]
fn add((a, b): (f64, f64)) -> f64 {
    a + b
}

fn main() {}
