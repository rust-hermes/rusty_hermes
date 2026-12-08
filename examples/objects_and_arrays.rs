//! Working with JS objects and arrays from Rust.
//!
//! Run with:
//!   cargo run --example objects_and_arrays

use rusty_hermes::{Array, JsString, Runtime};

fn main() {
    let rt = Runtime::new().expect("failed to create Hermes runtime");

    // Create an array from Rust and pass it to JS
    let arr = Array::new(&rt, 3).unwrap();
    arr.set(0, 10.0).unwrap();
    arr.set(1, 20.0).unwrap();
    arr.set(2, 30.0).unwrap();

    let global = rt.global();
    global.set("nums", arr).unwrap();

    let sum = rt.eval("nums.reduce((a, b) => a + b, 0)").unwrap();
    println!("sum of [10, 20, 30] = {}", sum.as_number().unwrap());

    // Read object properties from JS
    let obj = rt
        .eval("({name: 'Hermes', version: 1})")
        .unwrap()
        .into_object()
        .unwrap();

    let name: JsString = obj.get("name").unwrap().into_string().unwrap();
    let version = obj.get("version").unwrap().as_number().unwrap();
    println!("engine: {} v{}", name.to_rust_string().unwrap(), version);

    // Get property names
    let names = obj.property_names().unwrap();
    print!("properties:");
    for key in names.to_vec().unwrap() {
        print!(" {}", key.to_rust_string().unwrap());
    }
    println!();
}
