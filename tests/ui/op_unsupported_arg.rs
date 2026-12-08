use rusty_hermes::hermes_op;

struct NotJs;

#[hermes_op]
fn take(_a: NotJs) {}

fn main() {}
