# GitManager native UI

The native desktop interface uses **GPUI + GPUI Kit**. It is one application with two window surfaces:

- **Main** — the full repository workspace, Activity, Accounts, Settings, and About.
- **Mini** — a compact task and notification surface for progress, cancellation, Undo, and recovery hand-off.

Mini is not another Git client and is not a second executable. Main can open Mini as a utility window; `--mini` starts directly in the compact surface for notification/tray integration later.

## State and service boundary

Both windows observe one GPUI application-level `WorkspaceStore`, so a completed action in either surface updates the other. Both use the same `service::GitManagerService` client. It talks to the existing authenticated `gitmanager.service` IPC protocol through `crash-helper`. A workspace refresh is one request containing repositories, TaskManager, notifications, preferences, account metadata, and service status; mutations use commands on that same protocol. It does not create a second socket, task queue, or repository engine.

The service remains authoritative for:

- indexed local repositories;
- TaskManager queues, progress, cancellation, pause/resume, and reversible history;
- notification history;
- application preferences and saved account metadata.

The GPUI views own only transient presentation state such as the selected page, selected repository, and currently open Mini window. They do not run Git commands directly.

## Development

Build the native UI target with:

```sh
cargo run -p gitmanager-ui
cargo run -p gitmanager-ui -- --mini
```

The existing Tauri host remains the packaged production entry point until the GPUI host has equivalent sidecar packaging, watchdog, tray/notification integration, and cross-platform smoke coverage. The GPUI target starts the existing service supervisor when its sidecars are available; in a development checkout without those sidecars it opens normally and reports the service as unavailable rather than pretending to be connected.
