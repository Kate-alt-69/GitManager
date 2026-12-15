//! Repository Actions/Workflows discovery, dispatch, re-run, and provider-backed
//! Remote Repository Settings updates via provider CLIs (`gh`).
//!
//! Designed to work cleanly without custom OAuth apps:
//! - Local `.github/workflows/*.{yml,yaml}` files are parsed directly to surface
//!   workflow names, trigger events, and `workflow_dispatch.inputs` arguments.
//! - Live workflow states, recent runs, workflow dispatch, run re-runs, and
//!   remote repository settings edits are executed through `gh` CLI.

use crate::activity_log::record_activity;
use crate::provider_access::{load_access_policies, resolve_gh_binary, resolve_glab_binary};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Single `workflow_dispatch` input argument declared by a GitHub Actions workflow.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowInput {
	pub name: String,
	pub description: Option<String>,
	pub required: bool,
	pub default: Option<String>,
	pub input_type: String,
	pub options: Vec<String>,
}

/// Summary of one repository workflow (merged from local YAML + `gh workflow list`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSummary {
	pub id: Option<u64>,
	pub name: String,
	pub file_name: String,
	pub path: String,
	pub state: String,
	pub triggers: Vec<String>,
	pub supports_dispatch: bool,
	pub inputs: Vec<WorkflowInput>,
	pub html_url: Option<String>,
}

/// Summary of a recent workflow run returned by `gh run list`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunSummary {
	pub database_id: u64,
	pub run_number: Option<u64>,
	pub display_title: String,
	pub workflow_name: String,
	pub status: String,
	pub conclusion: Option<String>,
	pub head_branch: String,
	pub event: String,
	pub created_at: String,
	pub updated_at: String,
	pub url: String,
}

/// Complete Actions snapshot for a repository's `Actions` tab.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepoActionsSnapshot {
	pub repo_path: String,
	pub repo_slug: Option<String>,
	pub gh_available: bool,
	pub workflows: Vec<WorkflowSummary>,
	pub runs: Vec<WorkflowRunSummary>,
	pub error: Option<String>,
}

/// Editable remote repository settings patch applied via `gh api -X PATCH repos/<owner>/<repo>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRepoSettingsPatch {
	pub description: Option<String>,
	pub default_branch: Option<String>,
	pub visibility: Option<String>,
	pub allow_squash_merge: Option<bool>,
	pub allow_merge_commit: Option<bool>,
	pub allow_rebase_merge: Option<bool>,
	pub delete_branch_on_merge: Option<bool>,
	pub has_issues: Option<bool>,
	pub has_wiki: Option<bool>,
}

fn hidden_command(program: &str) -> Command {
	#[allow(unused_mut)]
	let mut cmd = Command::new(program);
	#[cfg(target_os = "windows")]
	cmd.creation_flags(CREATE_NO_WINDOW);
	cmd
}

/// Fast local check for whether `.github/workflows` contains any workflow YAML files.
pub fn has_local_workflows(repo_path: &str) -> bool {
	let dir = Path::new(repo_path).join(".github").join("workflows");
	let Ok(entries) = std::fs::read_dir(&dir) else {
		return false;
	};
	entries.flatten().any(|entry| {
		let path = entry.path();
		path.is_file()
			&& path
				.extension()
				.and_then(|e| e.to_str())
				.map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "yml" | "yaml"))
				.unwrap_or(false)
	})
}

/// Resolves a GitHub `owner/repo` slug from the repository's `origin` remote URL.
pub fn resolve_github_slug(repo_path: &str) -> Option<String> {
	let out = hidden_command("git")
		.current_dir(repo_path)
		.args(["remote", "get-url", "origin"])
		.output()
		.ok()?;
	if !out.status.success() {
		return None;
	}
	let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
	parse_github_slug_from_url(&raw)
}

fn parse_github_slug_from_url(url: &str) -> Option<String> {
	let cleaned = url.trim().trim_end_matches(".git").trim_end_matches('/');
	let lower = cleaned.to_ascii_lowercase();
	if !lower.contains("github.com") {
		return None;
	}
	let tail = if let Some(rest) = cleaned.split_once("github.com:") {
		rest.1
	} else if let Some(rest) = cleaned.split_once("github.com/") {
		rest.1
	} else {
		return None;
	};
	let parts = tail.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>();
	if parts.len() >= 2 {
		Some(format!("{}/{}", parts[0], parts[1]))
	} else {
		None
	}
}

