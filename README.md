# rusty_hermes

> [!WARNING]
> This crate currently supports Linux, macOS, Windows (MSVC) and WebAssembly (`wasm32-wasip3`).

Rust wrapper for the [Hermes](https://hermesengine.dev) JavaScript engine.

[→ Browse Docs](https://rust-hermes.github.io/rusty_hermes/)

## Quick start

```rust
use rusty_hermes::{Runtime, hermes_op};

#[hermes_op]
fn add(a: f64, b: f64) -> f64 { a + b }

let rt = Runtime::new().unwrap();

// Evaluate JavaScript
let val = rt.eval("1 + 2").unwrap();
assert_eq!(val.as_number(), Some(3.0));

// Register a host function and call it from JS
add::register(&rt).unwrap();
let result = rt.eval("add(10, 20)").unwrap();
assert_eq!(result.as_number(), Some(30.0));

// Anything that implements IntoJs can be set on an object
rt.global().set("answer", 42.0).unwrap();
rt.global().set("label", "hello").unwrap();
```

## Ops

`#[hermes_op]` turns a Rust function into a JS host function with automatic
argument and return-value conversion. Arguments can be any `FromJs` type
(numbers, `bool`, `String`, `Option<T>`, `Vec<T>`, maps, sets, derived
types); return values can be any `IntoJs` type or a `Result`. Maps
(`HashMap<String, T>`, `BTreeMap<String, T>`) and derived data-carrying enums
read an object's own enumerable keys, like `Object.keys`; inherited properties
are ignored.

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

// Errors are thrown as real JS exceptions: catchable, with the right class.
let caught = rt.eval("try { divide(1, 0) } catch (e) { e instanceof RangeError }").unwrap();
assert_eq!(caught.as_bool(), Some(true));
```

Note that the attribute replaces the function with an uninhabited type of
the same name (`divide::call`, `divide::register`, ...). The type takes no
space in the value namespace, so the op's name can still be used for local
variables and parameters. Call the op from Rust with `divide::call(..)`;
inside its own body, a recursive op can call itself by name. Raw identifiers
lose their `r#` prefix in JS (`fn r#type` is registered as `type`).
`unsafe`, `const`, `async`, `extern` and type- or const-generic functions are
rejected.

Ops can also work with JavaScript handles. Declare one lifetime parameter for
the runtime and use it in handle arguments (`Value`, `Object`, `Function`,
`Array`, `JsString`, ...) and return values. Two kinds of parameters take no
JavaScript argument and may appear anywhere in the list: `&Runtime` receives
the runtime the op is called on, and `This<T>` the call's `this`, converted to
`T` like any argument (`This<Value<'rt>>` accepts any receiver,
`This<Object<'rt>>` throws a `TypeError` without an object receiver). The op's
`length` counts only the JavaScript arguments.

```rust
use rusty_hermes::{Function, Object, Result, Runtime, This, Value, hermes_op};

#[hermes_op]
fn apply<'rt>(f: Function<'rt>, x: f64) -> Result<Value<'rt>> {
    f.call(&[Value::from_number(f.runtime(), x)])
}

#[hermes_op]
fn point<'rt>(rt: &'rt Runtime, x: f64, y: f64) -> Result<Object<'rt>> {
    let p = Object::new(rt)?;
    p.set("x", x)?;
    p.set("y", y)?;
    Ok(p)
}

#[hermes_op]
fn norm<'rt>(this: This<Object<'rt>>) -> Result<f64> {
    let x = this.get("x")?.as_number().unwrap_or(0.0);
    let y = this.get("y")?.as_number().unwrap_or(0.0);
    Ok(x.hypot(y))
}

let rt = Runtime::new().unwrap();
apply::register(&rt).unwrap();
point::register(&rt).unwrap();
norm::register(&rt).unwrap();
assert_eq!(rt.eval("apply(x => x + 1, 41)").unwrap().as_number(), Some(42.0));
assert_eq!(rt.eval("norm.call(point(3, 4))").unwrap().as_number(), Some(5.0));
assert_eq!(rt.eval("point.length").unwrap().as_number(), Some(2.0));
```

Like closures, an op that returns a handle of another runtime throws an error
instead.

## Closures and host objects

```rust
use std::cell::Cell;
use rusty_hermes::{Function, Runtime, Value};

let rt = Runtime::new().unwrap();
let hits = Cell::new(0);
let f = Function::from_closure(&rt, "hit", 0, move |rt, _this, _args| {
    hits.set(hits.get() + 1);
    Ok(Value::from_number(rt, hits.get() as f64))
}).unwrap();
rt.global().set("hit", f).unwrap();
assert_eq!(rt.eval("hit(); hit()").unwrap().as_number(), Some(2.0));
```

Implement the `HostObject` trait and pass it to `Object::from_host_object` to
back property reads, writes and enumeration with Rust code.

## Property access

`Object::get`, `set`, `has` and `delete` take any `PropertyKey`: a `&str` or
`String`, a `PropNameId`, a `JsString`, a `Symbol`, a `Value` (computed
access, `obj[key]`) or a `u32` index. On hot paths, create a `PropNameId` once
and reuse it, so no JS string is made per access:

```rust
use rusty_hermes::{Object, PropNameId, Runtime};

let rt = Runtime::new().unwrap();
let obj = Object::new(&rt).unwrap();
obj.set("answer", 42).unwrap();
let key = PropNameId::from_utf8(&rt, "answer").unwrap();
assert_eq!(obj.get(&key).unwrap().as_number(), Some(42.0));
obj.set(0, "first").unwrap();
assert!(obj.has("0").unwrap());
```

## Persistent handles, constructors and rejections

Handles borrow the runtime for their lifetime. To keep a value across borrows,
for example a promise's `resolve` function that an event loop calls on a later
turn, move it into a `Persistent` and borrow it back with the runtime:

```rust
use rusty_hermes::{Persistent, Runtime, Value};

let rt = Runtime::new().unwrap();
let kept = Persistent::new(rt.eval("(x) => x + 1").unwrap());
let f = kept.get(&rt).unwrap().into_function().unwrap();
assert_eq!(f.call(&[Value::from_number(&rt, 1.0)]).unwrap().as_number(), Some(2.0));
```

`Function::from_constructor` exposes a closure as a constructor: `new C()`,
`instanceof`, `C.prototype` and `class D extends C` all work, and the closure
sees the new object as `this`. `Runtime::set_promise_rejection_tracker`
reports rejections that no handler catches; the engine's tracker waits for a
handler with the global `setTimeout`, so define timers first.

## Derive macros

Use `#[derive(IntoJs)]` and `#[derive(FromJs)]` for automatic Rust ↔ JS conversion:

```rust
use rusty_hermes::{IntoJs, FromJs, Runtime};

#[derive(IntoJs, FromJs, Debug)]
struct User { name: String, age: i32 }

let rt = Runtime::new().unwrap();

// Rust struct → JS object
let val = rusty_hermes::IntoJs::into_js(User { name: "Alice".into(), age: 30 }, &rt).unwrap();

// JS object → Rust struct
let js_obj = rt.eval("({name: 'Bob', age: 25})").unwrap();
let user: User = rusty_hermes::FromJs::from_js(&rt, &js_obj).unwrap();
```

Named structs map to objects, newtypes to their inner value, tuple structs to
arrays and unit structs to `null`. Enum unit variants map to strings and the
other variants to `{"Variant": payload}`. `#[hermes(...)]` attributes adjust
the mapping (the case rules are serde's):

| Attribute | On | Effect |
|---|---|---|
| `rename_all = "camelCase"` | struct / enum | Renames all fields (struct) or all variants (enum). |
| `rename = "name"` | field / variant | Uses `name` as the JS key or variant name. |
| `rename_all = "..."` | struct variant | Renames the variant's fields. |
| `default` / `default = "path"` | field | `FromJs` uses `Default::default()` / `path()` when the property is missing or `undefined`. |
| `skip` | field | Never converted; `FromJs` fills it with `Default::default()` (or the `default` function). |

```rust
#[derive(IntoJs, FromJs)]
#[hermes(rename_all = "camelCase")]
struct Settings {
    user_name: String,     // "userName"
    #[hermes(default)]
    verbose: bool,         // false when missing
    #[hermes(skip)]
    cache: Vec<u8>,        // not converted
}
```

## Errors

JavaScript exceptions surface as `Error::JsException { message, name, stack }`.
The thrown value itself is available from `Runtime::take_last_exception`.
Engine failures with no thrown value (JSI's `JSINativeException`, such as heap
exhaustion) surface as `Error::Native(message)` instead. A Rust string longer
than the engine's limit (about 2^28 code units) is reported as a `RangeError`
by `JsString::new`, `IntoJs` and the setters that use them, not a panic. A
`stack` carried by an `Error::JsException` (see `Error::with_stack`) becomes
the `stack` property of the error object when it is thrown into JavaScript.
Using a handle or key with a runtime it does not belong to fails with
`Error::WrongRuntime`; rejected arguments (such as a range outside a buffer)
with `Error::InvalidArgument`, failed file or stream writes with `Error::Io`,
and a `#[derive(FromJs)]` enum given an unknown variant name with
`Error::UnknownVariant`. `Error` is `#[non_exhaustive]`. Constructors and
`duplicate()` return `Result` too; they fail only if the engine cannot
allocate the handle.
Errors returned from ops, closures and host objects are thrown into JavaScript
as exceptions of the matching class, so `try`/`catch` and promise rejection
behave as expected. Panics inside host code are caught and thrown as errors,
except on WebAssembly, where Rust does not unwind and a panic aborts the
instance.

## Safety model

- All JS handles carry a `'rt` lifetime tied to their `Runtime`, so they
  cannot outlive it.
- Every handle, including primitives, records its runtime. Using a value with
  a different runtime returns `Error::WrongRuntime` instead of corrupting the
  engine.
- `ArrayBuffer` bytes are copied in and out with `read`, `write` and `to_vec`.
  In-place access is `[Cell<u8>]`, because JavaScript may write to the bytes
  while the runtime runs: safely through a `MutableBuffer`, which keeps the
  memory alive, or through the `unsafe` `ArrayBuffer::data`, which JavaScript
  can invalidate by detaching the buffer.
- Integer conversions are exact. `FromJs` for an integer type fails with a
  `RangeError` unless the number is an integer in range (`i64` and `u64` also
  accept a BigInt that fits), and `IntoJs` for 64-bit integers fails for
  values a JS number cannot represent exactly.
- Closures, host objects and native state are dropped on the runtime's
  thread, never on the garbage collector's, so they need not be `Send`.
- `Runtime` is `!Send + !Sync`. Use `Runtime::interrupt_handle` to stop a
  running script from another thread.

## Memory

Every `Runtime::eval` compiles a new module, and Hermes only frees those
during a JavaScript-heap GC. An eval-per-request loop therefore grows memory
until one happens. Prefer `Runtime::prepare_javascript` for code that runs
repeatedly, cap the heap with `RuntimeConfigBuilder::max_heap_size`, and use
`Runtime::collect_garbage` and `Runtime::heap_info` when you need control.
Exceeding the heap limit is reported as an `Error::Native` whose message
starts with `Out of memory`, and the runtime remains usable afterwards.

## Compiling to bytecode

`compile` turns JavaScript into Hermes bytecode in-process, optimized as
`hermesc -O` by default. It needs no `Runtime`, so it runs on any thread, and
the bytecode keeps the source locations of throw sites.

```rust,no_run
use rusty_hermes::{CompileOptions, Runtime, compile};

let options = CompileOptions::default().es6_block_scoping(true);
let bytecode = match compile("let answer = 6 * 7; answer", "app.js", &options) {
    Ok(bytecode) => bytecode,
    Err(err) => {
        // `app.js:<line>:<column>: error: ...`, one line per error.
        for d in err.errors() {
            eprintln!("{}:{}: {}", d.line, d.column, d.message);
        }
        panic!("{err}");
    }
};

let rt = Runtime::new().unwrap();
let prepared = rt.prepare_javascript_bytes(&bytecode, "app.js").unwrap();
assert_eq!(rt.evaluate_prepared_javascript(&prepared).unwrap().as_number(), Some(42.0));
```

Compile with the language extensions that the runtime enables
(`es6_block_scoping` with `RuntimeConfigBuilder::enable_block_scoping`,
`async_generators` with `enable_async_generators`). Warnings, such as uses of
undefined variables, do not fail the compilation.

## Lean engine

Turn off the default `compiler` feature to link Hermes's lean VM: the engine
without its parser, optimizer and bytecode generator. It runs Hermes
bytecode only and is about half the size of the full engine.

```toml
rusty_hermes = { version = "0.4", default-features = false }
```

Compile your JavaScript ahead of time, with `hermesc` or with `compile` in a
build that has the compiler, and run it with `Runtime::eval_bytes` or
`Runtime::prepare_javascript_bytes`. The APIs that take source (`eval`,
`eval_with_url`, `eval_with_source_map`, `prepare_javascript` and `compile`)
exist only with the `compiler` feature. Source passed to `eval_bytes` is an
error, and so are JavaScript's `eval()` and `Function()`. Everything else
works the same, including `Function::from_constructor` and promise rejection
tracking. The bytecode must come from the same Hermes version as the engine,
so compile it with this crate's version.

Any crate in the dependency graph that leaves the `compiler` feature on
enables it for all of them.

## Crates

- [`rusty_hermes`](./) - High-level, safe Rust bindings.
- [`rusty_hermes_macros`](./rusty_hermes_macros) - Derive macros for `IntoJs`, `FromJs`, and `#[hermes_op]`.
- [`libhermes-sys`](./libhermes-sys) - Low-level C FFI bindings (rusty_v8 style).

## Features

- **Evaluate JavaScript** — eval strings, bytes or bytecode, prepared scripts, and JSON
- **Lean engine** — without the default `compiler` feature, link only the VM, about half the size, to run precompiled bytecode
- **Compile to bytecode in-process** — `rusty_hermes::compile` runs the `hermesc` compiler without a subprocess or a runtime, with errors as values carrying a line and column
- **Type-safe values** — numbers, strings, booleans, objects, arrays, symbols, bigints, arraybuffers, typed arrays
- **Rich type conversions** — `IntoJs`/`FromJs` for all numeric types, `String`, `bool`, `Option<T>`, `Vec<T>`, maps and sets
- **Host functions** — `#[hermes_op]` functions and capturing closures, with errors thrown as JS exceptions
- **Host objects and native state** — JS objects backed by a Rust `HostObject`, and Rust values attached to any JS object
- **Object manipulation** — get/set/has/delete properties, enumeration, instanceof, prototypes
- **Persistent handles** — `Persistent` keeps a value across runtime borrows, for event loops and caches
- **Constructors** — `Function::from_constructor` makes a closure usable with `new`, `instanceof` and `class ... extends`
- **Promise rejection tracking** — `Runtime::set_promise_rejection_tracker` reports unhandled rejections
- **Runtime control** — heap limits, GC and heap statistics, heap snapshots, time limits, cross-thread interrupts
- **Lifetime safety** — all JS values carry a `'rt` lifetime tied to their `Runtime`
- **Derive macros** — `#[derive(IntoJs, FromJs)]` for structs and enums, including generic ones

## Installation

Add to your **Cargo.toml**:

```toml
rusty_hermes = "0.4"
```

From crates.io, the build downloads a prebuilt Hermes engine (about 5 MB)
instead of compiling Hermes, so a new project builds in seconds and needs no
CMake or C++ toolchain beyond the usual linker, only `curl` and `tar`.
Downloads are checked against SHA-256 checksums published with the crate and
cached in `~/.cache/rusty_hermes` (`~/Library/Caches/rusty_hermes` on macOS,
`%LOCALAPPDATA%\rusty_hermes` on Windows), so every project shares one copy.

Prebuilt engines exist for `x86_64`/`aarch64` Linux (glibc), Apple silicon
macOS, `x86_64` Windows (MSVC) and `wasm32-wasip3`, with the default features
and without the `compiler` feature (the lean engine).
Other targets (Intel macOS among them), the `memory-instrumentation`, `intl`
and `hermes-debug` features, and Windows builds with a static C runtime
(`+crt-static`) need Hermes built from source, through the git dependency
below.

| Variable | Effect |
| --- | --- |
| `RUSTY_HERMES_FROM_SOURCE=1` / `0` | Build Hermes from source, or use a prebuilt engine even in a git checkout |
| `RUSTY_HERMES_ARCHIVE=<path>` | Use this prebuilt engine file as is, for offline builds |
| `RUSTY_HERMES_MIRROR=<url>` | Download from a mirror of the GitHub releases instead (`<url>/libhermes-sys/v<version>/<file>`) |
| `RUSTY_HERMES_CACHE_DIR=<dir>` | Cache downloads here |

For a self-contained Linux binary, enable the `static-libstdcxx` feature to
link libstdc++ statically; the binary then depends only on libc, libm and
libgcc_s. It works with the prebuilt engines. It needs the static libstdc++
archive (in `libstdc++-<version>-dev` on Debian/Ubuntu, `libstdc++-static` on
Fedora) and a C++ compiler to locate it. Avoid it if the same process also
loads other C++ libraries that share standard library types with Hermes
across their APIs. On macOS, Windows and WebAssembly it does nothing.

### Building from source

A git dependency, or a checkout of this repository, builds Hermes from source
by default, because a prebuilt engine is made for a released version and may
not match unreleased changes:

```toml
rusty_hermes = { git = "https://github.com/rust-hermes/rusty_hermes", branch = "main" }
```

Install the build dependencies first:

**Ubuntu**

```
apt install cmake git ninja-build python zip libreadline-dev
```

**Arch**

```
pacman -S cmake git ninja python zip readline
```

**macOS via Homebrew**

```
brew install cmake git ninja
```

**Windows**

Install the Visual Studio Build Tools with the "Desktop development with C++"
workload, then:

```
winget install Kitware.CMake Ninja-build.Ninja Git.Git
```

The engine is built on first build (this takes a while) and is always built
optimized, even in `cargo build` debug profiles. Set `HERMES_DEBUG=1` or
enable the `hermes-debug` feature for a Debug engine with assertions. The `intl` feature enables ECMA-402 `Intl` on Apple
platforms, which are the only ones Hermes ships a native Intl backend for.

## WebAssembly

The crate builds for `wasm32-wasip3` and runs under [wasmtime](https://wasmtime.dev)
51 or later, and the target needs Rust 1.100 or later. Building the engine
from source needs [wasi-sdk](https://github.com/WebAssembly/wasi-sdk) 34 or
later, with `WASI_SDK_PATH` pointing at it; the prebuilt engine includes the
C++ runtime it needs, so it does not:

```
rustup target add wasm32-wasip3
WASI_SDK_PATH=/opt/wasi-sdk cargo test --target wasm32-wasip3
```

The engine is built twice: `hermesc` and `shermes` for the host, which compile
Hermes's internal JavaScript, then the interpreter for WebAssembly. JavaScript
exceptions cross the JSI layer as C++ exceptions, so the build uses the
WebAssembly exception-handling proposal, which wasmtime enables by default.
The repository's `.cargo/config.toml` runs tests through `wasmtime`.

Differences from native: there is a single thread, so
`Runtime::watch_time_limit` checks its deadline cooperatively while JavaScript
runs and an `InterruptHandle` can only be triggered from that thread; there is
no JIT, no `Intl` and no sampling profiler; and the heap lives in linear
memory, so
`RuntimeConfigBuilder::max_heap_size` is the cap that matters.

## Examples

Run the examples with:

```
cargo run --example hello
cargo run --example host_functions
cargo run --example host_objects
cargo run --example objects_and_arrays
cargo run --example advanced
cargo run --example derive
cargo run --example prototypes
```
