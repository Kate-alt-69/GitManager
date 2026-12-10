# Windows packaging

GitManager uses **Tauri + NSIS** for its normal Windows installer. The separate Microsoft Store path uses the Windows SDK's **MakeAppx.exe** to create an unsigned MSIX for Partner Center.

| Output | Builder | Purpose |
| --- | --- | --- |
| `GitManager-Setup.exe` | Tauri + NSIS | Normal per-user Windows installer |
| `GitManager_<version>_<architecture>.msix` | Windows SDK MakeAppx | Unsigned Microsoft Store submission package |

## Requirements

- Rust toolchain and the Tauri CLI
- Visual Studio C++ build tools for the selected architecture
- NSIS for normal Windows installer builds
- Windows 10/11 SDK (MakeAppx) for Store MSIX builds

Install NSIS with:

```powershell
py build.py setup-packaging-tools
```

The setup command installs only NSIS through WinGet. The Store MSIX path locates `MakeAppx.exe` under the installed Windows SDK. If it is missing, install the Windows 10/11 SDK with the MSIX packaging tools.

## Build locally

Normal Windows installer:

```powershell
py build.py --build='windows(10,x64)' --type=installer
```

The default build creates the Tauri NSIS setup executable. It does not attempt to create an MSI or a development-signed MSIX. An unsigned NSIS installer is valid build output; Windows may show the usual SmartScreen or unknown-publisher warning until the executable is signed with a trusted Authenticode certificate.

Build only the app payload:

```powershell
py build.py --build='windows(10,x64)' --type=app
```

Build a Microsoft Store MSIX:

```powershell
$env:MSIX_PUBLISHER = "CN=Your exact Partner Center publisher"
$env:MSIX_IDENTITY_NAME = "YourPartnerCenterIdentityName"
$env:MSIX_PUBLISHER_DISPLAY_NAME = "Your Partner Center publisher display name"
$env:MSIX_DISPLAY_NAME = "Your reserved Store app name"
py build.py --store=msix
```

All four Store values are mandatory: identity name, publisher distinguished name, publisher display name and reserved app display name. They must match Partner Center exactly. The Store package is intentionally unsigned; Microsoft applies its trusted signature after certification. A Partner Center account does not issue a reusable code-signing PFX. Do not use the Store package as an unsigned sideloadable package.

The normal NSIS path and Store MSIX path are separate. Use NSIS for local installs, upgrades and uninstall testing. Use the MSIX output for Partner Center submission.

## Build order

Installer builds use two passes so packaging never interrupts compilation:

1. **Compile pass:** for every selected architecture, compile the Rust workspace, build the Tauri desktop executable without bundling, and stage the complete app payload.
2. **Installer pass:** after every selected target finishes compilation, run Tauri's bundle-only command for each successful target. Windows uses the custom NSIS template and hooks.

If one architecture fails compilation, it is skipped during packaging while other successfully compiled targets can finish. No installer is generated while another selected architecture is still compiling.

The Store build follows the same compile-before-package order. It builds the app payload first, then invokes `tools/package_windows_store.py` and `MakeAppx.exe` for each selected Windows architecture.

On multi-architecture Windows builds, the shared private CPython staging runtime is reselected and verified for each target immediately before bundling. This prevents one architecture's interpreter from leaking into another architecture's package.

## Output layout

All build products remain under the repository's ignored `build/` directory:

```text
build/
  .rcache/
    <rust-target>/release/        # Cargo outputs and intermediate files
    windows-package/source/       # Staged app resources for publish output
    windows-store/source/         # Generated MSIX package layout
  dist/
    windows-x64/
      app/                        # Main app and sidecar binaries
      installer/
        GitManager-Setup.exe      # NSIS installer
    store/
      msix/
        GitManager_1.0.0.0_x64.msix
```

The MSIX version is derived from `src-tauri/tauri.conf.json` and padded to four numeric components. Package identity, publisher, publisher display name and reserved app display name are injected from Partner Center environment variables. The app manifest template is checked in at `installer/store/msix/AppxManifest.xml`; generated packages and logo assets stay under `build/`.

