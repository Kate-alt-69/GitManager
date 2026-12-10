# Local store distribution builds

GitManager keeps store-distribution packages separate from the normal desktop installers, but it builds them on the user's machine rather than dispatching GitHub Actions jobs.

## Commands

Run each command on its native operating system:

```powershell
# On Linux: build a Flatpak bundle from the local Linux DEB
py build.py --store=flatpak

# On Windows: build the unsigned Partner Center-ready Store MSIX with MakeAppx
py build.py --store=msix
```

`--store=all` is deliberately rejected on a single machine because Flatpak and Microsoft Store MSIX require different native operating systems. Run the Flatpak command on Linux and the MSIX command on Windows. Artifacts are written under `build/dist/store/`.

## Flatpak

The Flatpak path first builds GitManager's native Linux DEB package locally, then extracts its application payload and builds a Flatpak bundle from it. This preserves Tauri's resource and sidecar layout rather than rebuilding another copy of the app in the Flatpak manifest.

- Application ID: `com.gitmanager.desktop`
- Runtime: `org.gnome.Platform//51`
- Local architectures: the current Linux host architecture with a matching WebKitGTK development stack
- ARMv7: DEB/RPM only; Flatpak runtime support is not included
- Output: `build/dist/store/flatpak/GitManager-<arch>.flatpak`

Required local tools include `dpkg-deb`, `flatpak` and `flatpak-builder`. The packaging script adds the Flathub remote for the current user when needed and installs the matching GNOME 51 platform and SDK into that user's Flatpak installation. Tauri creates only the DEB payload for this stream, so RPM/AppImage packaging tools are not required.

The manifest grants Wayland/X11, graphics, network, SSH-agent, home-directory and mounted-media access. Home access is currently required because GitManager scans and performs Git operations on user-selected local repositories.

The desktop app starts the required `gitmanager.server` process inside its Flatpak sandbox. Optional sign-in startup uses the user's systemd service manager. When launched inside Flatpak, the unit starts it with the host `flatpak run --command=gitmanager.server com.gitmanager.desktop` command so the process is re-entered into the app sandbox; the host systemd unit must not point directly at `/app/bin`, which exists only inside the sandbox. This path requests only the `org.freedesktop.systemd1` and `org.freedesktop.Notifications` session-bus names rather than unrestricted session-bus access. It still needs validation on a real GNOME 51 Flatpak install, including service start/stop, notifications, app upgrades and removal.

The Settings → General page exposes an explicit **Install gitm command** action. It writes only a GitManager-marked wrapper at `~/.local/bin/gitm`, refuses to overwrite an unrelated file, and never edits `.bashrc`, `.zshrc`, or the host PATH. The user must already have `~/.local/bin` on PATH. The `~/.local/bin:create` permission documents the intended write location; while the broad home grant remains enabled for repository access, that narrower path grant is redundant. The action is opt-in and does not run during installation.

The current `--filesystem=home`, `/media`, `/run/media` and `/mnt` grants are intentionally broad because the first Flatpak iteration needs read/write access to arbitrary user-selected Git working trees and mounted removable drives. Before Flathub submission, replace these grants with portal-backed, user-selected directory access and persisted grants where feasible, then run Flathub lint/review.

Flatpak documentation:
- https://docs.flatpak.org/en/latest/sandbox-permissions.html
- https://docs.flatpak.org/en/latest/manifests.html
- https://v2.tauri.app/distribute/flatpak/

A locally generated bundle is for testing. A Flathub submission still needs Flathub-specific source manifests (Cargo and npm source generators), linting and review; building a bundle does not publish it to Flathub. The current `com.gitmanager.desktop` identifier is only a local-preview ID: Flathub's application-ID policy disallows generic suffixes such as `.desktop` and requires a compliant ID tied to a domain or code-hosting identity. Choose the permanent ID before submission and update the Tauri identifier, Flatpak manifest, AppStream metadata and desktop export together.

## Microsoft Store MSIX

The Windows Store package is built separately from the normal NSIS installer. GitManager uses the Windows SDK's `MakeAppx.exe` directly.

Set these environment variables in the same PowerShell session using the exact values shown for the app in Partner Center:

```powershell
$env:MSIX_PUBLISHER = "CN=Your exact Partner Center publisher"
$env:MSIX_IDENTITY_NAME = "YourPartnerCenterIdentityName"
$env:MSIX_PUBLISHER_DISPLAY_NAME = "Your Partner Center publisher display name"
$env:MSIX_DISPLAY_NAME = "Your reserved Store app name"
py build.py --store=msix
```

The command compiles the selected Windows app payloads, stages the main executable and private resources, writes all four Partner Center identity/display values into `AppxManifest.xml`, generates the required logo assets, and calls `MakeAppx.exe`.

- Store package identity: exact `MSIX_IDENTITY_NAME` from Partner Center
- Publisher: exact `MSIX_PUBLISHER` distinguished name from Partner Center
- Publisher display name: exact `MSIX_PUBLISHER_DISPLAY_NAME` from Partner Center
- Reserved app display name: exact `MSIX_DISPLAY_NAME` from Partner Center
- Local architectures: Windows architectures the current host can compile and package
- Output: `build/dist/store/msix/GitManager_<version>_<architecture>.msix`

The generated MSIX is intentionally unsigned. **Microsoft signs MSIX packages after they pass Store certification**, so a Partner Center developer account does not give you a reusable PFX signing certificate and no local signing certificate is required for this upload path. Upload the generated `.msix` in Partner Center; submission and certification still happen there.

This MSIX is for Store submission, not direct sideloading. For local installation and testing, use the NSIS installer. An MSIX distributed outside the Store must be signed with a certificate trusted by the target devices.

The package declares the full-trust desktop capability needed by GitManager's native Rust application and its sidecars. It includes the per-user server executable but does not declare a machine-wide Windows service. GitManager's sign-in worker remains an opt-in per-user Task Scheduler task.

Official Microsoft guidance:
- https://learn.microsoft.com/en-us/windows/apps/publish/get-started
- https://learn.microsoft.com/en-us/windows/msix/package/signing-package-overview
- https://learn.microsoft.com/en-us/windows/uwp/packaging/create-app-package-with-makeappx-tool

## Future package managers

Homebrew on Linux (Linuxbrew) is deliberately deferred. It can be added as a separate package-manager stream after Flatpak installation, update, sandbox permissions and CLI integration have been tested.
