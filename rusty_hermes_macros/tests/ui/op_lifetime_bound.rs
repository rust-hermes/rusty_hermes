use rusty_hermes_macros::hermes_op;

#[hermes_op]
fn pick<'a: 'static>(a: f64) -> f64 {
    a
}

fn main() {}
