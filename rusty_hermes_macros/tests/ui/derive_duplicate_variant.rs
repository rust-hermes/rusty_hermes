use rusty_hermes_macros::FromJs;

#[derive(FromJs)]
#[hermes(rename_all = "lowercase")]
enum E {
    Abc,
    #[hermes(rename = "abc")]
    Other,
}

fn main() {}
