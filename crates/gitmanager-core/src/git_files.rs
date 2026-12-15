//! Helpers for inspecting and editing repository-level Git files
//! (`.gitignore`, `.gitmodules` / submodules, and local archive presence).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn git_command(repo_path: &Path) -> Command {
	let mut cmd = Command::new("git");
	cmd.current_dir(repo_path)
		.stdin(Stdio::null())
		.env("GIT_TERMINAL_PROMPT", "0");
	#[cfg(windows)]
	{
		cmd.creation_flags(CREATE_NO_WINDOW);
	}
	cmd
}

/// Returns true when the repository already contains a `.gitignore` file.
pub fn repo_has_gitignore(repo_path: &Path) -> bool {
	repo_path.join(".gitignore").is_file()
}

/// Returns true when the repository already contains a `.gitmodules` file.
pub fn repo_has_gitmodules(repo_path: &Path) -> bool {
	repo_path.join(".gitmodules").is_file()
}

/// Returns true when local archives have already been initialized for this repository.
pub fn repo_has_archive_setup(repo_path: &Path, archive_root: Option<&str>) -> bool {
	let Some(root_str) = archive_root.map(str::trim).filter(|s| !s.is_empty()) else {
		return false;
	};
	let root = Path::new(root_str);
	if !root.is_dir() {
		return false;
	}
	let repo_name = repo_path
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or_default()
		.to_ascii_lowercase();
	if repo_name.is_empty() {
		return false;
	}
	let Ok(entries) = fs::read_dir(root) else {
		return false;
	};
	for entry in entries.flatten() {
		let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
		if name == repo_name || name.starts_with(&format!("{repo_name}-")) {
			return true;
		}
	}
	false
}

/// Parsed `.gitignore` document for a local repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitIgnoreDocument {
	pub exists: bool,
	pub path: String,
	pub rules: Vec<String>,
	pub raw_content: String,
}

/// Loads `.gitignore` from `repo_path` if present, or returns an empty starter document.
pub fn load_gitignore(repo_path: &Path) -> Result<GitIgnoreDocument, String> {
	let file_path = repo_path.join(".gitignore");
	if !file_path.is_file() {
		return Ok(GitIgnoreDocument {
			exists: false,
			path: file_path.to_string_lossy().to_string(),
			rules: Vec::new(),
			raw_content: String::new(),
		});
	}
	let raw_content = fs::read_to_string(&file_path)
		.map_err(|err| format!("Could not read .gitignore: {err}"))?;
	let rules = extract_gitignore_rules(&raw_content);
	Ok(GitIgnoreDocument {
		exists: true,
		path: file_path.to_string_lossy().to_string(),
		rules,
		raw_content,
	})
}

/// Extracts active (non-empty, non-comment) ignore patterns from `.gitignore` text.
pub fn extract_gitignore_rules(content: &str) -> Vec<String> {
	content
		.lines()
		.map(str::trim)
		.filter(|line| !line.is_empty() && !line.starts_with('#'))
		.map(str::to_string)
		.collect()
}

/// Writes `.gitignore` content cleanly to `repo_path/.gitignore`.
pub fn save_gitignore(repo_path: &Path, content: &str) -> Result<GitIgnoreDocument, String> {
	if !repo_path.is_dir() {
		return Err(format!("Repository directory does not exist: {}", repo_path.display()));
	}
	let file_path = repo_path.join(".gitignore");
	let normalized = if content.is_empty() || content.ends_with('\n') {
		content.to_string()
	} else {
		format!("{content}\n")
	};
	fs::write(&file_path, &normalized)
		.map_err(|err| format!("Could not write .gitignore: {err}"))?;
	load_gitignore(repo_path)
}

/// Built-in starter `.gitignore` templates for quick setup.
pub fn gitignore_template(template_id: &str) -> &'static str {
	match template_id {
		"rust" => "# Rust / Cargo\n/target/\n**/*.rs.bk\n*.pdb\n",
		"node" => "# Node / TypeScript\nnode_modules/\ndist/\nbuild/\n.next/\n.env.local\nnpm-debug.log*\n",
		"python" => "# Python\n__pycache__/\n*.py[cod]\n.venv/\nvenv/\n.pytest_cache/\n.mypy_cache/\n",
		"general" => "# OS & Editor files\n.DS_Store\nThumbs.db\n.idea/\n.vscode/\n*.log\n.env\n",
		_ => "",
	}
}

/// Parsed `.gitmodules` submodule entry combined with local status.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitSubmoduleEntry {
	pub name: String,
	pub path: String,
	pub url: String,
	pub branch: Option<String>,
	pub commit: Option<String>,
	pub initialized: bool,
}

/// Loads all submodules declared in `.gitmodules` and enriches them with `git submodule status`.
pub fn load_submodules(repo_path: &Path) -> Result<Vec<GitSubmoduleEntry>, String> {
	let modules_path = repo_path.join(".gitmodules");
	if !modules_path.is_file() {
		return Ok(Vec::new());
	}
	let raw = fs::read_to_string(&modules_path)
		.map_err(|err| format!("Could not read .gitmodules: {err}"))?;
	let mut entries = parse_gitmodules(&raw);

	// Enrich with commit hash and initialization state from `git submodule status`.
	if let Ok(output) = git_command(repo_path)
		.args(["submodule", "status"])
		.output()
	{
		if output.status.success() {
			let stdout = String::from_utf8_lossy(&output.stdout);
			for line in stdout.lines() {
				if line.len() < 42 {
					continue;
				}
				let status_char = line.chars().next().unwrap_or(' ');
				let rest = line[1..].trim();
				let mut parts = rest.split_whitespace();
				let Some(sha) = parts.next() else {
					continue;
				};
				let Some(sub_path) = parts.next() else {
					continue;
				};
				let normalized = sub_path.replace('\\', "/");
				if let Some(entry) = entries
					.iter_mut()
					.find(|e| e.path.replace('\\', "/") == normalized)
				{
					entry.commit = Some(sha.chars().take(8).collect());
					entry.initialized = status_char != '-';
				}
			}
		}
	}

	Ok(entries)
}