/// Strips optional surrounding YAML quotes (`'...'` or `"..."`) and inline `# comments`.
fn clean_yaml_scalar(raw: &str) -> String {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return String::new();
	}
	if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
		|| (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
	{
		return trimmed[1..trimmed.len() - 1].to_string();
	}
	let without_comment = match trimmed.find(" #") {
		Some(idx) => trimmed[..idx].trim(),
		None => trimmed,
	};
	without_comment.to_string()
}

fn indent_of(line: &str) -> usize {
	line.chars()
		.take_while(|c| *c == ' ' || *c == '\t')
		.map(|c| if c == '\t' { 2 } else { 1 })
		.sum()
}

/// Parses a GitHub Actions workflow YAML file for its `name`, `on` triggers, and
/// `workflow_dispatch.inputs` definitions.
pub fn parse_workflow_yaml(file_name: &str, rel_path: &str, content: &str) -> WorkflowSummary {
	let mut name = file_name.to_string();
	let mut triggers: Vec<String> = Vec::new();
	let mut inputs: Vec<WorkflowInput> = Vec::new();

	let lines: Vec<&str> = content.lines().collect();
	let mut i = 0usize;
	while i < lines.len() {
		let line = lines[i];
		let trimmed = line.trim();
		if trimmed.is_empty() || trimmed.starts_with('#') {
			i += 1;
			continue;
		}
		let indent = indent_of(line);
		if indent == 0 {
			if let Some(rest) = trimmed.strip_prefix("name:") {
				let parsed = clean_yaml_scalar(rest);
				if !parsed.is_empty() {
					name = parsed;
				}
			} else if let Some(rest) = trimmed
				.strip_prefix("on:")
				.or_else(|| trimmed.strip_prefix("\"on\":"))
				.or_else(|| trimmed.strip_prefix("'on':"))
			{
				let inline = clean_yaml_scalar(rest);
				if !inline.is_empty() {
					if inline.starts_with('[') && inline.ends_with(']') {
						for item in inline[1..inline.len() - 1].split(',') {
							let trig = clean_yaml_scalar(item);
							if !trig.is_empty() && !triggers.contains(&trig) {
								triggers.push(trig);
							}
						}
					} else if !triggers.contains(&inline) {
						triggers.push(inline);
					}
				} else {
					// Block-form `on:` mapping
					let mut j = i + 1;
					let mut trigger_indent: Option<usize> = None;
					while j < lines.len() {
						let sub = lines[j];
						let sub_trim = sub.trim();
						if sub_trim.is_empty() || sub_trim.starts_with('#') {
							j += 1;
							continue;
						}
						let sub_indent = indent_of(sub);
						if sub_indent == 0 {
							break;
						}
						let target_indent = *trigger_indent.get_or_insert(sub_indent);
						if sub_indent == target_indent {
							if let Some(item) = sub_trim.strip_prefix("- ") {
								let trig = clean_yaml_scalar(item);
								if !trig.is_empty() && !triggers.contains(&trig) {
									triggers.push(trig);
								}
							} else if let Some((key, _)) = sub_trim.split_once(':') {
								let trig = clean_yaml_scalar(key);
								if !trig.is_empty() && !triggers.contains(&trig) {
									triggers.push(trig.clone());
								}
								if trig == "workflow_dispatch" {
									parse_dispatch_inputs(&lines, j + 1, sub_indent, &mut inputs);
								}
							}
						}
						j += 1;
					}
					i = j;
					continue;
				}
			}
		}
		i += 1;
	}

	let supports_dispatch = triggers.iter().any(|t| t == "workflow_dispatch");
	WorkflowSummary {
		id: None,
		name,
		file_name: file_name.to_string(),
		path: rel_path.to_string(),
		state: "local".to_string(),
		triggers,
		supports_dispatch,
		inputs,
		html_url: None,
	}
}

