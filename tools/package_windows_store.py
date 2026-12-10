#!/usr/bin/env python3
"""Build an unsigned, Partner Center-ready MSIX with the Windows SDK MakeAppx tool."""

from __future__ import annotations

import argparse
import html
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
ARCHITECTURES = {"x64": "x64", "x86": "x86", "arm64": "arm64"}


def validate_store_identity(
    publisher: str,
    identity_name: str,
    publisher_display_name: str,
    display_name: str,
) -> tuple[str, str, str, str]:
    """Require package identity and display values exactly as reserved in Partner Center."""
    values = (
        publisher.strip(),
        identity_name.strip(),
        publisher_display_name.strip(),
        display_name.strip(),
    )
    publisher, identity_name, publisher_display_name, display_name = values
    if not all(values):
        raise ValueError(
            "Set MSIX_PUBLISHER, MSIX_IDENTITY_NAME, MSIX_PUBLISHER_DISPLAY_NAME and "
            "MSIX_DISPLAY_NAME using the exact values from Partner Center."
        )
    if any("\\n" in value or "\\r" in value for value in values):
        raise ValueError("MSIX identity and display values must be single-line strings.")
    if not re.fullmatch(r"[A-Za-z0-9.-]{1,50}", identity_name):
        raise ValueError(
            "MSIX_IDENTITY_NAME must be the Partner Center package identity name "
            "(1-50 letters, numbers, dots or hyphens; no spaces)."
        )
    if len(publisher_display_name) > 256 or len(display_name) > 256:
        raise ValueError("MSIX display names cannot exceed 256 characters.")
    return publisher, identity_name, publisher_display_name, display_name


def normalize_package_version(value: str) -> str:
    """Convert the app's semantic version into the four-part MSIX version format."""
    parts = value.split(".")
    if not parts or len(parts) > 4 or any(not part.isdigit() for part in parts):
        raise ValueError("Tauri version must contain one to four numeric components for MSIX.")
    parts.extend(["0"] * (4 - len(parts)))
    if any(int(part) > 65535 for part in parts):
        raise ValueError("MSIX version components cannot exceed 65535.")
    return ".".join(parts)


def render_appx_manifest(
    template: str,
    publisher: str,
    identity_name: str,
    publisher_display_name: str,
    display_name: str,
    version: str,
    architecture: str,
) -> str:
    """Fill the checked-in AppxManifest template with validated Partner Center identity data."""
    if architecture not in ARCHITECTURES:
        raise ValueError(f"Unsupported MSIX processor architecture: {architecture}")
    publisher, identity_name, publisher_display_name, display_name = validate_store_identity(
        publisher, identity_name, publisher_display_name, display_name
    )
    values = {
        "__IDENTITY_NAME__": html.escape(identity_name, quote=True),
        "__PUBLISHER__": html.escape(publisher, quote=True),
        "__PUBLISHER_DISPLAY_NAME__": html.escape(publisher_display_name, quote=True),
        "__DISPLAY_NAME__": html.escape(display_name, quote=True),
        "__VERSION__": html.escape(normalize_package_version(version), quote=True),
        "__ARCHITECTURE__": ARCHITECTURES[architecture],
    }
    for token, value in values.items():
        template = template.replace(token, value)
    if re.search(r"__[A-Z0-9_]+__", template):
        raise ValueError("The MSIX manifest template contains an unresolved placeholder.")
    return template


def find_makeappx() -> Path:
    """Locate MakeAppx.exe from a Windows 10/11 SDK installation."""
    discovered = shutil.which("MakeAppx.exe") or shutil.which("makeappx")
    if discovered:
        return Path(discovered)

    roots = []
    for variable in ("ProgramFiles(x86)", "ProgramFiles"):
        value = os.environ.get(variable)
        if value:
            roots.append(Path(value) / "Windows Kits" / "10" / "bin")

    candidates = []
    for root in roots:
        if not root.is_dir():
            continue
        versions = sorted(
            (item for item in root.iterdir() if item.is_dir()),
            key=lambda item: tuple(int(part) for part in re.findall(r"\d+", item.name)),
            reverse=True,
        )
        for version in versions:
            for architecture in ("x64", "x86"):
                candidate = version / architecture / "MakeAppx.exe"
                if candidate.is_file():
                    candidates.append(candidate)
    if candidates:
        return candidates[0]
    raise FileNotFoundError(
        "MakeAppx.exe was not found. Install the Windows 10/11 SDK (App Certification Kit / MSIX tools)."
    )


