# Contributing

## Changesets

Every pull request that changes something users see adds a changeset: a short
Markdown file in `.changeset/` that says which crates change, how, and what to
put in their changelogs. Create one with:

```bash
pnpm install
pnpm changeset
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
  only the crates whose code changed; a crate that depends on a bumped one is
  bumped too when the release is made.
- **Bump:** `patch` for fixes, `minor` for new features, `major` for breaking
  changes. While a crate is 0.x, Cargo treats a `minor` bump as breaking, so
  use `minor` for breaking changes and `patch` for everything else.
- **Text:** one or a few sentences for users, written as a changelog entry.

A pull request that changes nothing users see (CI, tests, internal docs) gets
the `no changeset` label instead. The *Changeset* check enforces this, and
that the Cargo and `package.json` versions agree. Don't bump versions by hand:
the [release](RELEASING.md) does it from the changesets.
