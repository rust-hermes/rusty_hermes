# Contributing

## Commit messages

Pull requests are squash-merged, and the PR title becomes the commit message
on `main`. Titles follow [Conventional Commits](https://www.conventionalcommits.org),
which [release-plz](RELEASING.md) reads to pick the next versions and write the
changelogs; the *PR title* check enforces it:

```
type(scope)!: summary
```

- **type:** `feat` (new API or behaviour), `fix` (bug fix), `perf`,
  `refactor`, `docs`, `test`, `build`, `ci`, `chore`, `revert` or `style`.
- **scope** (optional): the area, such as `sys`, `macros`, `wasm` or `prebuilt`.
- **`!`** marks a breaking change. While the crates are 0.x, a breaking change
  bumps the minor version and anything else the patch version.

For example: `feat(sys): expose heap sampling`, `fix: keep the runtime alive
in host functions`, `feat!: make Value::as_number return Option`.
