# Releasing

Releases are driven by change files, read by [knope](https://knope.tech).
Each pull request adds a changeset, a file in `.changeset/` naming the crates
it changes, how (`patch`, `minor` or `major`) and a line for the changelog
(see [CONTRIBUTING.md](CONTRIBUTING.md#changesets)). **Merging a pull request
with a changeset releases it**: nothing else needs doing.

`knope.toml` lists the crates, the files holding their versions (their own
`Cargo.toml`, the requirements on them in other manifests, and `Cargo.lock`)
and their changelogs.

## How a release happens

The [Release](.github/workflows/release.yml) workflow runs on every push to
`main`. When the push brings no changesets and every crate's version is
already on crates.io, it stops there. Otherwise it:

1. **Versions.** `knope release` applies the pending change files: bumps the
   versions of the crates they name, writes their `CHANGELOG.md`, and updates
   the requirements on them and `Cargo.lock`.
   The result is committed as `chore: release` and **pushed to `main`**.
2. **Builds the engines**, if `libhermes-sys` has a version that is not on
   crates.io: the [Prebuilt engines](.github/workflows/prebuilt.yml) workflow
   builds an engine for every target from that commit, runs
   the test suite against each packed engine and once more through the
   download path, and hands them over with a `SHA256SUMS` file.
3. **Publishes** each crate whose version is not on crates.io, in dependency
   order: it creates the GitHub release `<crate>/v<version>` with that
   version's changelog section (for `libhermes-sys`, with the engines and
   `SHA256SUMS` attached, after adding the checksums to
   `libhermes-sys/prebuilt.sha256`), then runs `cargo publish`, which for
   `libhermes-sys` verifies the crate by downloading and checking its engine.

Several pull requests merged before a release finishes are released together
by the next run. The `chore: release` commit itself starts no new run.

If a step fails, re-run the failed jobs, or run the workflow by hand on `main`
(`gh workflow run release.yml --ref main`): it skips the changesets already
applied, the crates already published and the releases already made.

To see what a release would do, run `knope release --dry-run` locally.

## Setup

One-time settings, made by a repository admin:

- **Environment `release`** (Settings → Environments): limit its deployment
  branches to `main`. The publishing job runs in it.
- **`main` must accept pushes from GitHub Actions**, since the release
  commit is pushed there. If `main` has branch protection or a ruleset, allow
  GitHub Actions to bypass it.
- **crates.io trusted publishing** (done): `libhermes-sys`,
  `rusty_hermes_macros` and `rusty_hermes` trust the workflow `release.yml`
  in the environment `release` of this repository, so no crates.io token is
  stored.
- **Label `no changeset`**, for pull requests that change nothing users see.

## Dry runs

The Prebuilt engines workflow publishes nothing; run it by hand (Actions tab,
or `gh workflow run prebuilt.yml`) or let it run on pull requests that change
it, the packaging script or `libhermes-sys/build.rs`. To build an engine
locally, run the build with `RUSTY_HERMES_FROM_SOURCE=1` and
`RUSTY_HERMES_PACKAGE_DIR=dist` and then `ci/package-prebuilt.sh dist`.
