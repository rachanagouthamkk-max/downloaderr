# Downloaderr

A desktop download manager for **Google Drive** and **Microsoft OneDrive / SharePoint**, for Windows and macOS.

Paste a shared link, browse the files and folders, pick individual clips or whole folders, choose a drive, and download everything in its **original format** — never zipped — with pause/resume, drag-and-drop priorities, storage checks, automatic recovery and safe cleanup when you cancel.

Built with Tauri 2 (Rust) + React + TypeScript, SQLite and the official Google Drive API and Microsoft Graph.

---

## Getting the installers (no coding needed)

Windows and Mac installers have to be compiled on Windows and Mac computers. This project includes a ready-made GitHub workflow that does that for free on GitHub's machines:

1. **Create a GitHub repository.** Sign in at github.com → **New repository** → any name (e.g. `downloaderr`), Private is fine → **Create repository**.
2. **Upload the project.** On the new repository page choose **uploading an existing file**, then drag in *everything inside* the `downloaderr` folder.
   - On a Mac, press **⌘ Shift .** in Finder first so the hidden **`.github`** folder is visible — it contains the build workflow and must be uploaded too.
   - Click **Commit changes**.
3. **(Recommended) Add your sign-in credentials** so the app can sign in to Google and Microsoft — see [docs/SETUP_GOOGLE.md](docs/SETUP_GOOGLE.md) and [docs/SETUP_MICROSOFT.md](docs/SETUP_MICROSOFT.md). You can also skip this and add a `credentials.json` file later without rebuilding.
4. **Build.** Open the **Actions** tab → **Build installers** → **Run workflow**. A build takes about 15–30 minutes.
5. **Download.** Open the finished run and download the artifacts at the bottom of the page:

   | Artifact | Contains | For |
   |---|---|---|
   | `Downloaderr-Windows` | `Downloaderr_1.0.0_x64-setup.exe` and `Downloaderr_1.0.0_x64_en-US.msi` | Windows 10 / 11 |
   | `Downloaderr-macOS-Apple-Silicon` | `Downloaderr_1.0.0_aarch64.dmg` | M1/M2/M3/M4 Macs |
   | `Downloaderr-macOS-Intel` | `Downloaderr_1.0.0_x64.dmg` | Intel Macs |

   Pushing a tag such as `v1.0.0` also creates a draft GitHub Release with all installers attached.

### First launch of an unsigned build

Installers built without paid code-signing certificates show a warning the first time:

- **macOS:** open the `.dmg`, drag Downloaderr to Applications, then **right-click → Open** (or System Settings → Privacy & Security → **Open Anyway**). If macOS says the app "is damaged", run `xattr -dr com.apple.quarantine /Applications/Downloaderr.app` in Terminal once.
- **Windows:** SmartScreen may show "Windows protected your PC" → **More info → Run anyway**. WebView2 is installed automatically on Windows 10 if missing.

Signing and notarisation are covered in [docs/BUILDING.md](docs/BUILDING.md).

---

## What it does

- **Paste link** bar (⌘V / Ctrl+V anywhere focuses it). The provider is detected automatically after you submit; nothing downloads until you choose files.
- **File browser** with lazy-loaded, paginated folders, search, sorting by name/size/type, select all / none, recursive folder selection, total size and count.
- **Destination & storage check**: drive name and type (internal/external SSD/HDD), free space, space needed (including other queued downloads on the same drive), space left afterwards, and a usage bar.
- **Tasks** `G1, G2… / O1, O2…` (renameable, IDs never change), each with real byte-based progress, speed, ETA, file counts and per-file progress.
- **Drag-and-drop priority** (or ↑/↓ on the handle). Moving a task up pauses lower ones *by priority* and resumes them automatically afterwards.
- **Sequential or parallel** modes with limits for tasks, files per task, total files and an optional speed limit.
- **Automatic pause/resume** for network loss, provider outages, low storage and disconnected drives — external drives are recognised again by their volume identity even if the drive letter or mount path changes.
- **Resume** with HTTP range requests; the remote version is checked first, and nothing large ever silently restarts from zero.
- **Cancel** a file or a task: transfers stop, file handles close, then only Downloaderr's own `.downloaderr-part` files for that item are deleted. Completed files, other files in the folder, the folder itself and the cloud originals are never touched. If the drive is unplugged, cleanup waits until the same drive returns. There is deliberately **no "Cancel all"**.
- **Verification**: size check, plus MD5 (Google) or SHA-256/SHA-1/QuickXorHash (Microsoft) when the provider supplies one, then an atomic rename into place. Existing files are never overwritten without your permission (Keep both / Skip / Replace).
- **Persistence** in SQLite: queue order, names, selections, destinations, progress, pause reasons, settings and theme all survive restarts.
- **Light, dark and system themes**, notifications, keyboard access and hover-free fallbacks for touch screens.

## Known limitations

- **OneDrive needs sign-in, even for "Anyone with the link" shares** — Microsoft Graph doesn't allow anonymous access.
- **Public Google Drive links without signing in** need a Google API key in the build (see the Google guide); otherwise sign in with any Google account.
- **Google "Testing" apps**: refresh tokens expire after 7 days for personal Gmail accounts, so you'd reconnect weekly. A Google Workspace "Internal" app avoids this (see the Google guide).
- Google Docs/Sheets/Slides have no original file, so they're exported to `.docx/.xlsx/.pptx` (marked in the browser). Forms and OneNote notebooks can't be downloaded.
- Provider icons are neutral letter badges ("G", "O"); official logos are trademarks with their own usage rules.

## Project layout

```
src/                     React + TypeScript UI
  components/            LinkInputBar, ProgressBar, DownloadTaskCard, DownloadFileRow,
                         FileBrowser, StorageSelector, GlobalDownloadControls, ThemeToggle,
                         SettingsPanel, CancelConfirmationDialog, NotificationToast, TaskList
  lib/                   typed command API, events, formatting, theme
  state/                 store + pure reducers
  styles/                theme tokens (light/dark) and component styles
  test/                  Vitest + Testing Library tests
src-tauri/               Rust backend
  src/domain/            pure logic: scheduler, cleanup safety, filenames, links, hashing
  src/providers/         Google Drive and OneDrive (CloudProvider trait)
  src/auth/              OAuth (PKCE + loopback), token refresh, OS keychain storage
  src/engine/            download engine, transfers, checksum, speed limiter
  src/db.rs              SQLite persistence;  migrations/ holds the schema
  src/storage.rs         drive discovery & identity;  src/network.rs  connectivity
  tests/                 integration tests with a local HTTP test server
.github/workflows/       installer builds for Windows and macOS
docs/                    setup, building and architecture notes
```

More detail: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [docs/BUILDING.md](docs/BUILDING.md)
