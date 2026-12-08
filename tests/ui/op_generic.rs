use rusty_hermes::hermes_op;

#[hermes_op]
fn ident<T>(a: f64) -> f64 {
    a
}

fn main() {}
