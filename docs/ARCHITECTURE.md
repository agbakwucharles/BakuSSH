# Architecture

BakuSSH is a [Tauri 2](https://tauri.app) app. A Rust backend does all the work: SSH, files, storage and credentials. The React interface shows state and sends requests. It cannot open files, run programs or use the network itself.

```
React interface  ──  commands (src/lib/ipc.ts)  ──▶  commands.rs  ──▶  feature modules  ──▶  Session  ──▶  server
                 ◀──  events (session-state, transfer, log-lines, …)  ──
```

## Backend, `src-tauri/src`

| Module | Purpose |
| --- | --- |
| `app.rs`, `commands.rs` | Start-up, shutdown, and the commands the interface can call |
| `events.rs` | `EventSink` sends events, `Prompter` asks the user. Tests replace both |
| `ssh/session.rs` | One supervised connection per server: connect, jump hosts, keepalive, reconnect |
| `ssh/auth.rs`, `ssh/known_hosts.rs` | Login methods and host key checks |
| `ssh/command.rs`, `ssh/exec.rs` | Safe command building, and running with time and size limits |
| `fs.rs`, `transfer.rs`, `sync.rs` | Local and remote files behind one type, the transfer queue, and synchronization |
| `terminal.rs`, `tunnels.rs`, `logs.rs` | Long-lived streams |
| `monitor.rs`, `process.rs`, `services.rs`, `containers.rs`, `pm2.rs` | Server tools. Each has a fixed script or command and a parser |
| `db.rs`, `secrets.rs`, `settings.rs`, `logging.rs` | SQLite, system credential store, settings, and logs with credentials removed |

## Interface, `src`

| Folder | Purpose |
| --- | --- |
| `features` | One file per screen |
| `components` | Shared parts. `ui` holds the basic controls, built on Radix |
| `store/app.ts` | App state, kept current by backend events |
| `store/terminals.ts` | Terminals live outside React, so changing screens never loses their content |
| `lib` | Typed commands, formatting, shortcuts, snippets |

## Decisions worth knowing

**One connection per server.** Terminals, files, monitoring and tunnels are channels on the same SSH connection. OpenSSH allows 10 sessions per connection by default, so short commands share three slots, and files use one channel for browsing and one for transfers.

**Prompts are requests.** When a login needs a decision, the backend sends a prompt and waits. Closing the dialog counts as "no", and cancelling the connection withdraws the question.

**Commands are not strings.** `Cmd` accepts program names and options only as fixed text in the source code. Anything else goes through `arg`, which rejects control characters and quotes the value. Scripts are fixed and go to `sh` through standard input, so they work with any login shell.

**Slow windows slow the server, not memory.** A terminal stops reading when 2 MiB is waiting to be drawn. Logs and command output have fixed limits.

**Transfers are safe to interrupt.** Data goes to a `.name.<id>.bakussh-part` file, which replaces the target when complete. A retry continues it only if the source has the same size and time.

**Sync remembers.** Two-way sync stores the last common state of each file. That is how it tells a new file from a deleted one, and finds files changed on both sides.

**Unknown is not zero.** A metric that cannot be read is `null` everywhere, and charts leave a gap.
