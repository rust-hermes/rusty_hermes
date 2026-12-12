use rusty_hermes_macros::hermes_op;

#[hermes_op]
extern "C" fn ffi(p: f64) -> f64 {
    p
}

fn main() {}