/// Parses a standard `.gitmodules` INI-like file into entries.
pub fn parse_gitmodules(content: &str) -> Vec<GitSubmoduleEntry> {
	let mut entries = Vec::new();
	let mut current: Option<GitSubmoduleEntry> = None;

	for raw_line in content.lines() {
		let line = raw_line.trim();
		if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
			continue;
		}
		if line.starts_with("[submodule") && line.ends_with(']') {
			if let Some(entry) = current.take() {
				if !entry.path.is_empty() || !entry.url.is_empty() {
					entries.push(entry);
				}
			}
			let name = line
				.split('"')
				.nth(1)
				.unwrap_or("submodule")
				.trim()
				.to_string();
			current = Some(GitSubmoduleEntry {
				name,
				path: String::new(),
				url: String::new(),
				branch: None,
				commit: None,
				initialized: false,
			});
			continue;
		}
		if let Some(entry) = current.as_mut() {
			if let Some((k, v)) = line.split_once('=') {
				let key = k.trim().to_ascii_lowercase();
				let val = v.trim().to_string();
				match key.as_str() {
					"path" => entry.path = val,
					"url" => entry.url = val,
					"branch" => entry.branch = if val.is_empty() { None } else { Some(val) },
					_ => {}
				}
			}
		}
	}

	if let Some(entry) = current {
		if !entry.path.is_empty() || !entry.url.is_empty() {
			entries.push(entry);
		}
	}
	entries
}

/// Adds a Git submodule via `git submodule add`.
pub fn add_submodule(
	repo_path: &Path,
	url: &str,
	target_path: &str,
	branch: Option<&str>,
) -> Result<String, String> {
	let url = url.trim();
	let target_path = target_path.trim();
	if url.is_empty() {
		return Err("Submodule repository URL is required.".to_string());
	}
	if target_path.is_empty() {
		return Err("Submodule destination path is required.".to_string());
	}
	let mut cmd = git_command(repo_path);
	cmd.args(["submodule", "add"]);
	if let Some(b) = branch.map(str::trim).filter(|b| !b.is_empty()) {
		cmd.args(["-b", b]);
	}
	cmd.args([url, target_path]);
	let output = cmd
		.output()
		.map_err(|err| format!("Could not launch git submodule add: {err}"))?;
	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
		return Err(if stderr.is_empty() {
			"git submodule add failed.".to_string()
		} else {
			stderr
		});
	}
	Ok(format!("Added submodule at {target_path}"))
}

/// Runs `git submodule sync --recursive` followed by `git submodule update --init --recursive`.
pub fn sync_and_update_submodules(repo_path: &Path) -> Result<String, String> {
	let sync_out = git_command(repo_path)
		.args(["submodule", "sync", "--recursive"])
		.output()
		.map_err(|err| format!("Could not run git submodule sync: {err}"))?;
	if !sync_out.status.success() {
		let stderr = String::from_utf8_lossy(&sync_out.stderr).trim().to_string();
		return Err(if stderr.is_empty() {
			"git submodule sync failed.".to_string()
		} else {
			stderr
		});
	}
	let update_out = git_command(repo_path)
		.args(["submodule", "update", "--init", "--recursive"])
		.output()
		.map_err(|err| format!("Could not run git submodule update: {err}"))?;
	if !update_out.status.success() {
		let stderr = String::from_utf8_lossy(&update_out.stderr).trim().to_string();
		return Err(if stderr.is_empty() {
			"git submodule update failed.".to_string()
		} else {
			stderr
		});
	}
	Ok("Submodules synced and updated.".to_string())
}

/// Removes a submodule cleanly (`git submodule deinit -f` + `git rm -f` + `.git/modules/<path>` cleanup).
pub fn remove_submodule(repo_path: &Path, sub_path: &str) -> Result<String, String> {
	let sub_path = sub_path.trim();
	if sub_path.is_empty() {
		return Err("Submodule path is required.".to_string());
	}
	let _ = git_command(repo_path)
		.args(["submodule", "deinit", "-f", "--", sub_path])
		.output();
	let rm_out = git_command(repo_path)
		.args(["rm", "-f", "--", sub_path])
		.output()
		.map_err(|err| format!("Could not run git rm on submodule: {err}"))?;
	if !rm_out.status.success() {
		let stderr = String::from_utf8_lossy(&rm_out.stderr).trim().to_string();
		return Err(if stderr.is_empty() {
			format!("Could not remove submodule {sub_path}.")
		} else {
			stderr
		});
	}
	let module_meta = PathBuf::from(repo_path)
		.join(".git")
		.join("modules")
		.join(sub_path);
	if module_meta.exists() {
		let _ = fs::remove_dir_all(&module_meta);
	}
	Ok(format!("Removed submodule {sub_path}"))
}
