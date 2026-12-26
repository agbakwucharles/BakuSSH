# Contributing

Thank you for helping. Small, focused changes are the easiest to review.

1. For anything larger than a fix, open an issue first so we can agree on the approach.
2. Set up your computer with [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).
3. Make the change, with a test that fails without it.
4. Run the checks below, then open a pull request that says what changed and how you tested it.

```sh
yarn typecheck && yarn lint && yarn test
cd src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

## Rules for this project

- **Never weaken security for convenience.** No skipped host key checks, stored sudo passwords or silent elevation.
- **Build remote commands with `Cmd`.** Never put a value into a shell string yourself.
- **Confirm anything destructive**, and say exactly what will be affected.
- **Show missing data as unavailable**, never as zero, and never show made-up data.
- **Keep secrets in the backend.** They do not belong in the interface's state, the database or the logs.
- **Tests only use disposable servers.** Never point them at a machine you care about.
- **Add a dependency only when it clearly beats a few lines of code.** Its license must fit [docs/DEPENDENCIES.md](docs/DEPENDENCIES.md).

By contributing you agree that your work is released under the MIT License, and to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
