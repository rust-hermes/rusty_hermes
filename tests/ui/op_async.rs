use rusty_hermes::hermes_op;

#[hermes_op]
async fn fetch(a: f64) -> f64 {
    a
}

fn main() {}
