# Install

No releases are published yet. When they are, each one has these files. Until then, [build BakuSSH yourself](DEVELOPMENT.md).

| System | File | Install |
| --- | --- | --- |
| Fedora, RHEL, Rocky | `.rpm` | `sudo dnf install ./BakuSSH-*.rpm` |
| Ubuntu, Debian | `.deb` | `sudo apt install ./BakuSSH_*.deb` |
| Other Linux | `.AppImage` | `chmod +x BakuSSH_*.AppImage`, then run it |
| macOS, Apple silicon | `_aarch64.dmg` | Open it and drag BakuSSH to Applications |
| macOS, Intel | `_x64.dmg` | Open it and drag BakuSSH to Applications |
| Windows 10 and 11, x64 | `-setup.exe` or `.msi` | Run it |

Compare the download with `SHA256SUMS.txt` from the same release: `sha256sum -c SHA256SUMS.txt --ignore-missing`. On macOS, use `shasum -a 256 <file>`.

## Requirements

- **Linux:** WebKitGTK 4.1, so Ubuntu 22.04, Debian 12, a current Fedora, or later. The `.deb` and `.rpm` install it for you. RHEL and Rocky 9 do not ship WebKitGTK 4.1 in their standard repositories, so use the AppImage there. Saving passwords needs a Secret Service such as GNOME Keyring or KWallet. Without one, BakuSSH asks every time.
- **macOS:** version 13.3 or later.
- **Windows:** WebView2, which Windows 11 includes. The installer downloads it if it is missing.

Servers need an SSH server with SFTP and nothing else.

## Unsigned builds

Unless a release says it is signed, macOS and Windows warn about an unknown developer. After you have checked the checksum:

- **macOS:** open the app once, then choose **System Settings > Privacy & Security > Open Anyway**.
- **Windows:** choose **More info > Run anyway**.

## Your data

| System | Database, settings, trusted host keys | Logs |
| --- | --- | --- |
| Linux | `~/.local/share/app.techwithbaku.bakussh` | `~/.local/share/app.techwithbaku.bakussh/logs` |
| macOS | `~/Library/Application Support/app.techwithbaku.bakussh` | `~/Library/Logs/app.techwithbaku.bakussh` |
| Windows | `%APPDATA%\app.techwithbaku.bakussh` | `%LOCALAPPDATA%\app.techwithbaku.bakussh\logs` |

**Settings > Data** shows the exact folders. Uninstalling leaves them in place. To remove everything, delete your connections in the app first, which also removes their saved passwords, then delete the folders.
