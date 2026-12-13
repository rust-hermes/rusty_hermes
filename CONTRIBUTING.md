# Contributing

## Changesets

Every pull request that changes something users see adds a changeset: a short
Markdown file in `.changeset/` that says which crates change, how, and what to
put in their changelogs. Create one with [knope](https://knope.tech)
(`cargo install knope`):

```bash
knope document-change
```

or write it by hand, under any file name:

```markdown
---
"libhermes-sys": minor
"rusty_hermes": patch
---

Expose heap sampling on `Runtime`.
```

- **Crates:** `libhermes-sys`, `rusty_hermes_macros`, `rusty_hermes`. List
  each crate that should get a new release. A crate that only depends on a
  bumped one is not bumped on its own: list it too if its users should get
  the new version.
- **Bump:** `patch` for fixes, `minor` for new features, `major` for breaking
  changes. While a crate is 0.x, Cargo treats a `minor` bump as breaking, so
  use `minor` for breaking changes and `patch` for everything else.
- **Text:** one or a few sentences for users, written as a changelog entry.

A pull request that changes nothing users see (CI, tests, internal docs) gets
the `no changeset` label instead. The *Changeset* check enforces this. Don't
bump versions by hand:
the [release](RELEASING.md) does it from the changesets.
