# Building, testing and signing

## Prerequisites (local builds)

| | macOS | Windows 10/11 |
|---|---|---|
| Node.js | 20 or 22 | 20 or 22 |
| Rust | stable (`rustup`) | stable (`rustup`, MSVC toolchain) |
| Platform tools | Xcode Command Line Tools (`xcode-select --install`) | Visual Studio Build Tools with "Desktop development with C++"; WebView2 (built into Windows 11) |

Full list: <https://v2.tauri.app/start/prerequisites/>

## Develop

```bash
npm install
npm run tauri dev          # hot-reloading app window
```

Developer credentials can be provided as environment variables (`DOWNLOADERR_GOOGLE_CLIENT_ID`, `DOWNLOADERR_GOOGLE_CLIENT_SECRET`, `DOWNLOADERR_GOOGLE_API_KEY`, `DOWNLOADERR_MICROSOFT_CLIENT_ID`, `DOWNLOADERR_MICROSOFT_TENANT`) at build time or run time, or via `credentials.json` in the app data folder.

## Test

```bash
npm run typecheck          # TypeScript
npm test                   # Vitest: progress bar, link bar, controls, reducers, theme
npm run build              # frontend bundle (needed before cargo test)
cargo test --manifest-path src-tauri/Cargo.toml
```

The Rust suite covers the scheduler (sequential/parallel, priority pause and resume, manual pauses, network/storage/drive conditions), cleanup safety (only owned `.downloaderr-part` files, path traversal, symlinks, unrelated and completed files kept), filename safety, link detection, QuickXorHash, and end-to-end engine tests against a local HTTP server: single/multiple/large files, pause/resume with Range, network interruption, restart recovery, expired URLs and auth, insufficient storage, drive disconnects, cancellation while writing and while the drive is unplugged, and a check that no DELETE request is ever sent.

The pure `domain` module can also be tested without any dependencies:

```bash
cd src-tauri && printf '#[path = "src/domain/mod.rs"] pub mod domain;' > /tmp/d.rs && \
  rustc --edition 2021 --cfg std_only --test /tmp/d.rs -o /tmp/d && /tmp/d
```

## Build installers locally

```bash
npm run tauri build                                    # current platform
npm run tauri build -- --target aarch64-apple-darwin   # Apple Silicon
npm run tauri build -- --target x86_64-apple-darwin    # Intel Mac (rustup target add first)
npm run tauri build -- --target universal-apple-darwin # one DMG for both (both targets installed)
```

Output: `src-tauri/target/<target>/release/bundle/` (`dmg/`, `macos/`, `msi/`, `nsis/`).

## Code signing (optional, removes OS warnings)

### macOS (Developer ID + notarisation)

Requires an Apple Developer Program membership.

1. Create a **Developer ID Application** certificate, export it as `.p12`, and base64-encode it.
2. Add GitHub secrets: `APPLE_CERTIFICATE` (base64 .p12), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (e.g. `Developer ID Application: Your Name (TEAMID)`), and for notarisation `APPLE_ID`, `APPLE_PASSWORD` (app-specific password), `APPLE_TEAM_ID`.
3. Uncomment those lines in `.github/workflows/build.yml`.

Details: <https://v2.tauri.app/distribute/sign/macos/>

Without a certificate the app is ad-hoc signed (`"signingIdentity": "-"`), which lets it run on Apple Silicon after the first-launch approval described in the README.

### Windows

Use an OV/EV code-signing certificate or Azure Trusted Signing and configure `bundle.windows` in `src-tauri/tauri.conf.json`. Details: <https://v2.tauri.app/distribute/sign/windows/>

## Data locations

| | macOS | Windows |
|---|---|---|
| Database & settings | `~/Library/Application Support/com.downloaderr.desktop/downloaderr.sqlite3` | `%APPDATA%\com.downloaderr.desktop\downloaderr.sqlite3` |
| Sign-in tokens | Keychain, service `com.downloaderr.desktop` | Credential Manager, `com.downloaderr.desktop` |
