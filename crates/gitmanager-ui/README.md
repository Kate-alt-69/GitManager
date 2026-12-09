# GitManager native UI

The native desktop interface uses **GPUI + GPUI Kit**. It is one application with two window surfaces:

- **Main** — the full repository workspace, Activity, Accounts, Settings, and About.
- **Mini** — a compact task and notification surface for progress, cancellation, Undo, and recovery hand-off.

Mini is not another Git client and is not a second executable. Main can open Mini as a utility window; `--mini` starts directly in the compact surface for notification/tray integration later.

## State and service boundary

Both windows observe one GPUI application-level `WorkspaceStore`, so a completed action in either surface updates the other. Both use the same process-wide `service::GitManagerService` client and its single persistent authenticated IPC connection. The connection belongs to the GPUI application process, not the Main window: closing Main while Mini remains open keeps the same service session alive. Frames carry monotonically increasing request IDs; the client serializes writes and verifies the matching response ID. Main and Mini therefore share the same service session rather than opening separate pipes. If the service restarts, the endpoint token changes and the next request establishes a fresh session. A request whose response is lost is not replayed automatically because it may already have changed repository state.

The service is launched with `gitmanager.service --ipc -connect=<pid>-<build-time-SHA>-<path-to-main-binary>`. The service validates the build identity and asks the OS for the process image path before accepting that startup identity. If the UI has already exited when the supervisor later restarts the service, it starts IPC mode without a stale `-connect` target; the next UI launch writes a fresh identity for future restarts.

The service remains authoritative for:

- indexed local repositories;
- repository working-tree changes, staged/unstaged diffs, staging, commit previews, and guarded fast-forward pull previews;
- TaskManager queues, progress, cancellation, pause/resume, and reversible history;
- notification history;
- application preferences and saved account metadata.

The GPUI views own only transient presentation state such as the selected page, selected repository, open file diff, and commit/pull previews. Git mutations and all repository reads still execute in `gitmanager.service`; the UI does not run Git commands directly.

## Development

Build the native UI target with:

```sh
cargo run -p gitmanager-ui
cargo run -p gitmanager-ui -- --mini
```

The existing Tauri host remains the packaged production entry point until the GPUI host has equivalent sidecar packaging, watchdog, tray/notification integration, and cross-platform smoke coverage. The GPUI target starts the existing service supervisor when its sidecars are available; in a development checkout without those sidecars it opens normally and reports the service as unavailable rather than pretending to be connected.
