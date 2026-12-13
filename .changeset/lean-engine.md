---
"libhermes-sys": minor
"rusty_hermes": minor
---

Add a lean engine: a new `compiler` feature, on by default, links the full engine. Built with `default-features = false`, the crates link Hermes's lean VM instead, which runs Hermes bytecode only and has no parser, optimizer or bytecode generator. `Runtime::eval`, `eval_with_url`, `eval_with_source_map`, `prepare_javascript` and `compile` need the `compiler` feature; `eval_bytes` and `prepare_javascript_bytes` run bytecode on both engines. Prebuilt lean engines are published next to the full ones (`libhermes-<version>-<target>-lean.tar.gz`). The crate's own JavaScript helpers now ship as precompiled bytecode, so runtimes no longer compile them on creation.
