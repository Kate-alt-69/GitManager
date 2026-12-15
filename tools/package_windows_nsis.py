#!/usr/bin/env python3
"""Build the standalone GitManager GPUI Windows NSIS installer (GitManager-Setup.exe).

Stages the current GPUI release binaries:
  - gitmanager.exe         (from gitmanager-ui)
  - gitmanager.server.exe  (from gitmanager-server)
  - core.exe               (from gitmanager-core-bin)
  - crash_helper.exe       (from crash-helper)
  - gitm.exe               (from gitm-cli)

Then compiles `installer/nsis/gitmanager.nsi` with `makensis` into:
  target/<profile>/bundle/nsis/GitManager-Setup.exe
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parent.parent
NSI_SCRIPT = REPO_ROOT / "installer" / "nsis" / "gitmanager.nsi"
ICON_PATH = REPO_ROOT / "src-tauri" / "icons" / "icon.ico"
LICENSE_PATH = REPO_ROOT / "LICENSE"

# Maps staged filename -> candidate built executable names inside target/<profile>/
BINARY_SPECS: list[tuple[str, tuple[str, ...]]] = [
	("gitmanager.exe", ("gitmanager.exe", "gitmanager-ui.exe")),
	("gitmanager.server.exe", ("gitmanager.server.exe", "gitmanager-server.exe")),
	("core.exe", ("core.exe", "gitmanager-core-bin.exe")),
	("crash_helper.exe", ("crash_helper.exe", "crash-helper.exe")),
	("gitm.exe", ("gitm.exe", "gitm-cli.exe")),
]


def read_workspace_version() -> str:
	cargo_toml = REPO_ROOT / "crates" / "gitmanager-ui" / "Cargo.toml"
	if cargo_toml.is_file():
		text = cargo_toml.read_text(encoding="utf-8")
		match = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
		if match:
			return match.group(1)
	return "0.1.0"


def find_makensis() -> Path | None:
	found = shutil.which("makensis") or shutil.which("makensis.exe")
	if found:
		return Path(found)
	candidates = [
		Path(os.environ.get("NSISDIR", "")) / "makensis.exe",
		Path(r"C:\Program Files (x86)\NSIS\makensis.exe"),
		Path(r"C:\Program Files\NSIS\makensis.exe"),
	]
	for cand in candidates:
		if cand.is_file():
			return cand
	return None


def resolve_built_binary(profile_dir: Path, candidates: tuple[str, ...]) -> Path | None:
	for name in candidates:
		direct = profile_dir / name
		if direct.is_file():
			return direct
	return None


def build_release_binaries(profile: str) -> None:
	cmd = [
		"cargo",
		"build",
		"-p",
		"gitmanager-ui",
		"-p",
		"gitmanager-server",
		"-p",
		"gitmanager-core-bin",
		"-p",
		"crash-helper",
		"-p",
		"gitm-cli",
	]
	if profile == "release":
		cmd.append("--release")
	print(f"[nsis] Building workspace binaries: {' '.join(cmd)}")
	subprocess.run(cmd, cwd=REPO_ROOT, check=True)


def stage_binaries(profile_dir: Path, staging_dir: Path) -> list[str]:
	staging_dir.mkdir(parents=True, exist_ok=True)
	missing: list[str] = []
	for dest_name, candidates in BINARY_SPECS:
		src = resolve_built_binary(profile_dir, candidates)
		if src is None:
			missing.append(f"{dest_name} (looked for {', '.join(candidates)})")
			continue
		shutil.copy2(src, staging_dir / dest_name)
	if ICON_PATH.is_file():
		shutil.copy2(ICON_PATH, staging_dir / "icon.ico")
	return missing


def main() -> int:
	parser = argparse.ArgumentParser(
		description="Package the standalone GitManager GPUI Windows NSIS installer."
	)
	parser.add_argument(
		"--profile",
		choices=("release", "debug"),
		default="release",
		help="Cargo target profile to package (default: release).",
	)
	parser.add_argument(
		"--build",
		action="store_true",
		help="Run cargo build for all 5 Windows binaries before staging.",
	)
	parser.add_argument(
		"--profile-dir",
		type=Path,
		default=None,
		help="Explicit directory containing compiled Windows binaries (overrides CARGO_TARGET_DIR/target/<profile>).",
	)
	parser.add_argument(
		"--out-file",
		type=Path,
		default=None,
		help="Explicit output path for GitManager-Setup.exe.",
	)
	parser.add_argument(
		"--validate-only",
		action="store_true",
		help="Validate script paths and NSIS template without compiling.",
	)
	args = parser.parse_args()

	if not NSI_SCRIPT.is_file():
		print(f"[nsis] Missing NSIS script: {NSI_SCRIPT}", file=sys.stderr)
		return 1
	if not LICENSE_PATH.is_file():
		print(f"[nsis] Missing LICENSE file: {LICENSE_PATH}", file=sys.stderr)
		return 1

	version = read_workspace_version()
	if args.profile_dir is not None:
		profile_dir = args.profile_dir.resolve()
	else:
		cargo_target_root = Path(os.environ.get("CARGO_TARGET_DIR") or (REPO_ROOT / "target"))
		profile_dir = cargo_target_root / args.profile
	nsis_out_dir = args.out_file.resolve().parent if args.out_file is not None else (profile_dir / "bundle" / "nsis")
	staging_dir = nsis_out_dir / "staging"
	out_exe = args.out_file.resolve() if args.out_file is not None else (nsis_out_dir / "GitManager-Setup.exe")

	if args.validate_only:
		print(f"[nsis] OK: script={NSI_SCRIPT} version={version} out={out_exe}")
		return 0

	if args.build:
		build_release_binaries(args.profile)

	missing = stage_binaries(profile_dir, staging_dir)
	if missing:
		print("[nsis] Missing compiled Windows binaries:", file=sys.stderr)
		for item in missing:
			print(f"  - {item}", file=sys.stderr)
		print("Run with --build on Windows first (or `cargo build --release`).", file=sys.stderr)
		return 2

	makensis = find_makensis()
	if makensis is None:
		print(
			"[nsis] makensis.exe was not found. Install NSIS with:\n"
			"  winget install --id NSIS.NSIS --exact",
			file=sys.stderr,
		)
		return 3

	nsis_out_dir.mkdir(parents=True, exist_ok=True)
	cmd = [
		str(makensis),
		f"/DVERSION={version}",
		f"/DSTAGING_DIR={staging_dir}",
		f"/DICON_PATH={ICON_PATH}",
		f"/DLICENSE_PATH={LICENSE_PATH}",
		f"/DOUTFILE={out_exe}",
		str(NSI_SCRIPT),
	]
	print(f"[nsis] Running: {' '.join(cmd)}")
	subprocess.run(cmd, cwd=REPO_ROOT, check=True)
	print(f"[nsis] Built installer: {out_exe}")
	return 0


if __name__ == "__main__":
	raise SystemExit(main())
