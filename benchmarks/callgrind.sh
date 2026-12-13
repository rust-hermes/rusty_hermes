#!/usr/bin/env bash
# Instructions per operation for each microbenchmark case, on both engines,
# counted with valgrind's callgrind. Unlike wall-clock times these do not
# depend on the machine's load, so small changes show up reliably.
#
#   benchmarks/callgrind.sh [CASE...]
#
# With no cases, runs every case except `eval-small` and `runtime-new`
# (slow under valgrind). Each case runs twice, with N and 3N operations, and
# the difference is divided by 2N, so setup costs cancel out.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
command -v valgrind >/dev/null || { echo "callgrind.sh: valgrind is not installed" >&2; exit 1; }
cargo build -p rusty_hermes_benches --release --bin micro --manifest-path "$root/Cargo.toml" >&2
micro="$root/target/release/micro"

cases=("$@")
if [ ${#cases[@]} -eq 0 ]; then
  mapfile -t cases < <("$micro" --list | awk '{print $1}' | grep -vE '^(eval-small|runtime-new)$')
fi

n=50000
instructions() { # engine case iters
  valgrind --tool=callgrind --callgrind-out-file=/dev/null \
    "$micro" --engine "$1" --case "$2" --iters "$3" --repeats 1 2>&1 >/dev/null |
    awk '/Collected/ {print $4}'
}

echo "| case | jsi (instructions/op) | rust (instructions/op) | difference |"
echo "|---|---:|---:|---:|"
for c in "${cases[@]}"; do
  per_op=()
  for engine in jsi rust; do
    a=$(instructions "$engine" "$c" "$n")
    b=$(instructions "$engine" "$c" $((3 * n)))
    per_op+=($(( (b - a) / (2 * n) )))
  done
  echo "| $c | ${per_op[0]} | ${per_op[1]} | $(( per_op[1] - per_op[0] )) |"
done
