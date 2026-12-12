use rusty_hermes_macros::hermes_op;

#[hermes_op]
unsafe fn danger(p: f64) -> f64 {
    p
}

fn main() {}
