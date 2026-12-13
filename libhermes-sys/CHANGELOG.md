## 0.5.1 (2026-12-13)

### Features

#### Add the `static-libstdcxx` feature

Links libstdc++ statically on Linux and other targets that use it, so a binary runs on systems without a matching libstdc++. It works with the prebuilt engines and needs the static libstdc++ archive installed.
