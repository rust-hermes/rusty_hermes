//! Closures and host objects — expose Rust state to JavaScript.
//!
//! Run with:
//!   cargo run --example host_objects

use std::cell::RefCell;
use std::collections::HashMap;

use rusty_hermes::{Error, Function, HostObject, Object, PropNameId, Runtime, Value};

/// A key-value store whose properties live in Rust.
struct Store {
    map: RefCell<HashMap<String, f64>>,
}

impl HostObject for Store {
    fn get<'a>(&self, rt: &'a Runtime, name: &PropNameId<'a>) -> rusty_hermes::Result<Value<'a>> {
        let key = name.to_rust_string()?;
        Ok(match self.map.borrow().get(&key) {
            Some(v) => Value::from_number(rt, *v),
            None => Value::undefined(rt),
        })
    }

    fn set<'a>(
        &self,
        _rt: &'a Runtime,
        name: &PropNameId<'a>,
        value: &Value<'a>,
    ) -> rusty_hermes::Result<()> {
        let n = value
            .as_number()
            .ok_or_else(|| Error::js_named("TypeError", "store values must be numbers"))?;
        self.map.borrow_mut().insert(name.to_rust_string()?, n);
        Ok(())
    }

    fn property_names<'a>(&self, rt: &'a Runtime) -> rusty_hermes::Result<Vec<PropNameId<'a>>> {
        Ok(self
            .map
            .borrow()
            .keys()
            .map(|k| PropNameId::from_utf8(rt, k))
            .collect())
    }
}

fn main() {
    let rt = Runtime::new().expect("failed to create Hermes runtime");

    // A closure that captures Rust state.
    let calls = std::rc::Rc::new(RefCell::new(0u32));
    let calls2 = calls.clone();
    let counter = Function::from_closure(&rt, "count", 0, move |rt, _this, _args| {
        *calls2.borrow_mut() += 1;
        Ok(Value::from_number(rt, *calls2.borrow() as f64))
    })
    .unwrap();
    rt.global().set("count", counter).unwrap();
    rt.eval("count(); count(); count()").unwrap();
    println!("closure called {} times", calls.borrow());

    // A host object backed by a Rust HashMap.
    let store = Object::from_host_object(
        &rt,
        Store {
            map: RefCell::new(HashMap::new()),
        },
    )
    .unwrap();
    rt.global().set("store", &store).unwrap();
    rt.eval("store.apples = 3; store.pears = 5").unwrap();
    println!(
        "store keys from JS: {}",
        rt.eval("Object.keys(store).sort().join(', ')")
            .unwrap()
            .to_rust_string()
            .unwrap()
    );
    println!(
        "store.apples + store.pears = {}",
        rt.eval("store.apples + store.pears")
            .unwrap()
            .as_number()
            .unwrap()
    );

    // Errors from Rust are real JS exceptions.
    let msg = rt
        .eval("try { store.bad = 'x' } catch (e) { e.name + ': ' + e.message }")
        .unwrap();
    println!("JS caught: {}", msg.to_rust_string().unwrap());

    // And the Rust side can look at the host object directly.
    let total: f64 = store
        .host_object::<Store>()
        .unwrap()
        .map
        .borrow()
        .values()
        .sum();
    println!("total from Rust: {total}");
}
