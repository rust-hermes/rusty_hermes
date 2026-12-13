---
"libhermes-sys": minor
"rusty_hermes": minor
---

Compile JavaScript to Hermes bytecode in-process, without spawning `hermesc`: `rusty_hermes::compile(source, url, &CompileOptions)` returns the bytecode, or a `CompileError` with the line and column of every diagnostic. `CompileOptions` covers optimization (on by default, as `hermesc -O`), ES6 block scoping, async generators, async break checks and an input source map. `libhermes-sys` exposes it as `hermes__CompileJS` and now also links the engine's `compileJS` library.