def stage_store_payload(app_dir: Path, output: Path) -> None:
    """Stage the app and its private resources without nesting a second installer."""
    names = (
        "gitm.exe",
        "gitmanager-setup.exe",
        "crash_helper.exe",
        "gitmanager.server.exe",
        "gitmanager.service.exe",
    )
    required = ("gitmanager.exe", *names)
    missing = [name for name in required if not (app_dir / name).is_file()]
    if missing:
        raise FileNotFoundError("Windows app-only build is missing: " + ", ".join(missing))

    marker = output.parent / ".gitmanager-generated"
    if output.exists():
        if not marker.is_file():
            raise RuntimeError(f"Refusing to replace unmarked staging directory: {output}")
        shutil.rmtree(output)
    output.mkdir(parents=True)
    marker.write_text("Generated by tools/package_windows_store.py.\n", encoding="utf-8")

    shutil.copy2(app_dir / "gitmanager.exe", output / "gitmanager.exe")
    resources = output / "resources"
    resources.mkdir()
    for name in names:
        shutil.copy2(app_dir / name, resources / name)

    python_source = ROOT / "tools" / "runtime" / "python"
    python_required = ("python.exe", "python314.zip", "python314._pth")
    absent = [name for name in python_required if not (python_source / name).is_file()]
    if absent:
        raise FileNotFoundError("Private CPython runtime is incomplete: " + ", ".join(absent))
    shutil.copytree(python_source, resources / "python")

    cleaner = ROOT / "tools" / "gitmanager_cleaner.py"
    if not cleaner.is_file():
        raise FileNotFoundError(f"Cleaner source is missing: {cleaner}")
    tools_dir = resources / "tools"
    tools_dir.mkdir()
    shutil.copy2(cleaner, tools_dir / cleaner.name)

    required_paths = (
        output / "gitmanager.exe",
        resources / "gitm.exe",
        resources / "gitmanager-setup.exe",
        resources / "crash_helper.exe",
        resources / "gitmanager.server.exe",
        resources / "gitmanager.service.exe",
        resources / "python" / "python.exe",
        tools_dir / cleaner.name,
    )
    empty = [str(path.relative_to(output)) for path in required_paths if not path.is_file() or path.stat().st_size == 0]
    if empty:
        raise FileNotFoundError("Staged MSIX payload is incomplete: " + ", ".join(empty))


def build_store_msix(app_dir: Path, output_dir: Path, architecture: str) -> Path:
    """Create an unsigned Store upload package; Microsoft applies the Store signature."""
    if os.name != "nt":
        raise RuntimeError("Microsoft Store MSIX packaging must run on Windows.")
    if architecture not in ARCHITECTURES:
        raise ValueError(f"Unsupported MSIX processor architecture: {architecture}")

    publisher, identity_name, publisher_display_name, display_name = validate_store_identity(
        os.environ.get("MSIX_PUBLISHER", ""),
        os.environ.get("MSIX_IDENTITY_NAME", ""),
        os.environ.get("MSIX_PUBLISHER_DISPLAY_NAME", ""),
        os.environ.get("MSIX_DISPLAY_NAME", ""),
    )
    config = json.loads((ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    version = normalize_package_version(str(config.get("version", "")))

    staging = ROOT / "build" / ".rcache" / "windows-store" / "source"
    stage_store_payload(app_dir.resolve(), staging)

    template_path = ROOT / "installer" / "store" / "msix" / "AppxManifest.xml"
    template = template_path.read_text(encoding="utf-8")
    manifest = render_appx_manifest(
        template,
        publisher,
        identity_name,
        publisher_display_name,
        display_name,
        version,
        architecture,
    )
    (staging / "AppxManifest.xml").write_text(manifest, encoding="utf-8")

    assets_script = ROOT / "tools" / "prepare_msix_assets.ps1"
    powershell = shutil.which("powershell.exe") or shutil.which("powershell")
    if not powershell:
        raise FileNotFoundError("Windows PowerShell is required to prepare MSIX logo assets.")
    assets = staging / "Assets"
    result = subprocess.run(
        [
            powershell, "-NoLogo", "-NoProfile", "-NonInteractive",
            "-ExecutionPolicy", "Bypass", "-File", str(assets_script),
            "-SourceImage", str(ROOT / "src-tauri" / "icons" / "icon.png"),
            "-OutputDirectory", str(assets),
        ],
        cwd=ROOT,
        check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"Could not generate MSIX logo assets (exit {result.returncode}).")

    makeappx = find_makeappx()
    output_dir.mkdir(parents=True, exist_ok=True)
    output = output_dir / f"GitManager_{version}_{architecture}.msix"
    if output.exists():
        output.unlink()
    command = [str(makeappx), "pack", "/d", str(staging), "/p", str(output), "/o"]
    result = subprocess.run(command, cwd=ROOT, check=False)
    if result.returncode != 0:
        raise RuntimeError(f"MakeAppx failed to create the Store MSIX (exit {result.returncode}).")
    if not output.is_file() or output.stat().st_size < 1024 * 1024:
        raise RuntimeError(f"MakeAppx produced a missing or unexpectedly small MSIX: {output}")
    return output


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--app-dir",
        type=Path,
        default=ROOT / "build" / "dist" / "windows-x64" / "app",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=ROOT / "build" / "dist" / "store" / "msix",
    )
    parser.add_argument("--platform", choices=tuple(ARCHITECTURES), default="x64")
    args = parser.parse_args()
    try:
        package = build_store_msix(args.app_dir, args.output_dir, args.platform)
    except (OSError, RuntimeError, ValueError, json.JSONDecodeError) as error:
        print(f"Could not build Microsoft Store MSIX: {error}", file=sys.stderr)
        return 1
    print(f"Created unsigned Microsoft Store MSIX: {package} ({package.stat().st_size:,} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
