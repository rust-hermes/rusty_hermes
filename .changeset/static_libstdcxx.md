---
libhermes-sys: minor
rusty_hermes: minor
---

# Add the `static-libstdcxx` feature

Links libstdc++ statically on Linux and other targets that use it, so a binary runs on systems without a matching libstdc++. It works with the prebuilt engines and needs the static libstdc++ archive installed.
