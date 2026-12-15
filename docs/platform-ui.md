# GitManager UI platform boundary

## Chosen UI foundation

GitManager's replacement interface uses **GPUI + GPUI Kit**.

- GPUI provides the native desktop window and rendering runtime.
- GPUI Kit provides the styled component system, theme tokens, accessibility
  primitives, overlays, inputs, navigation, and layout components.
- GitManager owns its product layout, information hierarchy, copy, and
  interaction rules. The component library is a foundation, not a template
  that dictates the product UI.

The implementation lives in `crates/gitmanager-ui`.

## Main and Mini

There are two presentation modes, not two separate clients:

- **Main** is the full productivity workspace: Repositories, Activity,
  Accounts, Settings, and About.
- **Mini** is a compact contextual surface for operation progress,
  notifications, confirmations, and recovery actions. Mini shares the same
  application state and backend operations as Main.

Mini surfaces must be event-driven. Do not keep a second polling loop or
duplicate Git state in the popup process.

## Backend integration boundary

The current production host is Tauri and still owns the UI command bridge and
the crash-supervisor heartbeat. The first GPUI shell is deliberately added
alongside it. Do not remove the Tauri runtime or its watchdog integration until
the equivalent GPUI host adapter is implemented and tested.

The migration must preserve the existing Rust core and service as the source
of truth. UI-facing operations should be moved behind a host-neutral Rust
interface rather than reimplemented in GPUI views.

## WinLook relationship

WinLook's `wl_ui` remains a possible future platform adapter for native
Windows-specific surfaces. It is not a dependency of the GPUI UI foundation,
and GitManager must not couple its shared UI state or business logic to it.

## Design constraints

- Prioritize dense, readable workspaces over decorative cards and oversized
  empty areas.
- Use clear hierarchy, restrained borders, compact spacing, and predictable
  navigation.
- Settings must be grouped by task and expose actual persisted preferences;
  avoid placeholder toggles and fake controls.
- About must show real build/version metadata, license, and useful project
  links, without promotional filler.
- Mini must have a clear title, concise context, one primary action, and a
  safe dismissal path. Destructive recovery must require explicit user intent.
- Respect keyboard navigation, accessible names, focus, and reduced-motion
  preferences.
- Avoid background polling when events or service subscriptions are available.

## Migration checklist

1. Establish the GPUI Main shell and Mini surface.
2. Define host-neutral UI/service contracts for repositories, preferences,
   accounts, notifications, tasks, and recovery.
3. Port Settings and About to real persisted/runtime metadata.
4. Connect repository browsing and operations to the existing Rust service.
5. Add native notification-area/tray integration per platform.
6. Switch the packaged application entry point to GPUI only after service
   heartbeat, recovery supervision, file dialogs, and packaging are verified.
7. Remove the old webview frontend after parity checks pass.
