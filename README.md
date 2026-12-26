<p align="center"><img src="src-tauri/icons/128x128@2x.png" width="112" alt="BakuSSH logo"></p>

<h1 align="center">BakuSSH</h1>

<p align="center">A lightweight, open-source SSH client and remote infrastructure manager with interactive terminals, SFTP, server monitoring, and service management.<br>Part of <strong>Baku Tools</strong> by <a href="https://www.techwithbaku.app/">TechWithBaku</a>.</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/agbakwucharles/BakuSSH" alt="License: MIT"></a>
  <a href="https://github.com/agbakwucharles/BakuSSH/actions/workflows/ci.yml"><img src="https://github.com/agbakwucharles/BakuSSH/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <a href="https://github.com/agbakwucharles/BakuSSH/releases"><img src="https://img.shields.io/github/v/release/agbakwucharles/BakuSSH?include_prereleases&label=release" alt="Latest release"></a>
  <a href="#supported-systems"><img src="https://img.shields.io/badge/tested%20on-macOS-informational" alt="Tested platform: macOS"></a>
</p>

![A BakuSSH terminal on a demo server, listing a project folder, its Docker containers and the nginx service](docs/screenshots/terminal.png)


BakuSSH is a desktop app for managing remote servers over SSH: terminals, files, monitoring, services, containers, logs, tunnels and saved commands in one window. It is free software by TechWithBaku, under the [MIT License](LICENSE).

Everything stays on your computer. There is no account, cloud service, telemetry or advertising, and nothing is installed on your servers.

> **Status: 0.1.0, first development version.** It has been run on macOS (Apple silicon). On Linux and Windows, CI builds the code and runs the tests, but nobody has tried the app by hand. See [what is verified](#what-is-verified).

## Features

| Area | What it does |
| --- | --- |
| Connections | Folders, favorites, search, history, quick connect, jump hosts, import from `~/.ssh/config`. Password, private key, passphrase, SSH agent and keyboard-interactive (2FA) login |
| Terminals | Tabs and resizable splits, many shells over one SSH connection, local shells, search, color schemes, reconnect |
| Files | Two panes, any mix of local and remote. Drag and drop, previews, text editor, external editor, permissions, search in subfolders |
| Transfers | Queue with progress, speed and time left. Cancel, retry, resume, conflict choices, history, server to server through your computer |
| Synchronize | Compare first, then copy one way or both ways. Exclusions, checksums, saved profiles. Deleting is off by default and always confirmed |
| Monitoring | CPU, memory, swap, disks, network, load, temperature. Live charts, optional local history, alerts, several servers at once |
| Processes and services | Process list and signals, systemd services with logs, sudo only when you agree |
| Containers and PM2 | Docker and Podman containers, usage, images, volumes, networks and Compose projects. PM2, also when installed with NVM |
| Logs | Journal, files, containers and PM2, live, with filters, pause, copy and save |
| Snippets | Saved commands with variables. Insert in a terminal, or review and run on several servers |
| Tunnels | Local, remote and SOCKS forwarding, bound to your own computer unless you choose otherwise |

## Screenshots

The real interface and backend, connected to two disposable Linux servers. For these pictures the interface ran in a browser through a development bridge, so they have no window frame.

**Live CPU, memory, network and disk usage of a demo server**

![Live CPU, memory, network and disk usage of a demo server](docs/screenshots/server-overview.png)

**Dashboard with the health of two connected demo servers**

![Dashboard with the health of two connected demo servers](docs/screenshots/dashboard.png)

**File explorer with two servers side by side**

![File explorer with two servers side by side](docs/screenshots/file-explorer.png)

**List of systemd services with their state**

![List of systemd services with their state](docs/screenshots/services.png)

**Docker containers of a demo server with image, state and ports**

![Docker containers of a demo server with image, state and ports](docs/screenshots/containers.png)

## Supported systems

| System | State |
| --- | --- |
| macOS, Apple silicon | Run and tested |
| Linux, x86-64 | Set up in CI, [not yet tested as an app](#what-is-verified) |
| Windows 10 and 11, x86-64 | Set up in CI, [not yet tested as an app](#what-is-verified) |

## Technology

| Part | Built with |
| --- | --- |
| Desktop shell | Tauri 2 |
| Backend | Rust, Tokio, russh, SQLite |
| Interface | React 19, TypeScript, Tailwind CSS, Radix UI, xterm.js, Recharts |
| Build and tests | Vite, Vitest, Cargo, Yarn 1 |

## Install

There are no published releases yet. [docs/INSTALL.md](docs/INSTALL.md) explains the packages for each system. To build it yourself:

```sh
yarn install --frozen-lockfile
yarn tauri dev      # run in development
yarn tauri build    # build an installer for this system
```

To run the checks:

```sh
yarn typecheck && yarn lint && yarn test
cd src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

You need Rust 1.89 or later, Node.js 22 or later, Yarn 1 and the system packages in [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Security in short

- An unknown host key is always shown to you first. A changed key is refused.
- Passwords and passphrases are saved only if you choose to, and only in the system credential store.
- sudo passwords are asked for each time and never stored.
- Stopping, deleting and killing always ask for confirmation.

[SECURITY.md](SECURITY.md) has the details and explains how to report a problem.

## What is verified

| Check | Result |
| --- | --- |
| Backend tests against a real OpenSSH server (macOS) | Pass |
| Interface tests, type checks, lint | Pass |
| Main workflows by hand in the app (macOS, Apple silicon) | Connect, terminals, files, transfer, sync, tunnel, live log, reconnect |
| Linux metrics, the systemd service list and the Docker container list | Shown correctly for Ubuntu 24.04 and Debian 12 servers. Actions such as restarting were not tried there |
| Podman and PM2 | Parsers tested with recorded output. Not yet run against real servers |
| Linux and Windows | CI builds the code and runs the tests, on Windows without those that need an SSH server. The app window and installers have not been tried |

## Known limits

- Monitoring needs Linux on the server. Other systems show the values they provide, and the rest as unavailable.
- Only system-level systemd services are listed, not user services.
- Server to server transfers pass through your computer.
- Files cannot be dragged out of BakuSSH to the desktop.
- `ProxyCommand` and `Match` blocks are not imported from SSH config files.
- File names that are not valid UTF-8 cannot be opened.
- After a restart, terminal tabs come back but the old shells do not. Use tmux or screen for sessions that must survive.
- On Linux, choose an external editor in Settings before using "Open in external editor".

## Architecture

A Rust backend does all the work: SSH, files, storage and credentials. The React interface shows state and sends requests. It cannot open files, run programs or use the network itself. [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) describes the modules.

## Roadmap

- Run the app and its installers on Linux, Windows and Intel Macs
- Test PM2 and Podman against real servers
- Sign and notarize releases
- Consider systemd user services and more of the OpenSSH config format

## Documentation

[Install](docs/INSTALL.md) · [Development](docs/DEVELOPMENT.md) · [Architecture](docs/ARCHITECTURE.md) · [Packaging and signing](docs/PACKAGING.md) · [Dependencies and licenses](docs/DEPENDENCIES.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md)

## Contributing

Bug reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) explains the rules and checks, and the [code of conduct](CODE_OF_CONDUCT.md) applies everywhere in the project. Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## License and maintainer

BakuSSH is released under the [MIT license](LICENSE). Licenses of the software it uses are listed in [docs/DEPENDENCIES.md](docs/DEPENDENCIES.md).

Maintained by Charles, [TechWithBaku](https://www.techwithbaku.app/) · [GitHub](https://github.com/agbakwucharles)
