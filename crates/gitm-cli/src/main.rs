//! Fast thin frontend CLI + Windowing TUI for GitManager (`gitm.exe`).
//!
//! `gitm.exe` owns all user-facing terminal presentation (fast CLI dispatch and
//! the VS Code-style Commit Windowing TUI), while `core.exe` is the standalone
//! headless operational engine that drives both `gitm.exe` and `gitmanager.server`.

mod commit_tui;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

#[cfg(target_os = "windows")]
const CORE_CANDIDATES: &[&str] = &["core.exe", "gitmanager-core.exe"];
#[cfg(not(target_os = "windows"))]
const CORE_CANDIDATES: &[&str] = &["core", "gitmanager-core"];

#[cfg(target_os = "windows")]
const UI_CANDIDATES: &[&str] = &["gitmanager.exe", "gitmanager-ui.exe", "GitManager.exe"];
#[cfg(not(target_os = "windows"))]
const UI_CANDIDATES: &[&str] = &["gitmanager", "gitmanager-ui"];

fn main() -> ExitCode {
	match run() {
		Ok(code) => code,
		Err(error) => {
			eprintln!("gitm: {error}");
			ExitCode::from(1)
		}
	}
}

fn run() -> Result<ExitCode, String> {
	let args: Vec<String> = env::args().skip(1).collect();

	if let Some(first) = args.first().map(String::as_str) {
		match first {
			"--version" | "-V" | "version" => {
				let core_status = locate_sibling_or_path(CORE_CANDIDATES)
					.map(|p| p.display().to_string())
					.unwrap_or_else(|| "not found".to_string());
				let ui_status = locate_sibling_or_path(UI_CANDIDATES)
					.map(|p| p.display().to_string())
					.unwrap_or_else(|| "not installed".to_string());
				println!("gitm {} (frontend + TUI)", env!("CARGO_PKG_VERSION"));
				println!("  core engine : {core_status}");
				println!("  desktop ui  : {ui_status}");
				return Ok(ExitCode::SUCCESS);
			}
			"--help" | "-h" => {
				print_help();
				return Ok(ExitCode::SUCCESS);
			}
			"help" if args.len() == 1 => {
				print_help();
				return Ok(ExitCode::SUCCESS);
			}
			"commit" => {
				return handle_commit(&args[1..]);
			}
			_ => {}
		}
	}

	dispatch_to_core(&args)
}

/// Handles `gitm commit`:
/// - If `-m`/`--message` or `--cli` is passed (or non-TTY): runs headless via `core.exe commit`.
/// - If GitManager UI is installed alongside `gitm` (and `--tui` wasn't forced): opens the GPUI Mini Commit UI.
/// - Otherwise: opens the VS Code-style Commit Windowing TUI directly inside `gitm.exe` (backed by `core.exe`).
fn handle_commit(sub_args: &[String]) -> Result<ExitCode, String> {
	if sub_args.iter().any(|a| a == "-h" || a == "--help") {
		println!("gitm commit — Open GitManager Mini Commit UI or Windowing TUI");
		println!();
		println!("Usage:");
		println!("  gitm commit [--repo <path>]                 Open Mini Commit UI (or TUI if UI not installed)");
		println!("  gitm commit --tui [--repo <path>]           Open Commit Windowing TUI in terminal");
		println!("  gitm commit -m \"<message>\" [-a] [--repo <p>] Commit directly via core.exe");
		println!("  gitm commit --cli [--repo <path>]           Run non-interactive commit status via core.exe");
		return Ok(ExitCode::SUCCESS);
	}

	let force_cli = sub_args.iter().any(|a| {
		a == "--cli"
			|| a == "-m"
			|| a == "--message"
			|| a.starts_with("--message=")
			|| a.starts_with("-m=")
	});
	let force_tui = sub_args.iter().any(|a| a == "--tui");

	if force_cli {
		let mut forward = Vec::with_capacity(sub_args.len() + 1);
		forward.push("commit".to_string());
		for arg in sub_args {
			if arg != "--cli" {
				forward.push(arg.clone());
			}
		}
		return dispatch_to_core(&forward);
	}

	let repo_path = resolve_repo_target(sub_args)?;

	if !force_tui {
		if let Some(ui_exe) = locate_sibling_or_path(UI_CANDIDATES) {
			let target_arg = format!("--target=path:{}", repo_path.display());

			let mut cmd = Command::new(&ui_exe);
			cmd.args([
				"--mini",
				"--panel=commit-tool",
				&target_arg,
				"--set-size=860x560",
				"--spawn-location=center-screen",
			])
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::null());

			cmd.spawn().map_err(|error| {
				format!(
					"Could not launch GitManager Commit UI ({}): {error}",
					ui_exe.display()
				)
			})?;
			println!("Opened GitManager Mini Commit for {}", repo_path.display());
			return Ok(ExitCode::SUCCESS);
		}
	}

	// GitManager UI is not installed (or --tui was requested): launch the frontend Windowing TUI!
	if io::stdin().is_terminal() && io::stdout().is_terminal() {
		commit_tui::run_commit_tui(&repo_path)?;
		return Ok(ExitCode::SUCCESS);
	}

	// Non-interactive fallback
	dispatch_to_core(&["commit".to_string(), "--repo".to_string(), repo_path.to_string_lossy().to_string()])
}

