# First-run setup

The GPUI application owns first-run setup. There is no separate GPUI setup executable.

## Wizard

1. **Repository folder** — choose the parent directory containing the user's repositories. GitManager validates and canonicalizes the selected directory.
2. **Indexing options** — choose whether to include hidden folders, index nested dependency repositories, and show dependency repositories in the workspace. The user can also opt into starting the background server at sign-in.
3. **Finish** — save the preferences through the authenticated server IPC connection, create the canonical per-user data layout, and request the initial repository scan.

The service deliberately does not crawl default home-directory roots while `firstRunComplete` is false. Saving the completed setup flips that flag and requests the scan. The setup does not move, rename, or modify repository working trees.

## Per-user server startup

When enabled, the server binary installs a login entry for the current user only. No administrator/root privileges are requested.

- **Windows:** a Task Scheduler task named `GitManager Core Server`, triggered at user logon.
- **Linux:** `~/.config/systemd/user/gitmanager-server.service`, enabled with `systemctl --user`.
- **macOS:** `~/Library/LaunchAgents/com.kastrick.gitmanager.server.plist`, enabled with `launchctl`.

The current app session already has a supervised server process, so setup writes/enables the login registration without launching a competing second server instance. The OS starts the registered server on a later sign-in.

The server supports internal `--install-user-service` and `--uninstall-user-service` commands. The latter is intended for uninstall/repair flows; packaging uninstall hooks must call it before removing the server binary.

## Storage initialization

Saving preferences calls the shared storage initializer before publishing the preference file. It creates the durable repository/account metadata, Git data, remote metadata, cache, and notification directories under the user's GitManager data root. Archive storage is created and validated before preferences are written.

If a directory cannot be created or a service registration cannot be enabled, setup reports the error instead of marking that operation successful. A service-registration failure does not discard the selected repository root or indexing settings; the app can still run the server while GitManager is open.
