# Architecture

```
React UI ──invoke()──▶ Tauri commands ──▶ Engine ──▶ Providers (Google Drive, OneDrive)
   ▲                                       │  │
   └──── typed events (progress, tasks, ◀──┘  ├──▶ SQLite (queue, files, ownership, settings)
         network, storage, toasts)            ├──▶ OS keychain (refresh tokens)
                                              └──▶ Disk (streamed .downloaderr-part files)
```

## Backend modules (`src-tauri/src`)

| Module | Role |
|---|---|
| `domain/scheduler.rs` | Pure planner: given tasks in priority order, limits and conditions, returns which files run and which tasks change status (Downloading, Waiting, Paused by priority / network / storage / drive). |
| `domain/cleanup.rs` | The only code that deletes files. Verifies the recorded path is a `.downloaderr-part` regular file inside the task's destination (after resolving symlinks) before deleting; removes only empty folders Downloaderr created. |
| `domain/fsutil.rs` | Windows/macOS-safe names, duplicate handling, part paths, never-overwrite finalisation. |
| `domain/links.rs` | Provider detection and ID extraction from pasted links; Graph share IDs. |
| `domain/volume.rs`, `storage.rs` | Drive listing, type labels, free space, and stable identity (Windows volume GUID, macOS volume UUID, or a label+capacity fingerprint). |
| `providers/` | `CloudProvider` trait; Google Drive v3 and Microsoft Graph implementations. A new provider implements the trait and adds link detection. |
| `auth/` | OAuth 2.0 authorization code + PKCE with a loopback listener, token refresh, keychain storage (chunked for Windows' 2.5 KB limit). |
| `engine/transfer.rs` | Streams one file to disk with Range resume, remote-change detection, stall timeouts, size and checksum verification and atomic rename. |
| `engine/mod.rs` | Owns state, persists every change, runs the reconcile, progress (250 ms), storage (3 s) and network (5 s) loops, and implements pause/resume/cancel/priority. |
| `db.rs` + `migrations/` | SQLite schema with `PRAGMA user_version` migrations. |

## Key rules

- **Progress** is computed from downloaded bytes (task = sum of file bytes), never by averaging percentages, and only from real engine events.
- **Priority**: queue order is priority. `reconcile` re-plans on every change; tasks pushed out of capacity become *Paused by priority* and resume automatically; *Paused manually* tasks never auto-resume.
- **Pause vs cancel**: pausing (manual, priority, network, storage, drive) only stops the transfer and keeps the partial file. Cancelling waits for the worker to exit (file handle closed), then deletes the registered partial file; if the drive is missing, the cleanup is stored and run only after the same drive reconnects and the file is verified again.
- **No cloud writes**: providers expose read operations only — there is no API to delete or modify cloud files.
- **Storage**: free space is budgeted in priority order across all unfinished tasks on the same drive, minus the safety reserve.
- **Restart**: on startup, "Downloading" becomes "Waiting", partial file sizes on disk are trusted over the database, and pending cleanups run once their drives are present.
