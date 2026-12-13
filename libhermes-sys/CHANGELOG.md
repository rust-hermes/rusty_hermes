## 0.5.3 (2026-12-13)

### Fixes

- `hermes__Function__Call` converts the call's result without moving it through a temporary first.

## 0.5.2 (2026-12-13)

### Features

- Compile JavaScript to Hermes bytecode in-process, without spawning `hermesc`: `rusty_hermes::compile(source, url, &CompileOptions)` returns the bytecode, or a `CompileError` with the line and column of every diagnostic. `CompileOptions` covers optimization (on by default, as `hermesc -O`), ES6 block scoping, async generators, async break checks and an input source map. `libhermes-sys` exposes it as `hermes__CompileJS` and now also links the engine's `compileJS` library.

## 0.5.1 (2026-12-13)

### Features

#### Add the `static-libstdcxx` feature

Links libstdc++ statically on Linux and other targets that use it, so a binary runs on systems without a matching libstdc++. It works with the prebuilt engines and needs the static libstdc++ archive installed.
