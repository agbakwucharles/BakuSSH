# Packaging and signing

Tauri builds installers only on the system they are for. macOS can build for both Apple silicon and Intel.

| Build on | Command | Result in `src-tauri/target/**/release/bundle` |
| --- | --- | --- |
| Linux x64 | `yarn tauri build` | `.deb`, `.rpm`, `.AppImage` |
| macOS | `yarn tauri build --target aarch64-apple-darwin` | `.app`, `.dmg` for Apple silicon |
| macOS | `yarn tauri build --target x86_64-apple-darwin` | `.app`, `.dmg` for Intel |
| Windows x64 | `yarn tauri build` | `.msi`, `-setup.exe` |

Build Linux packages on the oldest system you support, because they need at least the build system's glibc. The release workflow uses Ubuntu 22.04.

If the macOS disk image step fails without a desktop session, set `CI=true`. It then skips arranging the icons.

## Make a release

1. Set the same version in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`, and update `CHANGELOG.md`.
2. Push a tag such as `v0.1.0`.
3. The release workflow builds every installer and creates a **draft** release with checksums.
4. Install and try each package, then publish the draft.

## Signing

Builds are unsigned until you add your own certificates. Unsigned apps work, but macOS and Windows warn about them.

**macOS** needs a paid Apple Developer account. Add these repository secrets, and the workflow signs and notarizes the app:

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | "Developer ID Application" certificate, exported as `.p12` and base64 encoded |
| `APPLE_CERTIFICATE_PASSWORD` | Password of that export |
| `APPLE_SIGNING_IDENTITY` | For example `Developer ID Application: Name (TEAMID)` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | Apple ID, an app-specific password, and the team ID |

**Windows** needs a code signing certificate or service. Set it up in `bundle.windows` as the [Tauri guide](https://v2.tauri.app/distribute/sign/windows/) describes. The workflow does not do this yet.

**Linux** packages are not signed. `SHA256SUMS.txt` lets people check a download.

## Limits

- There is no automatic update. An update check would contact a server, so it should stay optional if it is added.
- There are no Flatpak, Snap or ARM Linux packages.
