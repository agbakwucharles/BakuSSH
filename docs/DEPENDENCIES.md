# Dependencies and licenses

BakuSSH is MIT licensed. Every package it includes allows that use. `THIRD_PARTY_LICENSES.txt` lists all of them with their license texts, and every installer contains it.

After you change a dependency, run `yarn licenses` and commit the result. The command fails if a package has a license that has not been accepted before.

## Main packages

| Package | Why it is here | License |
| --- | --- | --- |
| Tauri and its dialog, notification and clipboard plugins | Desktop window, installers, system features | MIT or Apache-2.0 |
| russh, russh-sftp | SSH and SFTP. All cryptography comes from here and `ring` | Apache-2.0 |
| rusqlite, with SQLite included | Local database | MIT. SQLite is public domain |
| keyring | macOS Keychain, Windows Credential Manager, Linux Secret Service | MIT or Apache-2.0 |
| portable-pty | Local terminals | MIT |
| tokio, tokio-util, futures, async-trait | Asynchronous work | MIT, some also Apache-2.0 |
| serde, serde_json, thiserror, uuid, sha2, globset, base64, zeroize, log | Data formats, checksums, exclusion patterns, clearing secrets from memory | MIT or Apache-2.0, some also Unlicense |
| React, Zustand | Interface and its state | MIT |
| xterm.js and add-ons | Terminal | MIT |
| Radix UI, class-variance-authority, clsx, tailwind-merge | Accessible controls, in the shadcn/ui style | MIT, Apache-2.0 for class-variance-authority |
| Tailwind CSS | Styles | MIT |
| Recharts, TanStack Virtual, react-resizable-panels | Charts, long lists, resizable panels | MIT |
| Lucide | Icons | ISC |

A few packages that Tauri uses are under MPL-2.0. They are included unchanged, and their source is on crates.io.

CI checks for known vulnerabilities with `yarn audit` and `cargo audit`.
