# Security

## Report a problem

Please do not open a public issue for a vulnerability. Use **Security > Report a vulnerability** on the GitHub repository, which opens a private report. Include the version, your system, and the steps to reproduce. Never include real passwords, keys or server addresses.

Only the latest release receives security fixes.

## How BakuSSH protects you

**Host keys.** Keys are checked against BakuSSH's own `known_hosts` file and, read-only, your `~/.ssh/known_hosts`. An unknown key is shown with its SHA-256 fingerprint and needs your decision. A changed or revoked key stops the connection, and there is no button to skip that. Every jump host is checked the same way.

**Credentials.** Passwords and passphrases are written only to macOS Keychain, Windows Credential Manager or the Linux Secret Service, and only if you tick the box. They are not in the database, settings, exports or logs. If you change a connection's address, port or user, its saved credentials are removed. The interface sends what you type once and does not keep it. The backend clears its copies from memory after use.

**sudo.** Commands run without elevation first. If the server refuses, BakuSSH asks before trying sudo. The password goes to sudo through standard input, never the command line, and is not stored.

**Remote commands.** Administrative commands are fixed templates. Every changing value is validated and quoted as one argument. Snippets run exactly the text shown in the confirmation.

**The app window.** The interface has no direct access to files, a shell or the network. It can only call the backend's own commands. A strict content security policy blocks remote content.

**Files.** Transfers write to a temporary file and then replace the target. File names sent by a server cannot escape the folder you chose.

**Network.** BakuSSH only connects to the servers you add. There is no telemetry or update check. Tunnels listen on `127.0.0.1` unless you change it, and other addresses show a warning.

## What it does not protect against

- Someone who controls your user account or computer.
- A server that is itself compromised. It can lie about its files, metrics and logs.
- Host names, user names, notes and snippets, which are stored unencrypted in the local database. Do not put secrets in notes or snippets.
- Snippet warnings are reminders. They do not detect every dangerous command.
