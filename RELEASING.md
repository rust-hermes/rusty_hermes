# Releasing

Releases are made with [release-plz](https://release-plz.dev). Every push to
`main` updates a release PR (branch `release-plz-*`) that bumps the versions
of the crates that changed and updates their `CHANGELOG.md`, worked out from
the [Conventional Commits](CONTRIBUTING.md#commit-messages) merged since the
last release. **Merging the release PR is the release.** Its workflow,
[Release](.github/workflows/release.yml), then:

1. **Builds the prebuilt engines**, when `libhermes-sys` has a version with no
   GitHub release yet. The [Prebuilt engines](.github/workflows/prebuilt.yml)
   workflow builds an engine for every target and feature set from the merged
   commit, runs the test suite against each packed engine and once more
   through the download path, then publishes them with a `SHA256SUMS` file as
   the release `libhermes-sys-v<version>`, tagging that commit.
2. **Publishes the crates.** It appends that `SHA256SUMS` to
   `libhermes-sys/prebuilt.sha256`, which the repository keeps as a bare
   header, and runs release-plz, which publishes `libhermes-sys`,
   `rusty_hermes_macros` and `rusty_hermes` to crates.io in dependency order
   and tags and releases the last two. `cargo publish` verifies
   `libhermes-sys` by building it, which downloads and checks the engine.

If a step fails, re-run the failed jobs of the Release run. Engines are not
rebuilt once their release exists; to rebuild them, delete the release and
its tag first.

To review the release PR, check the version bumps and edit the changelogs if
needed; release-plz keeps hand edits until the next push to `main` regenerates
the PR.

## Setup

These are one-time settings, made by a repository admin:

- **Settings → Actions → General:** enable *Allow GitHub Actions to create and
  approve pull requests*, so release-plz can open the release PR.
- **Settings → General → Pull Requests:** allow squash merging with the
  *pull request title* as the default commit message, which is what
  release-plz reads.
- **Secret `CARGO_REGISTRY_TOKEN`:** a crates.io API token that can publish
  `libhermes-sys`, `rusty_hermes_macros` and `rusty_hermes`. Once all three
  are published, crates.io [trusted publishing](https://crates.io/docs/trusted-publishing)
  can replace it: add this repository's `release.yml` as a trusted publisher
  for each crate, give the `release-plz-release` job `id-token: write`, and
  delete the secret.
- **Secret `RELEASE_PLZ_TOKEN`** (optional): a fine-grained personal access
  token with *Contents* and *Pull requests* read and write on this repository.
  Without it, release-plz uses the default token, and GitHub runs no CI on the
  release PR.

## Dry runs

The Prebuilt engines workflow publishes nothing when run by hand (Actions tab,
or `gh workflow run prebuilt.yml`) or on pull requests that change it, the
packaging script or `libhermes-sys/build.rs`. To build an engine locally, run
the build with `RUSTY_HERMES_FROM_SOURCE=1` and `RUSTY_HERMES_PACKAGE_DIR=dist`
and then `ci/package-prebuilt.sh dist`.