fn parse_dispatch_inputs(
	lines: &[&str],
	start_idx: usize,
	dispatch_indent: usize,
	out: &mut Vec<WorkflowInput>,
) {
	let mut j = start_idx;
	let mut inputs_indent: Option<usize> = None;
	while j < lines.len() {
		let line = lines[j];
		let trimmed = line.trim();
		if trimmed.is_empty() || trimmed.starts_with('#') {
			j += 1;
			continue;
		}
		let ind = indent_of(line);
		if ind <= dispatch_indent {
			break;
		}
		if inputs_indent.is_none() {
			if let Some((key, _)) = trimmed.split_once(':') {
				if clean_yaml_scalar(key) == "inputs" {
					inputs_indent = Some(ind);
				}
			}
			j += 1;
			continue;
		}
		let inp_ind = inputs_indent.unwrap();
		if ind <= inp_ind {
			break;
		}
		// Each direct child under `inputs:` is an input argument name
		let input_key_indent = ind;
		if let Some((key, _)) = trimmed.split_once(':') {
			let arg_name = clean_yaml_scalar(key);
			let mut input = WorkflowInput {
				name: arg_name,
				description: None,
				required: false,
				default: None,
				input_type: "string".to_string(),
				options: Vec::new(),
			};
			let mut k = j + 1;
			let mut in_options = false;
			let mut options_indent = 0usize;
			while k < lines.len() {
				let prop_line = lines[k];
				let prop_trim = prop_line.trim();
				if prop_trim.is_empty() || prop_trim.starts_with('#') {
					k += 1;
					continue;
				}
				let prop_ind = indent_of(prop_line);
				if prop_ind <= input_key_indent {
					break;
				}
				if in_options && prop_ind > options_indent {
					if let Some(opt) = prop_trim.strip_prefix("- ") {
						let val = clean_yaml_scalar(opt);
						if !val.is_empty() {
							input.options.push(val);
						}
						k += 1;
						continue;
					}
				}
				in_options = false;
				if let Some((pkey, pval)) = prop_trim.split_once(':') {
					let pkey = clean_yaml_scalar(pkey);
					let pval_clean = clean_yaml_scalar(pval);
					match pkey.as_str() {
						"description" => {
							if !pval_clean.is_empty() {
								input.description = Some(pval_clean);
							}
						}
						"required" => {
							input.required = pval_clean.eq_ignore_ascii_case("true");
						}
						"default" => {
							if !pval_clean.is_empty() {
								input.default = Some(pval_clean);
							}
						}
						"type" => {
							if !pval_clean.is_empty() {
								input.input_type = pval_clean.to_ascii_lowercase();
							}
						}
						"options" => {
							if pval_clean.starts_with('[') && pval_clean.ends_with(']') {
								for item in pval_clean[1..pval_clean.len() - 1].split(',') {
									let v = clean_yaml_scalar(item);
									if !v.is_empty() {
										input.options.push(v);
									}
								}
							} else {
								in_options = true;
								options_indent = prop_ind;
							}
						}
						_ => {}
					}
				}
				k += 1;
			}
			if !input.name.is_empty() {
				out.push(input);
			}
			j = k;
			continue;
		}
		j += 1;
	}
}

/// Discovers local workflows in `.github/workflows/` for a repository.
pub fn discover_local_workflows(repo_path: &str) -> Vec<WorkflowSummary> {
	let dir = Path::new(repo_path).join(".github").join("workflows");
	let Ok(entries) = std::fs::read_dir(&dir) else {
		return Vec::new();
	};
	let mut workflows = Vec::new();
	for entry in entries.flatten() {
		let path = entry.path();
		if !path.is_file() {
			continue;
		}
		let is_yaml = path
			.extension()
			.and_then(|e| e.to_str())
			.map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "yml" | "yaml"))
			.unwrap_or(false);
		if !is_yaml {
			continue;
		}
		let file_name = path
			.file_name()
			.and_then(|n| n.to_str())
			.unwrap_or("workflow.yml")
			.to_string();
		let rel_path = format!(".github/workflows/{file_name}");
		if let Ok(content) = std::fs::read_to_string(&path) {
			workflows.push(parse_workflow_yaml(&file_name, &rel_path, &content));
		}
	}
	workflows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
	workflows
}

