# rusty_hermes_macros

Procedural macros for [`rusty_hermes`](https://github.com/rust-hermes/rusty_hermes),
the Rust wrapper for the [Hermes](https://hermesengine.dev) JavaScript engine:

- `#[derive(IntoJs)]` and `#[derive(FromJs)]` convert Rust structs and enums
  to and from JavaScript values.
- `#[hermes_op]` turns a Rust function into a JavaScript host function, with
  automatic argument and return-value conversion.

The generated code refers to `rusty_hermes`, which re-exports all three
macros. Depend on `rusty_hermes` and import them from there rather than
adding this crate yourself:

```toml
[dependencies]
rusty_hermes = "0.4"
```

```rust
use rusty_hermes::{FromJs, IntoJs, hermes_op};
```

## Derive macros

```rust
use rusty_hermes::{FromJs, IntoJs, Runtime};

#[derive(IntoJs, FromJs, Debug)]
struct User { name: String, age: i32 }

let rt = Runtime::new().unwrap();

// Rust struct → JS object
let val = IntoJs::into_js(User { name: "Alice".into(), age: 30 }, &rt).unwrap();

// JS object → Rust struct
let js_obj = rt.eval("({name: 'Bob', age: 25})").unwrap();
let user: User = FromJs::from_js(&rt, &js_obj).unwrap();
```

| Rust | JavaScript |
|---|---|
| Named struct | Object, keyed by field name |
| Newtype struct | The inner value |
| Tuple struct | Array |
| Unit struct | `null` (`FromJs` accepts any value) |
| Enum unit variant | String: `"Variant"` |
| Enum struct, tuple or newtype variant | `{"Variant": payload}` (an object with exactly one own enumerable key) |

Raw identifiers lose their `r#` prefix: a field `r#type` is the JS key
`"type"`. Generic types are supported.

### Attributes

Both derives read the same `#[hermes(...)]` attributes:

| Attribute | On | Effect |
|---|---|---|
| `rename_all = "rule"` | struct | Renames every field. |
| `rename_all = "rule"` | enum | Renames every variant (not their fields). |
| `rename = "name"` | variant | The variant's JS name. |
| `rename_all = "rule"` | struct variant | Renames the variant's fields. |
| `rename = "name"` | named field | The field's JS key. |
| `default` | named field | `FromJs`: a missing (`undefined`) property becomes `Default::default()`. |
| `default = "path"` | named field | Same, calling the function `path()` instead. |
| `skip` | named field | Never converted: `IntoJs` leaves it out and `FromJs` fills it with `Default::default()` (or the `default = "path"` function). |

The rules are those of serde: `lowercase`, `UPPERCASE`, `PascalCase`,
`camelCase`, `snake_case`, `SCREAMING_SNAKE_CASE`, `kebab-case` and
`SCREAMING-KEBAB-CASE`. An explicit `rename` wins over `rename_all`. Two
fields (or variants) with the same JS name, `skip` together with `rename`,
and field attributes on tuple fields are compile errors.

```rust
#[derive(IntoJs, FromJs)]
#[hermes(rename_all = "camelCase")]
struct Settings {
    user_name: String,              // "userName"
    #[hermes(rename = "max-retries")]
    max_retries: u32,               // "max-retries"
    #[hermes(default)]
    verbose: bool,                  // false when missing
    #[hermes(default = "default_port")]
    port: u16,                      // default_port() when missing
    #[hermes(skip)]
    cache: Vec<u8>,                 // never converted
}
```

## `#[hermes_op]`

```rust
use rusty_hermes::{Error, Runtime, hermes_op};

#[hermes_op]
fn divide(a: f64, b: f64) -> Result<f64, Error> {
    if b == 0.0 { Err(Error::js_named("RangeError", "division by zero")) } else { Ok(a / b) }
}

let rt = Runtime::new().unwrap();
divide::register(&rt).unwrap();              // as a global
divide::register_on(&rt.global()).unwrap();  // or on any object
let f = divide::create(&rt).unwrap();        // or as a Function value
assert_eq!(divide::call(6.0, 3.0).unwrap(), 2.0); // the Rust implementation
```

The attribute replaces the function with an uninhabited type of the same name
that exposes `NAME`, `register`, `register_on`, `create` and `call`. The type
does not occupy the value namespace, so the op's name stays usable for local
variables and parameters. Inside its own body, a recursive op can call itself
by name.

- Arguments must implement `FromJs` and the return type `IntoJs`.
- A `Result<T, E>` return (with `E: Into<rusty_hermes::Error>`) throws its
  error into JavaScript as an exception.
- The JS name is the function name without any `r#` prefix; override it with
  `#[hermes_op(name = "customName")]`.
- `async`, `const`, `unsafe`, `extern`, type- or const-generic functions and
  `where` clauses are rejected.

### Handles, the runtime and `this`

An op may declare one lifetime parameter, the lifetime of the runtime it is
called on, and use it in handle arguments and return values (`Value<'rt>`,
`Object<'rt>`, `Function<'rt>`, ...). Two kinds of parameters take no
JavaScript argument and may appear anywhere in the list:

- `&Runtime`: the runtime the op is called on.
- `This<T>`: the call's `this`, converted with `FromJs`.

```rust
use rusty_hermes::{Object, Result, Runtime, This, Value, hermes_op};

#[hermes_op]
fn set_on_this<'rt>(rt: &'rt Runtime, this: This<Object<'rt>>, key: String, v: Value<'rt>)
    -> Result<Object<'rt>>
{
    this.set(key.as_str(), v)?;
    Ok(this.into_inner())
}
```

The created function's `length` counts only the JavaScript arguments (2
above).

See the [`rusty_hermes` README](https://github.com/rust-hermes/rusty_hermes#readme)
and the [API docs](https://rust-hermes.github.io/rusty_hermes/) for more.

## License

MIT