/// Invokes `core.exe exec-task --stdin` with a structured JSON payload and returns
/// the decoded `data` object (used by `gitm.exe`'s TUI frontend).
pub(crate) fn call_core_task(payload: &serde_json::Value) -> Result<serde_json::Value, String> {
	let core_exe = locate_sibling_or_path(CORE_CANDIDATES).ok_or_else(|| {
		"Could not locate 'core.exe' alongside gitm or on PATH. Reinstall or rebuild GitManager.".to_string()
	})?;

	let encoded = serde_json::to_string(payload)
		.map_err(|error| format!("Could not encode core task payload: {error}"))?;

	let mut child = Command::new(&core_exe)
		.args(["exec-task", "--stdin"])
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.spawn()
		.map_err(|error| format!("Could not spawn core engine ({}): {error}", core_exe.display()))?;

	if let Some(mut stdin) = child.stdin.take() {
		stdin
			.write_all(encoded.as_bytes())
			.map_err(|error| format!("Could not send payload to core engine: {error}"))?;
	}

	let output = child
		.wait_with_output()
		.map_err(|error| format!("Failed waiting for core engine: {error}"))?;

	let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
	if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&stdout) {
		if parsed.get("ok").and_then(|v| v.as_bool()) == Some(true) {
			return Ok(parsed.get("data").cloned().unwrap_or(serde_json::Value::Null));
		}
		if let Some(err) = parsed.get("error").and_then(|v| v.as_str()) {
			return Err(err.to_string());
		}
	}

	let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
	if !stderr.is_empty() {
		Err(stderr)
	} else {
		Err(format!(
			"core engine exited with status {:?} without structured JSON output.",
			output.status.code()
		))
	}
}

/// Dispatches any operational command straight to `core.exe` with inherited stdio.
fn dispatch_to_core(args: &[String]) -> Result<ExitCode, String> {
	let core_exe = locate_sibling_or_path(CORE_CANDIDATES).ok_or_else(|| {
		"Could not locate 'core.exe' alongside gitm or on PATH. Reinstall or rebuild GitManager.".to_string()
	})?;

	let status = Command::new(&core_exe)
		.args(args)
		.stdin(Stdio::inherit())
		.stdout(Stdio::inherit())
		.stderr(Stdio::inherit())
		.status()
		.map_err(|error| format!("Could not run core engine ({}): {error}", core_exe.display()))?;

	Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

/// Resolves `--repo <path>` (or current directory) and walks upward to the Git repository root.
fn resolve_repo_target(args: &[String]) -> Result<PathBuf, String> {
	let explicit = extract_option(args, "--repo")
		.or_else(|| args.iter().find(|a| !a.starts_with('-')).map(String::as_str));
	let start = match explicit {
		Some(raw) => PathBuf::from(raw),
		None => env::current_dir().map_err(|e| format!("Could not determine working directory: {e}"))?,
	};
	let canonical = start.canonicalize().unwrap_or(start);

	let mut cursor = canonical.as_path();
	loop {
		if cursor.join(".git").exists() {
			return Ok(cursor.to_path_buf());
		}
		match cursor.parent() {
			Some(parent) if parent != cursor => cursor = parent,
			_ => break,
		}
	}
	Ok(canonical)
}

fn extract_option<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
	let prefix = format!("{flag}=");
	let mut idx = 0usize;
	while idx < args.len() {
		if let Some(val) = args[idx].strip_prefix(&prefix) {
			return Some(val);
		}
		if args[idx] == flag {
			return args.get(idx + 1).map(String::as_str);
		}
		idx += 1;
	}
	None
}

