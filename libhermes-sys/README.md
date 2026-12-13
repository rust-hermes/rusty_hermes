# libhermes-sys

> [!WARNING]
> This crate currently supports Linux, macOS, Windows (MSVC) and WebAssembly (`wasm32-wasip3`).

Low-level Rust FFI bindings for the [Hermes](https://hermesengine.dev) JavaScript engine.

Provides flat `extern "C"` functions wrapping the Hermes JSI C++ API (rusty_v8 style). Pointer types (String, Object, Array, etc.) are represented as opaque `*mut c_void` handles that must be explicitly released.

For a safe, high-level API, see [`rusty_hermes`](../).

## Example

```rust
use libhermes_sys::*;

unsafe {
    let rt = hermes__Runtime__New();

    let script = b"1 + 2";
    let url = b"test.js";

    let result = hermes__Runtime__EvaluateJavaScript(
        rt,
        script.as_ptr(),
        script.len(),
        url.as_ptr().cast(),
        url.len(),
    );

    assert_eq!(result.kind, HermesValueKind_Number);
    assert_eq!(result.data.number, 3.0);

    hermes__Runtime__Delete(rt);
}
```

## Error model

No C++ exception ever crosses the boundary. A function that can fail records
the failure on the runtime and returns a sentinel (`undefined`, null, `false`
or `0`). After any fallible call, check `hermes__Runtime__HasPendingError` and
drain the error with `hermes__Runtime__GetAndClearError` (the thrown JS
value), `hermes__Runtime__GetAndClearErrorMessage` and
`hermes__Runtime__GetAndClearErrorStack` (allocated strings, free them with
`hermes__Free`).

Host function and host object callbacks report errors the other way round:
set a pending error with `hermes__Runtime__SetPendingErrorValue` or
`hermes__Runtime__SetPendingErrorMessage` and return `undefined`; the binding
throws it into JavaScript as a real exception.

## API surface

- **Runtime** — create (default/custom config), delete, evaluate JS or bytecode, evaluate with source map, drain microtasks, queue microtask, get global object, parse JSON, description, inspectable, register/unregister for profiling, load segment, reset timezone cache, last thrown exception
- **RuntimeConfig** — engine defaults via `hermes__RuntimeConfig__Default`; eval, Proxy, Intl, generators, block scoping, HermesInternal, max registers, JIT, async generators, bytecode warmup, randomize memory layout, idle-time GC, async break checks, eval optimization and IR verification, native stack gap, sample profiling, IO tracking, VM experiment flags, JIT recompilation, compilation mode, test262 mode, GC heap sizes and name, GC stats, occupancy target, release-unused hint, young/old generation allocation, GC tripwire
- **GC** — collect garbage, heap info, heap snapshot (needs the `memory-instrumentation` feature)
- **Interrupts** — thread-safe interrupt handle, time limits
- **PreparedJavaScript** — prepare, evaluate, delete
- **String / PropNameID** — create from UTF-8/ASCII/String/Symbol, single-pass UTF-8 conversion, equality, unique ID, release
- **Object** — create, get/set/has/delete property (string, PropNameID, and Value keys), property names, type checks, instanceof, external memory pressure, NativeState, HostObject (with guarded accessors), prototypes, unique ID, release
- **Array / ArrayBuffer / TypedArray** — create, size, get/set by index, push, data pointer, detached check, MutableBuffer, Uint8Array views with bounds checks
- **Function** — call (with/without this), call as constructor, create from host function, is host function, release
- **Value / Symbol / BigInt / WeakObject** — release, strict equality, to string, clone, unique ID, BigInt conversions, weak references
- **Compiler** — `hermes__CompileJS` compiles JavaScript to bytecode without a runtime, reporting diagnostics with line and column through a callback; `hermes__CompileOptions__Default`
- **Hermes-specific** — bytecode check/version/sanity/prefetch/epilogue, sampling profiler, code coverage profiler, fatal handler
- **Event loop control** — install/clear a control, run or free scheduled tasks

## Layout

The C API is declared in `src/binding.hpp` and implemented by the C++ files
in `src/`, one per area (`runtime.cc`, `values.cc`, `object.cc`, `array.cc`,
`function.cc`, `hermes_api.cc`, `instrumentation.cc`, `event_loop.cc`), on
top of shared internals in `src/binding_internal.hpp` and `src/common.cc`.
`src/lib.rs` mirrors the header by hand; `tests/ffi_mirror.rs` checks that
the two agree (every declaration's name, parameter and return types, the
constants, and the size and field offsets of each struct as the target's C++
compiler sees them), so a change to one without the other fails
`cargo test`.

## Features

- `compiler` (default) — link the full engine. Without it, the lean engine is linked: the VM alone, which runs bytecode only; `hermes__CompileJS` then fails and evaluating source is an error.
- `hermes-debug` — build the engine as a Debug build with assertions (also `HERMES_DEBUG=1`).
- `intl` — enable ECMA-402 Intl (Apple platforms only).
- `memory-instrumentation` — enable heap snapshots.
- `static-libstdcxx` — link libstdc++ statically (Linux and other targets that use libstdc++).

## Installation

```toml
libhermes-sys = "0.5"
```

From crates.io, the build downloads a prebuilt Hermes engine, checked against
the SHA-256 checksums in `prebuilt.sha256`, instead of compiling Hermes. A git
dependency or a checkout of the repository builds from source instead. See the
[rusty_hermes README](https://github.com/rust-hermes/rusty_hermes#installation)
for the supported targets, the environment variables that choose between the
two (`RUSTY_HERMES_FROM_SOURCE`, `RUSTY_HERMES_ARCHIVE`, `RUSTY_HERMES_MIRROR`,
`RUSTY_HERMES_CACHE_DIR`) and the dependencies of a source build:

```toml
libhermes-sys = { git = "https://github.com/rust-hermes/rusty_hermes", branch = "main" }
```
