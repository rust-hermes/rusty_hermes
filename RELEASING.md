# Releasing

`libhermes-sys` is published with prebuilt Hermes engines, which its build
script downloads from the GitHub release `libhermes-sys/v<version>` and checks
against `libhermes-sys/prebuilt.sha256`. The engines must therefore exist,
and their checksums be committed, before the crate is published.

1. **Bump the version** of `libhermes-sys` in `libhermes-sys/Cargo.toml`, and
   the `libhermes-sys` dependency in the root `Cargo.toml`. Merge to `main`.

2. **Build and publish the engines.** In the Actions tab, run the
   [Prebuilt engines](.github/workflows/prebuilt.yml) workflow on `main` with
   **publish** checked (or `gh workflow run prebuilt.yml --ref main -f publish=true`).
   It builds an engine for every target and feature set, runs the test suite
   against each packed engine and once more through the download path, then
   tags the commit it ran on `libhermes-sys/v<version>` and publishes the
   engines with a `SHA256SUMS` file as that release. It refuses to run from
   another branch and fails if the release already exists.

3. **Commit the checksums.** Replace the entries in
   `libhermes-sys/prebuilt.sha256` (keep the comment header) with the
   release's `SHA256SUMS`, and merge to `main`.

4. **Publish**, `libhermes-sys` first, from a commit where `libhermes-sys`
   differs from the tag only in `prebuilt.sha256`: the engines were built
   from the tag, and the published bindings must match them.

   ```bash
   cargo publish -p libhermes-sys
   cargo publish -p rusty_hermes_macros   # if it changed
   cargo publish -p rusty_hermes
   ```

   `cargo publish` verifies the package by building it, which downloads and
   checks the engine for the host, so it fails if step 2 or 3 went wrong.

To try the workflow without publishing anything, run it with **publish**
unchecked; it also runs as a dry run on pull requests that change it, the
packaging script or `libhermes-sys/build.rs`.
