---
"libhermes-sys": minor
"rusty_hermes": minor
---

Download prebuilt Hermes engines instead of compiling them. From crates.io, the build now downloads a prebuilt engine for the target (about 5 MB, checked against SHA-256 checksums shipped with the crate and cached per user). A git dependency or a checkout of the repository still builds from source; `RUSTY_HERMES_FROM_SOURCE`, `RUSTY_HERMES_ARCHIVE`, `RUSTY_HERMES_MIRROR` and `RUSTY_HERMES_CACHE_DIR` override the choice.
