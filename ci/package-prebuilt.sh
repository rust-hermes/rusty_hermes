#!/usr/bin/env bash
# Packs the engines that build.rs copied into DIST (its RUSTY_HERMES_PACKAGE_DIR)
# as prebuilt downloads: strips debug info from each archive, then packs every
# DIST/<name>/ directory into DIST/<name>.tar.gz.
#
# Usage: ci/package-prebuilt.sh DIST
# STRIP overrides the strip command, e.g. STRIP="llvm-strip --strip-debug"
# for WebAssembly archives.
set -euo pipefail

dist=$1
if [[ -z ${STRIP:-} ]]; then
  if [[ $(uname) == Darwin ]]; then
    STRIP="strip -S"
  else
    STRIP="strip --strip-debug"
  fi
fi

shopt -s nullglob
dirs=("$dist"/*/)
if (( ${#dirs[@]} == 0 )); then
  echo "no engines in $dist; was RUSTY_HERMES_PACKAGE_DIR set for the build?" >&2
  exit 1
fi
for dir in "${dirs[@]}"; do
  name=$(basename "$dir")
  # MSVC archives (<name>.lib) are built without debug information for
  # packaging, and are not stripped: llvm-strip is not reliable on them.
  for archive in "$dir"*.a; do
    $STRIP "$archive"
    # Rebuild the symbol index, which the linker needs.
    if [[ $(uname) == Darwin ]]; then ranlib "$archive"; fi
  done
  tar -czf "$dist/$name.tar.gz" -C "$dir" .
  rm -rf "$dir"
  ls -l "$dist/$name.tar.gz"
done
