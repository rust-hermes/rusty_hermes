use rusty_hermes_macros::hermes_op;

#[hermes_op]
async fn fetch(a: f64) -> f64 {
    a
}

fn main() {}
