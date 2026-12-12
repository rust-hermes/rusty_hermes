use rusty_hermes_macros::IntoJs;

#[derive(IntoJs)]
enum E {
    #[hermes(rename_all = "camelCase")]
    A(f64),
}

fn main() {}
