use rusty_hermes_macros::hermes_op;

#[hermes_op]
fn bounded(p: f64) -> f64
where
    f64: Copy,
{
    p
}

fn main() {}