/// Searches for a sibling binary next to `gitm`, in its parent directory, or on `PATH`.
fn locate_sibling_or_path(candidates: &[&str]) -> Option<PathBuf> {
	if let Ok(self_exe) = env::current_exe() {
		if let Some(self_dir) = self_exe.parent() {
			for name in candidates {
				let direct = self_dir.join(name);
				if direct.is_file() {
					return Some(direct);
				}
			}
			if let Some(parent_dir) = self_dir.parent() {
				// Support split install layout:
				//   ...\kastrick's_software\software\gitmanager-cli\gitm.exe
				//   ...\kastrick's_software\software\gitmanager\gitmanager.exe
				let sibling_app_dir = parent_dir.join("gitmanager");
				for name in candidates {
					let sibling = sibling_app_dir.join(name);
					if sibling.is_file() {
						return Some(sibling);
					}
				}
				for name in candidates {
					let up = parent_dir.join(name);
					if up.is_file() {
						return Some(up);
					}
				}
			}
		}
	}

	#[cfg(target_os = "windows")]
	{
		let mut install_dirs = Vec::new();
		if let Some(local) = env::var_os("LOCALAPPDATA") {
			install_dirs.push(PathBuf::from(local).join("kastrick's_software").join("software").join("gitmanager"));
		}
		for env_key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
			if let Some(pf) = env::var_os(env_key) {
				install_dirs.push(PathBuf::from(pf).join("kastrick's_software").join("software").join("gitmanager"));
			}
		}
		for dir in install_dirs {
			for name in candidates {
				let cand = dir.join(name);
				if cand.is_file() {
					return Some(cand);
				}
			}
		}
	}

	if let Some(path_var) = env::var_os("PATH") {
		for dir in env::split_paths(&path_var) {
			for name in candidates {
				let candidate = dir.join(name);
				if candidate.is_file() {
					return Some(candidate);
				}
			}
		}
	}

	None
}

fn print_help() {
	println!("gitm {} — Fast GitManager CLI & TUI frontend (backed by core.exe)", env!("CARGO_PKG_VERSION"));
	println!();
	println!("Usage: gitm <command> [options]");
	println!();
	println!("Commands:");
	println!("  commit        Open Mini Commit UI (or Commit Windowing TUI if UI is not installed)");
	println!("  status        Show repository working tree and branch status");
	println!("  branch        List or inspect repository branches");
	println!("  log           Show commit history");
	println!("  backup        Capture a local or remote repository archive snapshot");
	println!("  backups       List available restore points");
	println!("  restore       Restore a repository archive snapshot");
	println!("  scan          Scan a directory for Git repositories");
	println!("  inspect       Inspect repository metadata");
	println!("  update        Check for or apply GitManager updates");
	println!("  cleaner       Run repository cleanup rules");
	println!("  cloud         Configure or sync cloud archive storage");
	println!("  tui           Launch the interactive terminal archive browser");
	println!("  version       Show gitm, core.exe, and desktop UI resolution");
	println!();
	println!("Run `gitm <command> --help` for command-specific options.");
}
