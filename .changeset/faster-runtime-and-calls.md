---
"rusty_hermes": patch
---

# Faster runtime creation and Rust/JavaScript calls

`Runtime::new` no longer compiles JavaScript, which made it about 50% slower than creating a runtime from C++; it now takes about as long. The helper script behind `Function::from_constructor` is compiled on first use instead, and `set_promise_rejection_tracker` needs no JavaScript at all.

Calls between Rust and JavaScript are cheaper: strings convert to `String` without intermediate copies or a UTF-8 validation pass, argument lists fill only the slots they use, and calls that return a value check for a pending error only when the result is `undefined`.
