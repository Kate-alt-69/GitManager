# Mini launch interface

GitManager's GPUI executable can be launched directly in Mini mode. Mini is a configured window host: command-line arguments select the panel, data provider, target, initial dimensions, window capabilities, and spawn location.

The executable shipped in the app payload is `gitmanager-ui.exe` on Windows. Run it from the extracted `build/dist/<target>/app` directory so its sidecars and runtime files are beside it.

## Properties panel

A local file or folder inside a repository indexed by GitManager can be opened directly:

```powershell
.\gitmanager-ui.exe --mini --panel=properties --info=properties.open --target=path:D:\Project_Customs\example-folder --target-type=folder --fixed-size=589x240 --able-to-maximise=false --spawn-location=middle-of-main
```

Quote the complete `--target` argument when the path contains spaces:

```powershell
.\gitmanager-ui.exe --mini --panel=properties --info=properties.open "--target=path:D:\Project Customs\example-folder" --target-type=folder --set-size=589x360
```

The target must exist and be inside a repository already indexed by GitManager. The Mini process asks `gitmanager.server` for the workspace index, resolves the containing repository, and requests the properties through the existing IPC API. The UI process does not open the repository with libgit2 or run Git commands itself.

## Arguments

| Argument | Meaning |
| --- | --- |
| `--mini` | Starts the GPUI executable in Mini mode. |
| `--panel=properties` | Selects the registered Properties panel. |
| `--info=properties.open` | Selects the Properties data provider. This is optional when the panel already implies it. |
| `--target=path:<path>` | Targets a local file or folder. |
| `--target=repo:<owner/name>` | Parses a GitHub repository identity for future repository panels. It is not currently a valid target for the local Properties panel. |
| `--target-type=file` / `folder` | Optionally validates the filesystem target kind. If omitted, the kind is determined from the filesystem. |
| `--target-type=commit:<sha>` | Parses a commit reference for a future repository/commit panel. The Properties panel does not display commit targets. |
| `--target-type=pr:<number>` | Parses a pull-request number for a future PR panel. No PR Mini panel is registered yet. A leading `#` is accepted. |
| `--fixed-size=<width>x<height>` | Opens at the requested dimensions and disables resizing. |
| `--set-size=<width>x<height>` | Sets the initial dimensions while allowing resizing. |
| `--able-to-maximise=true` or `--able-to-maximise=false` | Controls whether the window may be maximised. |
| `--spawn-location=middle-of-main` or `--spawn-location=center-screen` | Selects the requested placement policy. |

The size options are mutually exclusive. Dimensions are validated before the GPUI window is created (width 160–8192, height 120–8192). The default is a resizable 420x460 Mini window.

## Window behavior and current GPUI limits

- `fixed-size` maps to a non-resizable GPUI window with matching initial and minimum dimensions.
- `set-size` maps to a resizable GPUI window with a 240x160 minimum.
- The pinned GPUI API exposes resizability but does not expose a separate maximize switch. When `--able-to-maximise=false` is used, GitManager currently disables resizing too. This is deliberately conservative rather than claiming independent maximize control that the backend cannot provide.
- `center-screen` centers the window on the active display.
- `middle-of-main` is the default. On Windows, GitManager Main publishes the native title `GitManager`; the standalone Mini locates that window with `FindWindowW`/`GetWindowRect` and centers itself over its bounds. If Main is not open or cannot be located, Mini falls back to the active display center and prints a diagnostic.
- On Linux and macOS, `middle-of-main` currently falls back to active-display centering. Native parent-window discovery is only implemented for Windows at this point.

## Target and panel registration

The CLI parser deliberately understands target identities separately from panel availability. This keeps future targets such as `repo:`, `commit:`, and `pr:` from being confused with local filesystem paths, without advertising panels that do not exist.

Currently registered:
- Panel: `properties`
- Provider: `properties.open`
- Target: `path:` with optional `file` or `folder` validation

Parsed for future panels, but not yet rendered:
- `repo:<owner/name>`
- `commit:<sha>`
- `pr:<number>`

A future panel must register its supported target kinds and provider before the launcher accepts that combination. Unsupported combinations return a clear startup error instead of opening an empty or misleading window.


## Windows GPUI app payload

The GPUI app build publishes one copy of each executable:

```text
app/
  gitmanager-ui.exe
  gitm.exe
  crash_helper.exe
  gitmanager.server.exe
  resources/
    python/
    tools/
```

- `gitmanager-ui.exe` is the only desktop entry point. There is no duplicate `gitmanager.exe` alias.
- `gitmanager.server.exe` is the only background-server executable in the Windows GPUI payload. The legacy `gitmanager.service.exe` alias is not shipped.
- `gitm.exe` is the separate command-line client; `crash_helper.exe` is the supervisor. Neither is a copy of the UI or server.
- `resources/` contains runtime/data resources, not duplicate copies of the executables.
- The old `gitmanager-setup.exe` bootstrap launcher is not built or published by the GPUI app pipeline. The older Tauri packaging path retains its own setup helper until that path is retired.
