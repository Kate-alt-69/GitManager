# GitManager native UI

This crate is the native UI target built on GPUI Kit. It is being introduced
alongside the existing Tauri host so the backend boundary can be migrated
without breaking the current packaged application.

## UI model

- **Main** is the full repository workspace, with focused navigation for
  Repositories, Activity, Accounts, Settings, and About.
- **Mini** is a contextual surface for progress, notifications, confirmations,
  and recovery actions. It is not a separate Git client.

## Current boundary

The initial GPUI shell is intentionally isolated from Tauri. The existing
Tauri frontend still owns the production command bridge and watchdog
heartbeat. Do not remove that bridge until the GPUI host has an equivalent
service connection and heartbeat implementation.

The next integration work must move the UI-facing operations behind a
host-neutral Rust interface, then connect Main and Mini to that interface.
The GPUI shell must not duplicate repository or Git business logic.

## Dependency

GPUI Kit is pinned to 0.13.0 so the GPUI snapshot and component APIs remain
aligned with the upstream release used by the app.