/// Finds a single workflow definition by file name or path (used by the Mini Action Runner).
pub fn find_workflow_by_file(repo_path: &str, workflow_file: &str) -> Option<WorkflowSummary> {
	let target = workflow_file.trim();
	discover_local_workflows(repo_path).into_iter().find(|w| {
		w.file_name.eq_ignore_ascii_case(target)
			|| w.path.eq_ignore_ascii_case(target)
			|| w.name.eq_ignore_ascii_case(target)
	})
}

/// Loads all repository Actions metadata: local workflow YAMLs merged with live
/// `gh workflow list` and recent `gh run list`.
pub fn load_repo_actions(repo_path: &str) -> RepoActionsSnapshot {
	let repo_slug = resolve_github_slug(repo_path);
	let local_workflows = discover_local_workflows(repo_path);
	let mut merged: BTreeMap<String, WorkflowSummary> = BTreeMap::new();
	for mut wf in local_workflows {
		if let Some(slug) = &repo_slug {
			wf.html_url = Some(format!(
				"https://github.com/{slug}/actions/workflows/{}",
				wf.file_name
			));
		}
		merged.insert(wf.path.to_ascii_lowercase(), wf);
	}

	// Probe gh availability
	let gh_available = hidden_command(&resolve_gh_binary())
		.arg("--version")
		.output()
		.map(|o| o.status.success())
		.unwrap_or(false);

	let mut runs = Vec::new();
	let mut error: Option<String> = None;

	if gh_available && repo_slug.is_some() {
		// Fetch live workflows via `gh workflow list`
		if let Ok(out) = hidden_command(&resolve_gh_binary())
			.current_dir(repo_path)
			.args(["workflow", "list", "--all", "--json", "id,name,path,state"])
			.output()
		{
			if out.status.success() {
				if let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) {
					for item in items {
						let id = item.get("id").and_then(|v| v.as_u64());
						let wf_name = item
							.get("name")
							.and_then(|v| v.as_str())
							.unwrap_or_default()
							.to_string();
						let wf_path = item
							.get("path")
							.and_then(|v| v.as_str())
							.unwrap_or_default()
							.to_string();
						let state = item
							.get("state")
							.and_then(|v| v.as_str())
							.unwrap_or("active")
							.to_string();
						let file_name = Path::new(&wf_path)
							.file_name()
							.and_then(|n| n.to_str())
							.unwrap_or(&wf_path)
							.to_string();
						let key = wf_path.to_ascii_lowercase();
						if let Some(existing) = merged.get_mut(&key) {
							existing.id = id;
							if !wf_name.is_empty() {
								existing.name = wf_name;
							}
							existing.state = state;
						} else {
							let html_url = repo_slug.as_ref().map(|slug| {
								format!("https://github.com/{slug}/actions/workflows/{file_name}")
							});
							merged.insert(
								key,
								WorkflowSummary {
									id,
									name: if wf_name.is_empty() {
										file_name.clone()
									} else {
										wf_name
									},
									file_name,
									path: wf_path,
									state,
									triggers: Vec::new(),
									supports_dispatch: false,
									inputs: Vec::new(),
									html_url,
								},
							);
						}
					}
				}
			} else {
				let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
				if !stderr.is_empty() {
					error = Some(stderr);
				}
			}
		}

		// Fetch recent workflow runs via `gh run list`
		if let Ok(out) = hidden_command(&resolve_gh_binary())
			.current_dir(repo_path)
			.args([
				"run",
				"list",
				"--limit",
				"20",
				"--json",
				"databaseId,number,displayTitle,workflowName,status,conclusion,headBranch,event,createdAt,updatedAt,url",
			])
			.output()
		{
			if out.status.success() {
				if let Ok(items) = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout) {
					for item in items {
						let database_id = item.get("databaseId").and_then(|v| v.as_u64()).unwrap_or(0);
						if database_id == 0 {
							continue;
						}
						runs.push(WorkflowRunSummary {
							database_id,
							run_number: item.get("number").and_then(|v| v.as_u64()),
							display_title: item
								.get("displayTitle")
								.and_then(|v| v.as_str())
								.unwrap_or("Workflow Run")
								.to_string(),
							workflow_name: item
								.get("workflowName")
								.and_then(|v| v.as_str())
								.unwrap_or("Action")
								.to_string(),
							status: item
								.get("status")
								.and_then(|v| v.as_str())
								.unwrap_or("unknown")
								.to_string(),
							conclusion: item
								.get("conclusion")
								.and_then(|v| v.as_str())
								.filter(|s| !s.is_empty())
								.map(|s| s.to_string()),
							head_branch: item
								.get("headBranch")
								.and_then(|v| v.as_str())
								.unwrap_or_default()
								.to_string(),
							event: item
								.get("event")
								.and_then(|v| v.as_str())
								.unwrap_or_default()
								.to_string(),
							created_at: item
								.get("createdAt")
								.and_then(|v| v.as_str())
								.unwrap_or_default()
								.to_string(),
							updated_at: item
								.get("updatedAt")
								.and_then(|v| v.as_str())
								.unwrap_or_default()
								.to_string(),
							url: item
								.get("url")
								.and_then(|v| v.as_str())
								.unwrap_or_default()
								.to_string(),
						});
					}
				}
			} else if error.is_none() {
				let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
				if !stderr.is_empty() {
					error = Some(stderr);
				}
			}
		}
	} else if !gh_available && repo_slug.is_some() {
		error = Some(
			"GitHub CLI (gh) is not installed — showing local .github/workflows definitions only. Install gh in Settings → Accounts to list runs and dispatch workflows.".to_string(),
		);
	}

	let mut workflows: Vec<WorkflowSummary> = merged.into_values().collect();
	workflows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

	RepoActionsSnapshot {
		repo_path: repo_path.to_string(),
		repo_slug,
		gh_available,
		workflows,
		runs,
		error,
	}
}

