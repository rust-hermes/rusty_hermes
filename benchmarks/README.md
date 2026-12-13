# Benchmarks

Compares rusty_hermes with Hermes used without it, on the same engine build:

* **jsi**: Hermes used directly from C++ through JSI, the way a C++ embedder
  would (`cpp/jsi_bench.cpp`). The build script compiles it against the Hermes
  build that `libhermes-sys` produces, with the same settings, so the two
  engines differ only in the layer on top.
* **cli**: the stock `hermes` command-line tool, built in that same CMake tree
  (Octane only).

Always build in release mode. The engine is optimized in every profile, but
the wrapper, the C++ harness and the benchmark code are not in debug builds.

## Microbenchmarks

The cost of crossing between the host and JavaScript: calling host functions
from JS, calling JS from the host, property access, strings, `eval`, and
creating a runtime.

```bash
cargo run -p rusty_hermes_benches --release --bin micro
```

Prints a markdown table with the median time per operation on each engine
(5 measurements each, engines alternating). Options: `--repeats N`,
`--scale F` (multiply every case's operation count), `--case NAME` (repeat
for several; `--list` shows the names), `--engine jsi|rust`, `--iters N`.

Cases that loop in JavaScript run identical source on both engines; host
functions do the same work on both sides (`add` checks its arguments are
numbers, like a `#[hermes_op]` taking `f64`s).

Wall-clock numbers vary with machine load. Pin to one core for steadier
results, e.g. `taskset -c 2` on Linux.

### Instruction counts

```bash
benchmarks/callgrind.sh            # every case but eval-small and runtime-new
benchmarks/callgrind.sh host-strlen call-js
```

Counts instructions per operation with valgrind's callgrind (Linux). These
do not depend on machine load, so they show changes of a few instructions
reliably, and `callgrind_annotate` on a profile of a single case shows where
they go:

```bash
valgrind --tool=callgrind target/release/micro --engine rust --case host-add-op --iters 200000 --repeats 1
callgrind_annotate callgrind.out.<pid>
```

## Octane

The Octane suite from the Hermes submodule
(`libhermes-sys/hermes/benchmarks/octane`) on six configurations: each of
cli, jsi and rust, running JavaScript source and bytecode precompiled with
`hermesc -O`.

```bash
cargo build -p rusty_hermes_benches --release
cargo run -p rusty_hermes_benches --release --bin octane
```

Builds the `hermes` and `hermesc` tools with CMake first (a minute or two the
first time), then runs every benchmark 3 times per configuration, each run in
a fresh process, and prints the median scores (higher is better) with their
geometric means. Options: `--runs N`, `--bench NAME` (repeat for several),
`--source-only` (only jsi and rust on source, without building the tools).

When comparing, keep in mind that the `hermes` tool compiles source with
optimizations (`-O`) by default, while source evaluated through JSI, as both
rusty_hermes and the C++ harness do, is compiled without them. Compare like
with like: jsi with rust, and bytecode with bytecode. To get the tool's speed
from rusty_hermes, precompile with `hermesc -O -emit-binary` and evaluate the
bytecode with `Runtime::eval_bytes`.

`run_js` evaluates a single file the same way:

```bash
target/release/run_js --engine rust path/to/script.js
target/release/run_js --engine jsi path/to/script.hbc
```