## First-run setup companion

The NSIS installer launches the packaged `gitmanager-setup.exe` companion after installation. The companion launches the installed GUI with both `--setup` and `GITMANAGER_SETUP_MODE=1`, so the first-run wizard opens directly instead of re-triggering the launcher. The Tauri sidecar name must match the configured `binaries/gitmanager-setup` path exactly.

The normal application bootstrap starts `crash_helper` before the UI. The helper starts and supervises `gitmanager.server` outside the UI's process-containment job, so the first-run wizard is reached with the required data server already starting. The wizard offers a checked-by-default option to register a per-user sign-in task (Windows Task Scheduler, systemd user service, or macOS LaunchAgent); the user can uncheck it. The Settings page can also register the task later.

## Windows background worker

The NSIS app payload and Store MSIX both include `resources\\gitmanager.server.exe` and the compatibility `gitmanager.service.exe` sidecar. GitManager starts the server on demand during desktop startup and waits for its authenticated readiness handshake. The Settings page can also register it as an **opt-in per-user sign-in process** through Windows Task Scheduler, allowing repository indexing and remote checks to begin before the desktop UI opens.

This worker is not declared as a machine-wide Windows Service. Running it as `LocalSystem` or `LocalService` would move it out of the interactive user's profile and repository permissions. The MSIX package therefore does not request `packagedServices` or `localSystemServices`; its full-trust desktop capability is used for the native app and sidecars, while the worker remains user-scoped.

## Install locations and runtime files

The NSIS installer defaults to the current user's install directory:

```text
%LOCALAPPDATA%\\kastrick's_software\\GitManager
```

User settings and data remain separate:

```text
%LOCALAPPDATA%\\kastrick's_software\\config\\GitManager
%LOCALAPPDATA%\\kastrick's_software\\data\\GitManager
```

MSIX is installed and managed inside the Windows package container. It does not use the NSIS install directory.

## MSIX updates and service shutdown

Before replacing or removing an existing NSIS install, the custom hook prefers the installed `crash_helper.exe --stop-service` command. The helper authenticates against the per-user service endpoint, requests a short suspension, waits briefly for active indexing and remote checks to become idle, then stops only the process ID returned by that authenticated endpoint.

A raw MSIX deployment cannot run the NSIS hook. Windows can report `ERROR_PACKAGES_IN_USE` (0x80073D02) when an MSIX update or removal would modify files still mapped by a running process. For a local test update, close GitManager first, then use the following from PowerShell in the directory containing the new package:

```powershell
$packagePath = (Resolve-Path .\\GitManager_1.0.0.0_x64.msix).Path
$installed = Get-AppxPackage -Name GitManager -ErrorAction SilentlyContinue |
    Sort-Object Version -Descending |
    Select-Object -First 1

if ($installed) {
    $helper = Join-Path $installed.InstallLocation "resources\\crash_helper.exe"
    if (Test-Path $helper) {
        & $helper --stop-service
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "The graceful service stop did not complete; Windows will close remaining processes associated with this package."
        }
    }
}

Add-AppxPackage -Path $packagePath -ForceTargetApplicationShutdown
```

The helper gets the first chance to quiesce repository work and stop the service. `ForceTargetApplicationShutdown` is the bounded OS fallback for remaining processes associated with the package; it can forcibly close the app, so do not use it while unsaved UI work is open.

## Future packaging backend

PackageX is the intended replacement for this temporary packaging path once its implementation is available. GitManager currently depends only on Tauri/NSIS for normal installs and the Windows SDK MakeAppx tool for Store MSIX output.

## Verification checklist

Before considering the installer production-ready, test on a clean Windows 10/11 machine:

1. Install and launch the unsigned NSIS installer.
2. Test upgrade over an older version, uninstall and reinstall.
3. Confirm the crash supervisor, background server, CLI, Developer Cleaner and private Python runtime work.
4. Confirm clean uninstall preserves the sibling settings/data directories.
5. Build the Store MSIX with the exact Partner Center identity and validate it through Partner Center certification.