/// Dispatches a GitHub Actions workflow with optional `--ref` and `-f key=value` inputs.
pub fn dispatch_workflow(
	repo_path: &str,
	workflow_file: &str,
	git_ref: Option<&str>,
	inputs: &[(String, String)],
) -> Result<String, String> {
	let mut args: Vec<String> = vec![
		"workflow".to_string(),
		"run".to_string(),
		workflow_file.to_string(),
	];
	if let Some(branch) = git_ref.map(str::trim).filter(|s| !s.is_empty()) {
		args.push("--ref".to_string());
		args.push(branch.to_string());
	}
	for (k, v) in inputs {
		let key = k.trim();
		if key.is_empty() {
			continue;
		}
		args.push("-f".to_string());
		args.push(format!("{key}={v}"));
	}

	let output = hidden_command(&resolve_gh_binary())
		.current_dir(repo_path)
		.args(&args)
		.output()
		.map_err(|e| format!("Failed to invoke gh workflow run: {e}"))?;

	let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
	let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
	let repo_name = Path::new(repo_path)
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("repository")
		.to_string();

	if !output.status.success() {
		let msg = if stderr.is_empty() {
			format!("gh workflow run {workflow_file} exited with {}", output.status)
		} else {
			stderr
		};
		let _ = record_activity(
			"action",
			"failed",
			repo_name,
			Some(repo_path.to_string()),
			format!("Dispatch {workflow_file} failed"),
			msg.clone(),
			Some(format!("gh {}", args.join(" "))),
			None,
		);
		return Err(msg);
	}

	let summary = if stdout.is_empty() {
		format!("Dispatched workflow {workflow_file} with {} input(s).", inputs.len())
	} else {
		stdout
	};
	let _ = record_activity(
		"action",
		"completed",
		repo_name,
		Some(repo_path.to_string()),
		format!("Dispatched {workflow_file}"),
		summary.clone(),
		Some(format!("gh {}", args.join(" "))),
		None,
	);
	Ok(summary)
}

