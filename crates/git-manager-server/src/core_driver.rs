//! Operational bridge through which `gitmanager.server` tasks `core.exe`.
//!
//! `core.exe` is the standalone HEAD of operation shared by both `gitm.exe`
//! (CLI frontend) and `gitmanager.server` (UI background coordinator).

use crate::process_utils::hidden_command;
use std::env;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;

#[cfg(target_os = "windows")]
const CORE_CANDIDATES: &[&str] = &["core.exe", "gitmanager-core.exe"];
#[cfg(not(target_os = "windows"))]
const CORE_CANDIDATES: &[&str] = &["core", "gitmanager-core"];

/// Resolves the sibling `core.exe` operational engine beside `gitmanager.server`.
pub fn locate_core_executable() -> Option<PathBuf> {
	if let Ok(self_exe) = env::current_exe() {
		if let Some(dir) = self_exe.parent() {
			for name in CORE_CANDIDATES {
				let direct = dir.join(name);
				if direct.is_file() {
					return Some(direct);
				}
			}
			if let Some(parent) = dir.parent() {
				for name in CORE_CANDIDATES {
					let up = parent.join(name);
					if up.is_file() {
						return Some(up);
					}
				}
			}
		}
	}

	if let Some(path_var) = env::var_os("PATH") {
		for dir in env::split_paths(&path_var) {
			for name in CORE_CANDIDATES {
				let candidate = dir.join(name);
				if candidate.is_file() {
					return Some(candidate);
				}
			}
		}
	}

	None
}

/// Tasks `core.exe exec-task --stdin` with a structured JSON operation request
/// and returns the decoded `data` payload on success.
pub fn execute_core_task(payload: &serde_json::Value) -> Result<serde_json::Value, String> {
	let core_exe = locate_core_executable().ok_or_else(|| {
		"Could not locate core.exe operational engine beside gitmanager.server.".to_string()
	})?;

	let encoded = serde_json::to_string(payload)
		.map_err(|error| format!("Could not encode core task request: {error}"))?;

	let mut command = hidden_command(&core_exe);
	let mut child = command
		.args(["exec-task", "--stdin"])
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.spawn()
		.map_err(|error| format!("Could not spawn core.exe ({}): {error}", core_exe.display()))?;

	if let Some(mut stdin) = child.stdin.take() {
		stdin
			.write_all(encoded.as_bytes())
			.map_err(|error| format!("Could not write task payload to core.exe: {error}"))?;
	}

	let output = child
		.wait_with_output()
		.map_err(|error| format!("Failed waiting for core.exe task output: {error}"))?;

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
			"core.exe exited with status {:?} without a structured JSON payload.",
			output.status.code()
		))
	}
}
