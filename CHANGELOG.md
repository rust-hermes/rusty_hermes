## 0.4.4 (2026-12-13)

### Features

- Add a lean engine: a new `compiler` feature, on by default, links the full engine. Built with `default-features = false`, the crates link Hermes's lean VM instead, which runs Hermes bytecode only and has no parser, optimizer or bytecode generator. `Runtime::eval`, `eval_with_url`, `eval_with_source_map`, `prepare_javascript` and `compile` need the `compiler` feature; `eval_bytes` and `prepare_javascript_bytes` run bytecode on both engines. Prebuilt lean engines are published next to the full ones (`libhermes-<version>-<target>-lean.tar.gz`). The crate's own JavaScript helpers now ship as precompiled bytecode, so runtimes no longer compile them on creation.

## 0.4.3 (2026-12-13)

### Fixes

#### Faster runtime creation and Rust/JavaScript calls

`Runtime::new` no longer compiles JavaScript, which made it about 50% slower than creating a runtime from C++; it now takes about as long. The helper script behind `Function::from_constructor` is compiled on first use instead, and `set_promise_rejection_tracker` needs no JavaScript at all.

Calls between Rust and JavaScript are cheaper: strings convert to `String` without intermediate copies or a UTF-8 validation pass, argument lists fill only the slots they use, and calls that return a value check for a pending error only when the result is `undefined`.

## 0.4.2 (2026-12-13)

### Features

- Compile JavaScript to Hermes bytecode in-process, without spawning `hermesc`: `rusty_hermes::compile(source, url, &CompileOptions)` returns the bytecode, or a `CompileError` with the line and column of every diagnostic. `CompileOptions` covers optimization (on by default, as `hermesc -O`), ES6 block scoping, async generators, async break checks and an input source map. `libhermes-sys` exposes it as `hermes__CompileJS` and now also links the engine's `compileJS` library.

## 0.4.1 (2026-12-13)

### Features

#### Add the `static-libstdcxx` feature

Links libstdc++ statically on Linux and other targets that use it, so a binary runs on systems without a matching libstdc++. It works with the prebuilt engines and needs the static libstdc++ archive installed.