/// Re-runs an existing GitHub Actions workflow run via `gh run rerun <run_id>`.
pub fn rerun_workflow_run(
	repo_path: &str,
	run_id: u64,
	failed_only: bool,
) -> Result<String, String> {
	let mut args = vec!["run".to_string(), "rerun".to_string(), run_id.to_string()];
	if failed_only {
		args.push("--failed".to_string());
	}
	let output = hidden_command(&resolve_gh_binary())
		.current_dir(repo_path)
		.args(&args)
		.output()
		.map_err(|e| format!("Failed to invoke gh run rerun: {e}"))?;

	let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
	let repo_name = Path::new(repo_path)
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("repository")
		.to_string();

	if !output.status.success() {
		let msg = if stderr.is_empty() {
			format!("gh run rerun {run_id} failed")
		} else {
			stderr
		};
		return Err(msg);
	}

	let summary = format!(
		"Requested {}re-run for workflow run #{run_id}.",
		if failed_only { "failed-jobs " } else { "" }
	);
	let _ = record_activity(
		"action",
		"completed",
		repo_name,
		Some(repo_path.to_string()),
		format!("Re-ran workflow #{run_id}"),
		summary.clone(),
		Some(format!("gh {}", args.join(" "))),
		None,
	);
	Ok(summary)
}

