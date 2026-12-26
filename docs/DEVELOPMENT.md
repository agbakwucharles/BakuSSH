# Development

## Set up

You need [Rust](https://rustup.rs) 1.89 or later, Node.js 22 or later and Yarn 1 (`corepack enable`), plus:

| System | Packages |
| --- | --- |
| Ubuntu, Debian | `sudo apt install build-essential curl file pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libdbus-1-dev xdg-utils` |
| Fedora | `sudo dnf install @development-tools webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel libxdo-devel dbus-devel rpm-build` |
| macOS | `xcode-select --install` |
| Windows | Visual Studio Build Tools with "Desktop development with C++", and WebView2 |

```sh
yarn install --frozen-lockfile
yarn tauri dev      # run the app, with live reload of the interface
yarn tauri build    # build installers for this system
```

A development build uses the same data folder as an installed one. To keep them apart on Linux and macOS, start it with another home folder: `HOME=/tmp/bakussh-home yarn tauri dev`.

## Test

```sh
yarn typecheck && yarn lint && yarn test
cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- `src/test` tests the interface with a stand-in for the backend. `contract.test.ts` compares every command and argument in `src/lib/ipc.ts` with the Rust code.
- Unit tests sit next to the Rust code they test.
- `src-tauri/tests` runs against a real SSH server. By default each test starts its own OpenSSH server on a random local port, with throwaway keys, in a temporary folder. That needs `sshd` and `ssh-keygen`, so it works on Linux and macOS.

### Test against a Linux distribution

The same tests can use a container. This needs Docker or Podman:

```sh
tests/containers/run.sh debian:12
tests/containers/run.sh fedora:42
tests/containers/run.sh rockylinux/rockylinux:9
```

The script builds a small SSH server image, runs the tests against it and removes the container. To use another disposable server, set `BAKUSSH_TEST_HOST`, `BAKUSSH_TEST_PORT`, `BAKUSSH_TEST_USER` and `BAKUSSH_TEST_KEY`. **The tests create and delete files and start processes there, so never use a real server.**

## Add a backend command

1. Write it in `src-tauri/src/commands.rs` and register it in `src-tauri/src/app.rs`.
2. Add it to `src/lib/ipc.ts`, with its types in `src/lib/types.ts`.
3. Run `yarn test`. The contract test fails if the two sides differ.

Change the database by adding a migration to the end of the list in `src-tauri/src/db.rs`. Never edit one that has been released.