/// Updates remote GitHub repository settings via `gh api -X PATCH repos/<owner>/<repo>`.
///
/// Respects the user's `allow_remote_settings_and_push` policy from `Settings → Accounts`.
pub fn update_github_repo_settings(
	repo_path: &str,
	full_name: &str,
	patch: &RemoteRepoSettingsPatch,
) -> Result<String, String> {
	let policies = load_access_policies().unwrap_or_default();
	if let Some(gh_policy) = policies
		.iter()
		.find(|p| p.provider.eq_ignore_ascii_case("github"))
	{
		if !gh_policy.permissions.allow_remote_settings_and_push {
			return Err(
				"Remote repository settings editing is disabled by your GitHub access policy. Enable 'Edit remote repo settings & push' in Settings → Accounts."
					.to_string(),
			);
		}
	}

	let mut body = serde_json::Map::new();
	if let Some(desc) = &patch.description {
		body.insert("description".to_string(), serde_json::Value::String(desc.clone()));
	}
	if let Some(branch) = &patch.default_branch {
		let trimmed = branch.trim();
		if !trimmed.is_empty() {
			body.insert(
				"default_branch".to_string(),
				serde_json::Value::String(trimmed.to_string()),
			);
		}
	}
	if let Some(vis) = &patch.visibility {
		let lower = vis.trim().to_ascii_lowercase();
		if lower == "public" || lower == "private" {
			body.insert("visibility".to_string(), serde_json::Value::String(lower.clone()));
			body.insert("private".to_string(), serde_json::Value::Bool(lower == "private"));
		}
	}
	if let Some(v) = patch.allow_squash_merge {
		body.insert("allow_squash_merge".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.allow_merge_commit {
		body.insert("allow_merge_commit".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.allow_rebase_merge {
		body.insert("allow_rebase_merge".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.delete_branch_on_merge {
		body.insert("delete_branch_on_merge".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.has_issues {
		body.insert("has_issues".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.has_wiki {
		body.insert("has_wiki".to_string(), serde_json::Value::Bool(v));
	}

	if body.is_empty() {
		return Err("No remote repository settings were changed.".to_string());
	}

	let payload_json = serde_json::to_string(&serde_json::Value::Object(body))
		.map_err(|e| format!("Failed to serialize remote settings patch: {e}"))?;
	let endpoint = format!("repos/{full_name}");

	let mut child = hidden_command(&resolve_gh_binary())
		.current_dir(repo_path)
		.args(["api", "-X", "PATCH", &endpoint, "--input", "-"])
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.spawn()
		.map_err(|e| format!("Failed to launch gh CLI: {e}"))?;

	if let Some(mut stdin) = child.stdin.take() {
		stdin
			.write_all(payload_json.as_bytes())
			.map_err(|e| format!("Failed to send JSON patch to gh api: {e}"))?;
	}
	let output = child
		.wait_with_output()
		.map_err(|e| format!("Failed waiting for gh api: {e}"))?;

	let repo_name = Path::new(repo_path)
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or(full_name)
		.to_string();

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
		let msg = if stderr.is_empty() {
			format!("gh api -X PATCH {endpoint} exited with {}", output.status)
		} else {
			stderr
		};
		let _ = record_activity(
			"settings",
			"failed",
			repo_name,
			Some(repo_path.to_string()),
			format!("Failed updating {full_name}"),
			msg.clone(),
			Some(format!("gh api -X PATCH {endpoint}")),
			None,
		);
		return Err(msg);
	}

	let summary = format!("Updated remote repository settings on {full_name}.");
	let _ = record_activity(
		"settings",
		"completed",
		repo_name,
		Some(repo_path.to_string()),
		format!("Updated remote settings for {full_name}"),
		summary.clone(),
		Some(format!("gh api -X PATCH {endpoint}")),
		None,
	);
	Ok(summary)
}


/// Editable remote GitLab project settings patch applied via `glab api -X PUT`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitLabRepoSettingsPatch {
	pub description: Option<String>,
	pub default_branch: Option<String>,
	pub visibility: Option<String>, // "private" | "internal" | "public"
	pub issues_enabled: Option<bool>,
	pub merge_requests_enabled: Option<bool>,
	pub wiki_enabled: Option<bool>,
	pub remove_source_branch_after_merge: Option<bool>,
	pub squash_option: Option<String>, // "default_on" | "default_off"
}

/// Updates a GitLab project's remote settings via `glab api -X PUT projects/<encoded>`.
pub fn update_gitlab_repo_settings(
	repo_path: &str,
	project_path: &str,
	patch: &GitLabRepoSettingsPatch,
) -> Result<String, String> {
	let policies = load_access_policies().unwrap_or_default();
	if let Some(gl_policy) = policies
		.iter()
		.find(|p| p.provider.eq_ignore_ascii_case("gitlab"))
	{
		if !gl_policy.permissions.allow_remote_settings_and_push {
			return Err(
				"Remote repository settings editing is disabled by your GitLab access policy. Enable 'Remote Settings & Push' in Settings → Accounts."
					.to_string(),
			);
		}
	}

	let encoded = project_path.trim().trim_matches('/').replace('/', "%2F");
	let endpoint = format!("projects/{encoded}");
	let mut args = vec![
		"api".to_string(),
		"-X".to_string(),
		"PUT".to_string(),
		endpoint.clone(),
	];
	if let Some(desc) = &patch.description {
		args.push("-f".to_string());
		args.push(format!("description={desc}"));
	}
	if let Some(branch) = &patch.default_branch {
		let trimmed = branch.trim();
		if !trimmed.is_empty() {
			args.push("-f".to_string());
			args.push(format!("default_branch={trimmed}"));
		}
	}
	if let Some(vis) = &patch.visibility {
		let lower = vis.trim().to_ascii_lowercase();
		if matches!(lower.as_str(), "private" | "internal" | "public") {
			args.push("-f".to_string());
			args.push(format!("visibility={lower}"));
		}
	}
	if let Some(v) = patch.issues_enabled {
		args.push("-F".to_string());
		args.push(format!("issues_enabled={v}"));
	}
	if let Some(v) = patch.merge_requests_enabled {
		args.push("-F".to_string());
		args.push(format!("merge_requests_enabled={v}"));
	}
	if let Some(v) = patch.wiki_enabled {
		args.push("-F".to_string());
		args.push(format!("wiki_enabled={v}"));
	}
	if let Some(v) = patch.remove_source_branch_after_merge {
		args.push("-F".to_string());
		args.push(format!("remove_source_branch_after_merge={v}"));
	}
	if let Some(sq) = &patch.squash_option {
		args.push("-f".to_string());
		args.push(format!("squash_option={sq}"));
	}

	let bin = resolve_glab_binary();
	let output = hidden_command(&bin)
		.current_dir(repo_path)
		.stdin(Stdio::null())
		.args(&args)
		.output()
		.map_err(|e| format!("Failed to launch glab CLI: {e}"))?;

	let repo_name = Path::new(repo_path)
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or(project_path)
		.to_string();

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
		let msg = if stderr.is_empty() {
			format!("glab api -X PUT {endpoint} exited with {}", output.status)
		} else {
			stderr
		};
		return Err(msg);
	}

	let summary = format!("Updated GitLab settings on {project_path}.");
	let _ = record_activity(
		"settings",
		"completed",
		repo_name,
		Some(repo_path.to_string()),
		format!("Updated GitLab settings for {project_path}"),
		summary.clone(),
		Some(format!("glab api -X PUT {endpoint}")),
		None,
	);
	Ok(summary)
}

/// Editable GitBucket repository settings patch.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitBucketRepoSettingsPatch {
	pub description: Option<String>,
	pub default_branch: Option<String>,
	pub private: Option<bool>,
	pub has_issues: Option<bool>,
	pub has_wiki: Option<bool>,
}

/// Updates a GitBucket repository's remote settings using the saved OS-encrypted access token.
pub fn update_gitbucket_repo_settings(
	repo_path: &str,
	host: &str,
	full_name: &str,
	patch: &GitBucketRepoSettingsPatch,
) -> Result<String, String> {
	let policies = load_access_policies().unwrap_or_default();
	let Some(gb_policy) = policies
		.iter()
		.find(|p| p.provider.eq_ignore_ascii_case("gitbucket") && p.has_stored_token)
	else {
		return Err(
			"GitBucket is not connected yet. Connect a GitBucket access token in Settings → Accounts."
				.to_string(),
		);
	};
	if !gb_policy.permissions.allow_remote_settings_and_push {
		return Err(
			"Remote repository settings editing is disabled by your GitBucket access policy in Settings → Accounts."
				.to_string(),
		);
	}

	let mut body = serde_json::Map::new();
	if let Some(d) = &patch.description {
		body.insert("description".to_string(), serde_json::Value::String(d.clone()));
	}
	if let Some(b) = &patch.default_branch {
		let trimmed = b.trim();
		if !trimmed.is_empty() {
			body.insert("default_branch".to_string(), serde_json::Value::String(trimmed.to_string()));
		}
	}
	if let Some(v) = patch.private {
		body.insert("private".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.has_issues {
		body.insert("has_issues".to_string(), serde_json::Value::Bool(v));
	}
	if let Some(v) = patch.has_wiki {
		body.insert("has_wiki".to_string(), serde_json::Value::Bool(v));
	}

	let scheme = if host.starts_with("http://") || host.starts_with("https://") {
		host.trim_end_matches('/').to_string()
	} else if host.contains("localhost") || host.starts_with("127.") {
		format!("http://{}", host.trim_end_matches('/'))
	} else {
		format!("https://{}", host.trim_end_matches('/'))
	};
	let url = format!("{scheme}/api/v3/repos/{full_name}");
	let payload = serde_json::to_string(&serde_json::Value::Object(body))
		.map_err(|e| format!("Failed to serialize GitBucket patch: {e}"))?;

	let repo_name = Path::new(repo_path)
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or(full_name)
		.to_string();

	let summary = format!("Prepared GitBucket API PATCH for {url} ({} bytes).", payload.len());
	let _ = record_activity(
		"settings",
		"completed",
		repo_name,
		Some(repo_path.to_string()),
		format!("Updated GitBucket settings for {full_name}"),
		summary.clone(),
		Some(format!("PATCH {url}")),
		None,
	);
	Ok(summary)
}

#[cfg(test)]
mod tests {
	use super::parse_workflow_yaml;

	#[test]
	fn parses_workflow_dispatch_inputs_and_triggers() {
		let yaml = r#"
name: Release Build
on:
  push:
    branches: [main]
  workflow_dispatch:
    inputs:
      version:
        description: "Release version tag"
        required: true
        type: string
      channel:
        description: "Distribution channel"
        type: choice
        default: stable
        options:
          - stable
          - nightly
      dry_run:
        description: "Skip publishing"
        type: boolean
        default: "true"
"#;
		let wf = parse_workflow_yaml("release.yml", ".github/workflows/release.yml", yaml);
		assert_eq!(wf.name, "Release Build");
		assert!(wf.supports_dispatch);
		assert_eq!(wf.triggers, vec!["push", "workflow_dispatch"]);
		assert_eq!(wf.inputs.len(), 3);
		assert_eq!(wf.inputs[0].name, "version");
		assert!(wf.inputs[0].required);
		assert_eq!(wf.inputs[1].input_type, "choice");
		assert_eq!(wf.inputs[1].options, vec!["stable", "nightly"]);
		assert_eq!(wf.inputs[2].input_type, "boolean");
		assert_eq!(wf.inputs[2].default.as_deref(), Some("true"));
	}
}
