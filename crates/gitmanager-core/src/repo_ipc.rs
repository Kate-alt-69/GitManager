//! Unified JSON IPC query and response contract for comprehensive repository data.
//!
//! This module provides two layers:
//! - Always-compiled request/response models and the compact `--repo="..."` spec
//!   parser (`RepoIpcQuery`, `RepoIpcResponse`, etc.) so lightweight UI clients
//!   can build requests and deserialize responses without linking `git2`.
//! - Feature-gated (`git-engine`) execution (`execute_repo_ipc_query`) run inside
//!   `gitmanager.server` to gather local Git state, file listings/previews,
//!   authors, commit history, local `git config` settings, GitManager per-repo
//!   preferences, and GitHub CLI (`gh`) pull requests + repository settings.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use crate::app_preferences::RepositoryPreferences;
use crate::models::{
	BranchInfo, CommitHistoryPage, GitRepositoryInfo, RepositoryFileEntry, WorktreeChange,
};

/// Maximum number of commits returned in a single `repo` IPC request.
pub const MAX_IPC_COMMIT_LIMIT: usize = 250;
/// Default number of commits returned when `commit_limit` is omitted.
pub const DEFAULT_IPC_COMMIT_LIMIT: usize = 50;
/// Maximum number of unique authors returned in a single `repo` IPC request.
pub const MAX_IPC_AUTHORS: usize = 500;
/// Maximum number of pull requests requested from GitHub CLI per query.
pub const MAX_IPC_PULL_REQUESTS: usize = 50;

/// Canonical section names accepted by `RepoIpcQuery::sections`.
pub const SECTION_ALL: &str = "all";
pub const SECTION_OVERVIEW: &str = "overview";
pub const SECTION_BRANCHES: &str = "branches";
pub const SECTION_COMMITS: &str = "commits";
pub const SECTION_AUTHORS: &str = "authors";
pub const SECTION_CHANGES: &str = "changes";
pub const SECTION_FILES: &str = "files";
pub const SECTION_FILE_CONTENT: &str = "file_content";
pub const SECTION_ITEM_PROPERTIES: &str = "item_properties";
pub const SECTION_PULL_REQUESTS: &str = "pull_requests";
pub const SECTION_GITHUB_SETTINGS: &str = "github_settings";
pub const SECTION_GIT_SETTINGS: &str = "git_settings";
pub const SECTION_REPO_PREFERENCES: &str = "repo_preferences";

/// Structured request payload for the `repo` JSON IPC lane (`action: "repo"`).
///
/// Callers can target a repository either by local `repo_path` or by
/// `user_name` + `repo_name` (resolved against the server's repository index,
/// with remote-only fallback for GitHub CLI sections).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct RepoIpcQuery {
	/// Optional repository owner / user name (e.g. `"kate-alt-69"`).
	pub user_name: Option<String>,
	/// Optional repository name (e.g. `"GitManager"`).
	pub repo_name: Option<String>,
	/// Optional local filesystem path to the repository root.
	pub repo_path: Option<String>,
	/// Optional repository-relative file or folder path (e.g. `"src/main.rs"`).
	pub target: Option<String>,
	/// File browsing source: `"local"` (default) or `"remote"`.
	pub source: Option<String>,
	/// Optional branch name for commit history filtering or remote tree browsing.
	pub branch: Option<String>,
	/// Commit history pagination offset (default `0`).
	pub commit_offset: Option<usize>,
	/// Commit history page size (default `50`, capped at `250`).
	pub commit_limit: Option<usize>,
	/// When `true`, collects every supported section for the resolved repository.
	pub get_all: bool,
	/// Explicit list of sections to fetch when `get_all` is `false`.
	pub sections: Vec<String>,
}

impl RepoIpcQuery {
	/// Creates a query targeting a local repository path and requesting all sections.
	pub fn for_local_path_all(repo_path: impl Into<String>) -> Self {
		Self {
			repo_path: Some(repo_path.into()),
			get_all: true,
			..Self::default()
		}
	}

	/// Creates a query targeting a local repository path with specific sections.
	pub fn for_local_path(repo_path: impl Into<String>, sections: &[&str]) -> Self {
		Self {
			repo_path: Some(repo_path.into()),
			sections: sections.iter().map(|value| (*value).to_string()).collect(),
			..Self::default()
		}
	}

	/// Creates a query targeting an `owner/name` repository identity.
	pub fn for_owner_repo(
		user_name: impl Into<String>,
		repo_name: impl Into<String>,
		get_all: bool,
	) -> Self {
		Self {
			user_name: Some(user_name.into()),
			repo_name: Some(repo_name.into()),
			get_all,
			..Self::default()
		}
	}

	/// Parses the compact `--repo="..."` key-value specification format into a
	/// typed `RepoIpcQuery` ready to send over the JSON IPC protocol.
	///
	/// Example:
	/// `user_name:kate-alt-69,repo_name:GitManager,target:(./src),get:true(all)`
	pub fn parse_spec(spec: &str) -> Result<Self, String> {
		let trimmed = spec.trim();
		if trimmed.is_empty() {
			return Err("Repository IPC spec cannot be empty.".to_string());
		}

		let mut query = Self::default();
		for token in split_top_level_commas(trimmed) {
			let entry = token.trim();
			if entry.is_empty() {
				continue;
			}
			let Some((raw_key, raw_value)) = entry.split_once(':') else {
				return Err(format!("Invalid repo IPC field '{entry}'; expected key:value."));
			};
			let key = raw_key.trim().to_ascii_lowercase();
			let value = strip_outer_parens(raw_value.trim());

			match key.as_str() {
				"user_name" | "user" | "owner" => {
					if !value.is_empty() {
						query.user_name = Some(value.to_string());
					}
				}
				"repo_name" | "repo" => {
					if !value.is_empty() {
						query.repo_name = Some(value.to_string());
					}
				}
				"repo_path" | "path" => {
					if !value.is_empty() {
						query.repo_path = Some(value.to_string());
					}
				}
				"target" => {
					let normalized = normalize_target_path(value);
					if normalized.eq_ignore_ascii_case("remote") {
						query.source = Some("remote".to_string());
					} else if !normalized.is_empty() {
						query.target = Some(normalized);
					}
				}
				"source" => {
					let source = value.to_ascii_lowercase();
					if matches!(source.as_str(), "local" | "remote") {
						query.source = Some(source);
					} else {
						return Err(format!("Unsupported source '{value}'; expected local or remote."));
					}
				}
				"branch" => {
					if !value.is_empty() {
						query.branch = Some(value.to_string());
					}
				}
				"limit" | "commit_limit" => {
					let parsed = value.parse::<usize>()
						.map_err(|_| format!("Invalid commit_limit '{value}'."))?;
					query.commit_limit = Some(parsed);
				}
				"offset" | "commit_offset" => {
					let parsed = value.parse::<usize>()
						.map_err(|_| format!("Invalid commit_offset '{value}'."))?;
					query.commit_offset = Some(parsed);
				}
				"get" | "sections" => {
					parse_get_directive(raw_value.trim(), &mut query)?;
				}
				other => {
					return Err(format!("Unknown repo IPC parameter '{other}'."));
				}
			}
		}

		if query.repo_path.is_none() && query.repo_name.is_none() {
			return Err("Repo IPC query requires either repo_path or repo_name.".to_string());
		}
		if !query.get_all && query.sections.is_empty() {
			query.sections.push(SECTION_OVERVIEW.to_string());
		}
		Ok(query)
	}

	/// Returns the normalized set of requested section identifiers.
	pub fn requested_sections(&self) -> BTreeSet<String> {
		let mut out = BTreeSet::new();
		if self.get_all {
			out.insert(SECTION_ALL.to_string());
		}
		for section in &self.sections {
			let normalized = normalize_section_alias(section);
			if !normalized.is_empty() {
				out.insert(normalized.to_string());
			}
		}
		if out.is_empty() {
			out.insert(SECTION_OVERVIEW.to_string());
		}
		out
	}

	/// Returns `true` when the given canonical section should be populated.
	pub fn wants(&self, section: &str) -> bool {
		let requested = self.requested_sections();
		requested.contains(SECTION_ALL) || requested.contains(section)
	}
}

/// Aggregated author contribution statistics derived from Git commit history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepoAuthorSummary {
	pub name: String,
	pub email: String,
	pub commit_count: usize,
	pub first_commit_timestamp: i64,
	pub last_commit_timestamp: i64,
}

/// Pull request metadata fetched via the authenticated GitHub CLI (`gh`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RepoPullRequestInfo {
	pub number: u64,
	pub title: String,
	pub state: String,
	pub draft: bool,
	pub author: String,
	pub head_branch: String,
	pub base_branch: String,
	pub url: String,
	pub created_at: String,
	pub updated_at: String,
	pub merged_at: Option<String>,
	pub comments: u64,
	pub labels: Vec<String>,
}

/// Remote GitHub repository settings fetched via `gh api repos/<owner>/<repo>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitHubRepoSettings {
	pub full_name: String,
	pub description: Option<String>,
	pub homepage: Option<String>,
	pub visibility: String,
	pub private: bool,
	pub archived: bool,
	pub disabled: bool,
	pub fork: bool,
	pub default_branch: String,
	pub license: Option<String>,
	pub topics: Vec<String>,
	pub has_issues: bool,
	pub has_projects: bool,
	pub has_wiki: bool,
	pub has_discussions: bool,
	pub allow_squash_merge: bool,
	pub allow_merge_commit: bool,
	pub allow_rebase_merge: bool,
	pub delete_branch_on_merge: bool,
	pub stargazers_count: u64,
	pub forks_count: u64,
	pub open_issues_count: u64,
	pub html_url: String,
}

/// One key/value entry from `git config --local --list`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitConfigEntry {
	pub key: String,
	pub value: String,
}

/// Local Git repository configuration read directly via `git config --local`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GitRepoSettings {
	pub user_name: Option<String>,
	pub user_email: Option<String>,
	pub default_branch: Option<String>,
	pub core_bare: Option<String>,
	pub core_autocrlf: Option<String>,
	pub core_ignorecase: Option<String>,
	pub pull_rebase: Option<String>,
	pub commit_gpgsign: Option<String>,
	pub entries: Vec<GitConfigEntry>,
}

/// Unified response returned by the `repo` JSON IPC endpoint.
///
/// Only requested sections are populated (`Some(...)`). Non-fatal per-section
/// errors (such as missing `gh` CLI authentication) are recorded in
/// `section_errors` so local Git data still succeeds cleanly.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoIpcResponse {
	pub resolved_repo_path: Option<String>,
	pub user_name: Option<String>,
	pub repo_name: String,
	pub remote_slug: Option<String>,
	pub target: Option<String>,
	pub source: String,
	pub overview: Option<GitRepositoryInfo>,
	pub branches: Option<Vec<BranchInfo>>,
	pub commits: Option<CommitHistoryPage>,
	pub authors: Option<Vec<RepoAuthorSummary>>,
	pub changes: Option<Vec<WorktreeChange>>,
	pub files: Option<Vec<RepositoryFileEntry>>,
	pub file_content: Option<String>,
	pub item_properties: Option<serde_json::Value>,
	pub pull_requests: Option<Vec<RepoPullRequestInfo>>,
	pub github_settings: Option<GitHubRepoSettings>,
	pub git_settings: Option<GitRepoSettings>,
	pub repo_preferences: Option<RepositoryPreferences>,
	#[serde(default)]
	pub section_errors: BTreeMap<String, String>,
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
	let mut parts = Vec::new();
	let mut depth = 0usize;
	let mut start = 0usize;
	for (index, ch) in input.char_indices() {
		match ch {
			'(' => depth += 1,
			')' => depth = depth.saturating_sub(1),
			',' if depth == 0 => {
				parts.push(&input[start..index]);
				start = index + 1;
			}
			_ => {}
		}
	}
	parts.push(&input[start..]);
	parts
}

fn strip_outer_parens(value: &str) -> &str {
	let trimmed = value.trim();
	if trimmed.starts_with('(') && trimmed.ends_with(')') && trimmed.len() >= 2 {
		trimmed[1..trimmed.len() - 1].trim()
	} else {
		trimmed
	}
}

fn normalize_target_path(raw: &str) -> String {
	let mut cleaned = raw.trim().replace('\\', "/");
	while let Some(rest) = cleaned.strip_prefix("./") {
		cleaned = rest.to_string();
	}
	cleaned = cleaned.trim_end_matches('/').to_string();
	if cleaned == "." {
		String::new()
	} else {
		cleaned
	}
}

fn normalize_section_alias(raw: &str) -> &'static str {
	match raw.trim().to_ascii_lowercase().as_str() {
		"all" | "*" => SECTION_ALL,
		"overview" | "info" | "summary" => SECTION_OVERVIEW,
		"branches" | "branch" => SECTION_BRANCHES,
		"commits" | "commit_history" | "history" => SECTION_COMMITS,
		"authors" | "contributors" => SECTION_AUTHORS,
		"changes" | "status" | "worktree" => SECTION_CHANGES,
		"files" | "tree" | "folder" => SECTION_FILES,
		"file" | "file_content" | "content" | "viewer" => SECTION_FILE_CONTENT,
		"properties" | "item_properties" | "props" => SECTION_ITEM_PROPERTIES,
		"prs" | "pr" | "pull_requests" | "pulls" => SECTION_PULL_REQUESTS,
		"github_settings" | "repo_settings" | "gh_settings" => SECTION_GITHUB_SETTINGS,
		"git_settings" | "git_config" | "config" => SECTION_GIT_SETTINGS,
		"repo_preferences" | "preferences" | "prefs" => SECTION_REPO_PREFERENCES,
		_ => "",
	}
}

fn parse_get_directive(raw: &str, query: &mut RepoIpcQuery) -> Result<(), String> {
	let value = raw.trim();
	if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("all") {
		query.get_all = true;
		return Ok(());
	}
	if value.eq_ignore_ascii_case("false") {
		query.get_all = false;
		return Ok(());
	}

	// Supports `true(all)` or `true(commits,authors,prs)` as well as `(commits,files)`.
	let inner = if let Some(rest) = value.strip_prefix("true").or_else(|| value.strip_prefix("TRUE")) {
		let rest = rest.trim();
		if rest.is_empty() {
			query.get_all = true;
			return Ok(());
		}
		strip_outer_parens(rest)
	} else {
		strip_outer_parens(value)
	};

	for part in inner.split(|ch| ch == ',' || ch == '+' || ch == '|') {
		let trimmed = part.trim();
		if trimmed.is_empty() {
			continue;
		}
		let canonical = normalize_section_alias(trimmed);
		if canonical.is_empty() {
			return Err(format!("Unknown repo IPC section '{trimmed}'."));
		}
		if canonical == SECTION_ALL {
			query.get_all = true;
		} else if !query.sections.iter().any(|existing| existing == canonical) {
			query.sections.push(canonical.to_string());
		}
	}
	Ok(())
}

/// Validates a `owner/repo` slug before passing it to GitHub CLI.
pub fn is_valid_github_slug(slug: &str) -> bool {
	let Some((owner, repo)) = slug.split_once('/') else {
		return false;
	};
	if owner.is_empty() || repo.is_empty() || repo.contains('/') {
		return false;
	}
	let valid_part = |part: &str| {
		!part.is_empty()
			&& part.len() <= 100
			&& !part.contains("..")
			&& part.bytes().all(|byte| {
				byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
			})
	};
	valid_part(owner) && valid_part(repo)
}

#[cfg(feature = "git-engine")]
mod engine {
	use super::*;
	use crate::{
		git_info,
		repository_index::load_persisted_repository_index,
		repository_preferences,
		repository_properties,
		repository_workspace,
	};
	use git2::{Repository, Sort};
	use std::collections::HashMap;
	use std::io::Read;
	use std::path::{Path, PathBuf};
	use std::process::{Command, Stdio};
	use std::thread;
	use std::time::{Duration, Instant};

	const GH_TIMEOUT: Duration = Duration::from_secs(12);
	const MAX_GH_OUTPUT_BYTES: usize = 6 * 1024 * 1024;
	const MAX_AUTHOR_COMMITS_SCAN: usize = 5_000;

	/// Executes a unified `repo` IPC query inside `gitmanager.server`.
	pub fn execute_repo_ipc_query(query: &RepoIpcQuery) -> Result<RepoIpcResponse, String> {
		let resolved = resolve_repository_target(query)?;
		let source = query
			.source
			.as_deref()
			.map(|value| value.trim().to_ascii_lowercase())
			.filter(|value| matches!(value.as_str(), "local" | "remote"))
			.unwrap_or_else(|| "local".to_string());
		let normalized_target = query
			.target
			.as_deref()
			.map(normalize_target_path)
			.filter(|value| !value.is_empty());

		let mut response = RepoIpcResponse {
			resolved_repo_path: resolved.local_path.clone(),
			user_name: resolved.user_name.clone(),
			repo_name: resolved.repo_name.clone(),
			remote_slug: resolved.remote_slug.clone(),
			target: normalized_target.clone(),
			source: source.clone(),
			..RepoIpcResponse::default()
		};

		if let Some(local_path) = resolved.local_path.as_deref() {
			populate_local_sections(local_path, query, normalized_target.as_deref(), &source, &mut response);
		} else {
			for local_section in [
				SECTION_OVERVIEW,
				SECTION_BRANCHES,
				SECTION_COMMITS,
				SECTION_AUTHORS,
				SECTION_CHANGES,
				SECTION_FILES,
				SECTION_FILE_CONTENT,
				SECTION_ITEM_PROPERTIES,
				SECTION_GIT_SETTINGS,
				SECTION_REPO_PREFERENCES,
			] {
				if query.wants(local_section) {
					response.section_errors.insert(
						local_section.to_string(),
						"Repository is not cloned or indexed locally; only GitHub remote sections are available.".to_string(),
					);
				}
			}
		}

		// Populate GitHub CLI-backed sections when requested.
		if query.wants(SECTION_PULL_REQUESTS) {
			match response.remote_slug.as_deref() {
				Some(slug) => match fetch_github_pull_requests(slug) {
					Ok(prs) => response.pull_requests = Some(prs),
					Err(error) => {
						response.section_errors.insert(SECTION_PULL_REQUESTS.to_string(), error);
					}
				},
				None => {
					response.section_errors.insert(
						SECTION_PULL_REQUESTS.to_string(),
						"No GitHub owner/repo remote was resolved for this repository.".to_string(),
					);
				}
			}
		}

		if query.wants(SECTION_GITHUB_SETTINGS) {
			match response.remote_slug.as_deref() {
				Some(slug) => match fetch_github_repo_settings(slug) {
					Ok(settings) => response.github_settings = Some(settings),
					Err(error) => {
						response.section_errors.insert(SECTION_GITHUB_SETTINGS.to_string(), error);
					}
				},
				None => {
					response.section_errors.insert(
						SECTION_GITHUB_SETTINGS.to_string(),
						"No GitHub owner/repo remote was resolved for this repository.".to_string(),
					);
				}
			}
		}

		Ok(response)
	}

	struct ResolvedRepoTarget {
		local_path: Option<String>,
		user_name: Option<String>,
		repo_name: String,
		remote_slug: Option<String>,
	}

	/// Resolves `repo_path` or `user_name` + `repo_name` against local disk and
	/// the persisted repository index.
	fn resolve_repository_target(query: &RepoIpcQuery) -> Result<ResolvedRepoTarget, String> {
		let explicit_user = query
			.user_name
			.as_deref()
			.map(str::trim)
			.filter(|value| !value.is_empty())
			.map(str::to_string);
		let explicit_repo = query
			.repo_name
			.as_deref()
			.map(str::trim)
			.filter(|value| !value.is_empty())
			.map(str::to_string);

		if let Some(raw_path) = query.repo_path.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
			let canonical = std::fs::canonicalize(raw_path)
				.unwrap_or_else(|_| PathBuf::from(raw_path));
			let local_path = canonical.to_string_lossy().to_string();
			let inferred_name = explicit_repo.clone().unwrap_or_else(|| {
				canonical
					.file_name()
					.map(|value| value.to_string_lossy().to_string())
					.unwrap_or_else(|| "Repository".to_string())
			});
			let (remote_owner, remote_repo) = detect_github_remote_from_path(&canonical);
			let user_name = explicit_user.or(remote_owner);
			let repo_name = remote_repo.clone().unwrap_or(inferred_name);
			let remote_slug = user_name
				.as_deref()
				.map(|owner| format!("{owner}/{repo_name}"))
				.filter(|slug| is_valid_github_slug(slug));
			return Ok(ResolvedRepoTarget {
				local_path: Some(local_path),
				user_name,
				repo_name,
				remote_slug,
			});
		}

		let repo_name = explicit_repo.ok_or_else(|| {
			"Repo IPC query requires either repo_path or repo_name.".to_string()
		})?;

		// Look up the repository in the server's persisted index.
		if let Ok(Some(index)) = load_persisted_repository_index() {
			let matched = index.repositories.iter().find(|repo| {
				if let Some(target_user) = explicit_user.as_deref() {
					let matches_remote = repo.remotes.iter().any(|remote| {
						remote.owner.as_deref().is_some_and(|owner| owner.eq_ignore_ascii_case(target_user))
							&& remote.repo_slug.as_deref().is_some_and(|slug| slug.eq_ignore_ascii_case(&repo_name))
					});
					if matches_remote {
						return true;
					}
					return repo.name.eq_ignore_ascii_case(&repo_name)
						&& repo.owner_name.eq_ignore_ascii_case(target_user);
				}
				repo.name.eq_ignore_ascii_case(&repo_name)
			});

			if let Some(repo) = matched {
				let remote_pair = repo.remotes.iter().find_map(|remote| {
					if remote.provider.eq_ignore_ascii_case("github") {
						Some((remote.owner.clone()?, remote.repo_slug.clone()?))
					} else {
						None
					}
				});
				let user_name = explicit_user.or_else(|| remote_pair.as_ref().map(|(owner, _)| owner.clone()));
				let resolved_repo_name = remote_pair
					.as_ref()
					.map(|(_, slug)| slug.clone())
					.unwrap_or_else(|| repo.name.clone());
				let remote_slug = user_name
					.as_deref()
					.map(|owner| format!("{owner}/{resolved_repo_name}"))
					.filter(|slug| is_valid_github_slug(slug));
				return Ok(ResolvedRepoTarget {
					local_path: Some(repo.path.clone()),
					user_name,
					repo_name: resolved_repo_name,
					remote_slug,
				});
			}
		}

		// No local clone matched; fall back to remote-only GitHub slug if valid.
		let remote_slug = explicit_user
			.as_deref()
			.map(|owner| format!("{owner}/{repo_name}"))
			.filter(|slug| is_valid_github_slug(slug));
		if remote_slug.is_none() {
			return Err(format!(
				"Repository '{repo_name}' was not found in the local index and no valid GitHub owner/name was supplied."
			));
		}

		Ok(ResolvedRepoTarget {
			local_path: None,
			user_name: explicit_user,
			repo_name,
			remote_slug,
		})
	}

	fn detect_github_remote_from_path(repo_path: &Path) -> (Option<String>, Option<String>) {
		let Ok(repo) = Repository::open(repo_path) else {
			return (None, None);
		};
		let Ok(remotes) = repo.remotes() else {
			return (None, None);
		};
		for name in remotes.iter().flatten() {
			if let Ok(remote) = repo.find_remote(name) {
				if let Some(url) = remote.url() {
					let parsed = git_info::parse_remote_url(name, url);
					if parsed.provider.eq_ignore_ascii_case("github") {
						return (parsed.owner, parsed.repo_slug);
					}
				}
			}
		}
		(None, None)
	}

	fn populate_local_sections(
		local_path: &str,
		query: &RepoIpcQuery,
		target: Option<&str>,
		source: &str,
		response: &mut RepoIpcResponse,
	) {
		let workdir = Path::new(local_path);
		let git_dir = Repository::open(workdir)
			.map(|repo| repo.path().to_path_buf())
			.unwrap_or_else(|_| workdir.join(".git"));

		if query.wants(SECTION_OVERVIEW) {
			match git_info::extract_git_repository_overview(workdir, &git_dir) {
				Ok(overview) => response.overview = Some(overview),
				Err(error) => {
					response.section_errors.insert(SECTION_OVERVIEW.to_string(), error);
				}
			}
		}

		if query.wants(SECTION_BRANCHES) {
			match git_info::list_local_repository_branches(workdir) {
				Ok(branches) => response.branches = Some(branches),
				Err(error) => {
					response.section_errors.insert(SECTION_BRANCHES.to_string(), error);
				}
			}
		}

		if query.wants(SECTION_COMMITS) {
			let offset = query.commit_offset.unwrap_or(0);
			let limit = query
				.commit_limit
				.unwrap_or(DEFAULT_IPC_COMMIT_LIMIT)
				.clamp(1, MAX_IPC_COMMIT_LIMIT);
			match git_info::load_repository_commit_history(
				workdir,
				offset,
				limit,
				query.branch.as_deref(),
				None,
			) {
				Ok(page) => response.commits = Some(page),
				Err(error) => {
					response.section_errors.insert(SECTION_COMMITS.to_string(), error);
				}
			}
		}

		if query.wants(SECTION_AUTHORS) {
			match collect_repository_authors(workdir, query.branch.as_deref()) {
				Ok(authors) => response.authors = Some(authors),
				Err(error) => {
					response.section_errors.insert(SECTION_AUTHORS.to_string(), error);
				}
			}
		}

		if query.wants(SECTION_CHANGES) {
			match repository_workspace::get_repository_changes(local_path) {
				Ok(changes) => response.changes = Some(changes),
				Err(error) => {
					response.section_errors.insert(SECTION_CHANGES.to_string(), error);
				}
			}
		}

		// Resolve target kind so `get_all` fetches directory entries for folders
		// and text content for files without emitting spurious errors.
		let target_is_local_file = source == "local"
			&& target.is_some_and(|relative| workdir.join(relative).is_file());

		if query.wants(SECTION_FILES) && !target_is_local_file {
			match repository_workspace::list_repository_files(
				local_path,
				target,
				source,
				query.branch.as_deref(),
			) {
				Ok(entries) => response.files = Some(entries),
				Err(error) => {
					response.section_errors.insert(SECTION_FILES.to_string(), error);
				}
			}
		}

		if query.wants(SECTION_FILE_CONTENT) {
			if let Some(relative) = target {
				if target_is_local_file || source == "remote" || !query.get_all {
					match repository_workspace::read_repository_file(
						local_path,
						relative,
						source,
						query.branch.as_deref(),
					) {
						Ok(content) => response.file_content = Some(content),
						Err(error) => {
							response.section_errors.insert(SECTION_FILE_CONTENT.to_string(), error);
						}
					}
				}
			} else if !query.get_all {
				response.section_errors.insert(
					SECTION_FILE_CONTENT.to_string(),
					"Select a target file path to read file content.".to_string(),
				);
			}
		}

		if query.wants(SECTION_ITEM_PROPERTIES) {
			if let Some(relative) = target {
				match repository_properties::inspect_repository_item(local_path, relative) {
					Ok(props) => match serde_json::to_value(props) {
						Ok(value) => response.item_properties = Some(value),
						Err(error) => {
							response.section_errors.insert(
								SECTION_ITEM_PROPERTIES.to_string(),
								format!("Could not encode item properties: {error}"),
							);
						}
					},
					Err(error) => {
						response.section_errors.insert(SECTION_ITEM_PROPERTIES.to_string(), error);
					}
				}
			}
		}

		if query.wants(SECTION_GIT_SETTINGS) {
			match read_local_git_settings(workdir) {
				Ok(settings) => response.git_settings = Some(settings),
				Err(error) => {
					response.section_errors.insert(SECTION_GIT_SETTINGS.to_string(), error);
				}
			}
		}

		if query.wants(SECTION_REPO_PREFERENCES) {
			match repository_preferences::load_repository_preferences(local_path, None) {
				Ok(prefs) => response.repo_preferences = Some(prefs),
				Err(error) => {
					response.section_errors.insert(SECTION_REPO_PREFERENCES.to_string(), error);
				}
			}
		}
	}

	/// Aggregates unique commit authors (sorted by commit count descending) using
	/// libgit2 revwalk bounded to `MAX_AUTHOR_COMMITS_SCAN` commits.
	fn collect_repository_authors(
		workdir: &Path,
		branch_filter: Option<&str>,
	) -> Result<Vec<RepoAuthorSummary>, String> {
		let repo = Repository::open(workdir)
			.map_err(|error| format!("Could not open Git repository: {error}"))?;
		let mut revwalk = repo
			.revwalk()
			.map_err(|error| format!("Could not initialize commit walk: {error}"))?;
		revwalk.set_sorting(Sort::TIME).ok();

		if let Some(branch) = branch_filter.map(str::trim).filter(|value| !value.is_empty()) {
			let reference = repo
				.revparse_single(branch)
				.map_err(|error| format!("Could not resolve branch '{branch}': {error}"))?;
			revwalk
				.push(reference.id())
				.map_err(|error| format!("Could not start commit walk on '{branch}': {error}"))?;
		} else if revwalk.push_head().is_err() {
			return Ok(Vec::new());
		}

		let mut by_email: HashMap<String, RepoAuthorSummary> = HashMap::new();
		for oid_result in revwalk.take(MAX_AUTHOR_COMMITS_SCAN) {
			let Ok(oid) = oid_result else {
				continue;
			};
			let Ok(commit) = repo.find_commit(oid) else {
				continue;
			};
			let author = commit.author();
			let name = author.name().unwrap_or("Unknown").trim().to_string();
			let email = author.email().unwrap_or("").trim().to_string();
			let key = if email.is_empty() {
				name.to_ascii_lowercase()
			} else {
				email.to_ascii_lowercase()
			};
			let timestamp = commit.time().seconds();

			by_email
				.entry(key)
				.and_modify(|entry| {
					entry.commit_count += 1;
					if timestamp < entry.first_commit_timestamp {
						entry.first_commit_timestamp = timestamp;
					}
					if timestamp > entry.last_commit_timestamp {
						entry.last_commit_timestamp = timestamp;
					}
				})
				.or_insert(RepoAuthorSummary {
					name,
					email,
					commit_count: 1,
					first_commit_timestamp: timestamp,
					last_commit_timestamp: timestamp,
				});
		}

		let mut authors = by_email.into_values().collect::<Vec<_>>();
		authors.sort_by(|left, right| {
			right
				.commit_count
				.cmp(&left.commit_count)
				.then_with(|| right.last_commit_timestamp.cmp(&left.last_commit_timestamp))
		});
		authors.truncate(MAX_IPC_AUTHORS);
		Ok(authors)
	}

	/// Reads local Git repository settings via `git -C <workdir> config --local --list`.
	fn read_local_git_settings(workdir: &Path) -> Result<GitRepoSettings, String> {
		let mut cmd = hidden_command("git");
		let output = cmd
			.arg("-C")
			.arg(workdir)
			.args(["config", "--local", "--list"])
			.output()
			.map_err(|error| format!("Could not run git config: {error}"))?;
		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
			return Err(if stderr.is_empty() {
				format!("git config exited with status {}.", output.status)
			} else {
				format!("git config failed: {stderr}")
			});
		}

		let stdout = String::from_utf8_lossy(&output.stdout);
		let mut settings = GitRepoSettings::default();
		for line in stdout.lines() {
			let Some((key, value)) = line.split_once('=') else {
				continue;
			};
			let key_trimmed = key.trim().to_string();
			let value_trimmed = value.trim().to_string();
			match key_trimmed.as_str() {
				"user.name" => settings.user_name = Some(value_trimmed.clone()),
				"user.email" => settings.user_email = Some(value_trimmed.clone()),
				"init.defaultbranch" => settings.default_branch = Some(value_trimmed.clone()),
				"core.bare" => settings.core_bare = Some(value_trimmed.clone()),
				"core.autocrlf" => settings.core_autocrlf = Some(value_trimmed.clone()),
				"core.ignorecase" => settings.core_ignorecase = Some(value_trimmed.clone()),
				"pull.rebase" => settings.pull_rebase = Some(value_trimmed.clone()),
				"commit.gpgsign" => settings.commit_gpgsign = Some(value_trimmed.clone()),
				_ => {}
			}
			settings.entries.push(GitConfigEntry {
				key: key_trimmed,
				value: value_trimmed,
			});
		}
		Ok(settings)
	}

	/// Queries GitHub pull requests using the user's authenticated `gh` CLI.
	fn fetch_github_pull_requests(slug: &str) -> Result<Vec<RepoPullRequestInfo>, String> {
		if !is_valid_github_slug(slug) {
			return Err(format!("Invalid GitHub repository slug '{slug}'."));
		}
		let limit_arg = MAX_IPC_PULL_REQUESTS.to_string();
		let endpoint = format!("repos/{slug}/pulls?state=all&sort=updated&direction=desc&per_page={limit_arg}");
		let value = run_gh_json(&["api", &endpoint])?;
		let items = value
			.as_array()
			.ok_or_else(|| "GitHub CLI returned an unexpected pull-request payload.".to_string())?;

		let mut pull_requests = Vec::with_capacity(items.len());
		for item in items.iter().take(MAX_IPC_PULL_REQUESTS) {
			let number = item.get("number").and_then(serde_json::Value::as_u64).unwrap_or(0);
			if number == 0 {
				continue;
			}
			let labels = item
				.get("labels")
				.and_then(serde_json::Value::as_array)
				.map(|list| {
					list.iter()
						.filter_map(|label| label.get("name").and_then(serde_json::Value::as_str))
						.map(str::to_string)
						.collect::<Vec<_>>()
				})
				.unwrap_or_default();

			pull_requests.push(RepoPullRequestInfo {
				number,
				title: json_string(item, "title"),
				state: json_string(item, "state"),
				draft: item.get("draft").and_then(serde_json::Value::as_bool).unwrap_or(false),
				author: item
					.get("user")
					.and_then(|user| user.get("login"))
					.and_then(serde_json::Value::as_str)
					.unwrap_or("")
					.to_string(),
				head_branch: item
					.get("head")
					.and_then(|head| head.get("ref"))
					.and_then(serde_json::Value::as_str)
					.unwrap_or("")
					.to_string(),
				base_branch: item
					.get("base")
					.and_then(|base| base.get("ref"))
					.and_then(serde_json::Value::as_str)
					.unwrap_or("")
					.to_string(),
				url: json_string(item, "html_url"),
				created_at: json_string(item, "created_at"),
				updated_at: json_string(item, "updated_at"),
				merged_at: item
					.get("merged_at")
					.and_then(serde_json::Value::as_str)
					.map(str::to_string),
				comments: item.get("comments").and_then(serde_json::Value::as_u64).unwrap_or(0),
				labels,
			});
		}
		Ok(pull_requests)
	}

	/// Queries GitHub repository settings via `gh api repos/<owner>/<repo>`.
	fn fetch_github_repo_settings(slug: &str) -> Result<GitHubRepoSettings, String> {
		if !is_valid_github_slug(slug) {
			return Err(format!("Invalid GitHub repository slug '{slug}'."));
		}
		let endpoint = format!("repos/{slug}");
		let value = run_gh_json(&["api", &endpoint])?;
		let topics = value
			.get("topics")
			.and_then(serde_json::Value::as_array)
			.map(|list| {
				list.iter()
					.filter_map(serde_json::Value::as_str)
					.map(str::to_string)
					.collect::<Vec<_>>()
			})
			.unwrap_or_default();
		let license = value
			.get("license")
			.and_then(|item| item.get("spdx_id").or_else(|| item.get("name")))
			.and_then(serde_json::Value::as_str)
			.filter(|val| !val.is_empty() && *val != "NOASSERTION")
			.map(str::to_string);

		Ok(GitHubRepoSettings {
			full_name: json_string(&value, "full_name"),
			description: value.get("description").and_then(serde_json::Value::as_str).map(str::to_string),
			homepage: value
				.get("homepage")
				.and_then(serde_json::Value::as_str)
				.filter(|val| !val.trim().is_empty())
				.map(str::to_string),
			visibility: json_string(&value, "visibility"),
			private: json_bool(&value, "private"),
			archived: json_bool(&value, "archived"),
			disabled: json_bool(&value, "disabled"),
			fork: json_bool(&value, "fork"),
			default_branch: json_string(&value, "default_branch"),
			license,
			topics,
			has_issues: json_bool(&value, "has_issues"),
			has_projects: json_bool(&value, "has_projects"),
			has_wiki: json_bool(&value, "has_wiki"),
			has_discussions: json_bool(&value, "has_discussions"),
			allow_squash_merge: json_bool(&value, "allow_squash_merge"),
			allow_merge_commit: json_bool(&value, "allow_merge_commit"),
			allow_rebase_merge: json_bool(&value, "allow_rebase_merge"),
			delete_branch_on_merge: json_bool(&value, "delete_branch_on_merge"),
			stargazers_count: json_u64(&value, "stargazers_count"),
			forks_count: json_u64(&value, "forks_count"),
			open_issues_count: json_u64(&value, "open_issues_count"),
			html_url: json_string(&value, "html_url"),
		})
	}

	fn json_string(value: &serde_json::Value, field: &str) -> String {
		value
			.get(field)
			.and_then(serde_json::Value::as_str)
			.unwrap_or("")
			.to_string()
	}

	fn json_bool(value: &serde_json::Value, field: &str) -> bool {
		value.get(field).and_then(serde_json::Value::as_bool).unwrap_or(false)
	}

	fn json_u64(value: &serde_json::Value, field: &str) -> u64 {
		value.get(field).and_then(serde_json::Value::as_u64).unwrap_or(0)
	}

	fn hidden_command(program: &str) -> Command {
		#[allow(unused_mut)]
		let mut command = Command::new(program);
		#[cfg(windows)]
		{
			use std::os::windows::process::CommandExt;
			const CREATE_NO_WINDOW: u32 = 0x0800_0000;
			command.creation_flags(CREATE_NO_WINDOW);
		}
		command
	}

	/// Runs `gh` with a hard timeout and bounded stdout capture so a slow or
	/// unauthenticated GitHub CLI never blocks the server IPC worker.
	fn run_gh_json(args: &[&str]) -> Result<serde_json::Value, String> {
		let mut child = hidden_command("gh")
			.args(args)
			.stdin(Stdio::null())
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.spawn()
			.map_err(|error| format!("GitHub CLI (gh) could not be started: {error}"))?;

		let stdout = child.stdout.take().ok_or_else(|| "Could not read gh stdout.".to_string())?;
		let stderr = child.stderr.take().ok_or_else(|| "Could not read gh stderr.".to_string())?;

		let stdout_handle = thread::spawn(move || read_bounded(stdout, MAX_GH_OUTPUT_BYTES));
		let stderr_handle = thread::spawn(move || read_bounded(stderr, 64 * 1024));

		let deadline = Instant::now() + GH_TIMEOUT;
		let status = loop {
			match child.try_wait() {
				Ok(Some(status)) => break status,
				Ok(None) if Instant::now() >= deadline => {
					let _ = child.kill();
					let _ = child.wait();
					return Err("GitHub CLI request timed out.".to_string());
				}
				Ok(None) => thread::sleep(Duration::from_millis(25)),
				Err(error) => return Err(format!("Could not wait for GitHub CLI: {error}")),
			}
		};

		let stdout_bytes = stdout_handle
			.join()
			.map_err(|_| "Could not join gh stdout reader.".to_string())??;
		let stderr_bytes = stderr_handle
			.join()
			.map_err(|_| "Could not join gh stderr reader.".to_string())??;

		if !status.success() {
			let detail = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
			return Err(if detail.is_empty() {
				format!("GitHub CLI exited with status {status}.")
			} else {
				format!("GitHub CLI failed: {detail}")
			});
		}

		serde_json::from_slice(&stdout_bytes)
			.map_err(|error| format!("GitHub CLI returned invalid JSON: {error}"))
	}

	fn read_bounded<R: Read>(mut reader: R, limit: usize) -> Result<Vec<u8>, String> {
		let mut buffer = Vec::new();
		let mut chunk = [0u8; 8192];
		loop {
			let read = reader
				.read(&mut chunk)
				.map_err(|error| format!("Could not read process output: {error}"))?;
			if read == 0 {
				break;
			}
			if buffer.len().saturating_add(read) > limit {
				return Err("Process output exceeded safety size limit.".to_string());
			}
			buffer.extend_from_slice(&chunk[..read]);
		}
		Ok(buffer)
	}
}

#[cfg(feature = "git-engine")]
pub use engine::execute_repo_ipc_query;

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_compact_repo_ipc_spec_with_all_directive() {
		let query = RepoIpcQuery::parse_spec(
			"user_name:kate-alt-69,repo_name:GitManager,target:(./path/to/cool/folder),get:true(all)",
		)
		.expect("parse compact repo IPC spec");

		assert_eq!(query.user_name.as_deref(), Some("kate-alt-69"));
		assert_eq!(query.repo_name.as_deref(), Some("GitManager"));
		assert_eq!(query.target.as_deref(), Some("path/to/cool/folder"));
		assert!(query.get_all);
		assert!(query.wants(SECTION_PULL_REQUESTS));
		assert!(query.wants(SECTION_GIT_SETTINGS));
		assert!(query.wants(SECTION_GITHUB_SETTINGS));
		assert!(query.wants(SECTION_AUTHORS));
	}

	#[test]
	fn parses_selective_sections_and_remote_target_shorthand() {
		let query = RepoIpcQuery::parse_spec(
			"user_name:kate-alt-69,repo_name:GitManager,target:(remote),get:(commits,authors,prs,git_settings)",
		)
		.expect("parse selective repo IPC spec");

		assert_eq!(query.source.as_deref(), Some("remote"));
		assert_eq!(query.target, None);
		assert!(!query.get_all);
		assert!(query.wants(SECTION_COMMITS));
		assert!(query.wants(SECTION_AUTHORS));
		assert!(query.wants(SECTION_PULL_REQUESTS));
		assert!(query.wants(SECTION_GIT_SETTINGS));
		assert!(!query.wants(SECTION_GITHUB_SETTINGS));
	}

	#[test]
	fn rejects_invalid_github_slugs() {
		assert!(is_valid_github_slug("kate-alt-69/GitManager"));
		assert!(!is_valid_github_slug("../evil/repo"));
		assert!(!is_valid_github_slug("only-one-part"));
		assert!(!is_valid_github_slug("owner/repo/extra"));
	}

	#[cfg(feature = "git-engine")]
	#[test]
	fn executes_repo_ipc_query_for_local_repository_sections() {
		use git2::{Repository, Signature};
		use std::fs;
		use std::time::{SystemTime, UNIX_EPOCH};

		let nonce = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.expect("clock after epoch")
			.as_nanos();
		let root = std::env::temp_dir().join(format!("gitmanager-repo-ipc-{nonce}"));
		fs::create_dir_all(root.join("src")).expect("create temp repo dir");
		let repo = Repository::init(&root).expect("init git repo");

		// Set local git config keys so git_settings returns structured entries.
		let mut config = repo.config().expect("open local config");
		config.set_str("user.name", "Kate Tester").expect("set user.name");
		config.set_str("user.email", "kate@example.com").expect("set user.email");
		drop(config);

		fs::write(root.join("src/hello.txt"), "hello repo ipc\n").expect("write test file");
		let mut index = repo.index().expect("open index");
		index.add_path(std::path::Path::new("src/hello.txt")).expect("stage file");
		index.write().expect("write index");
		let tree_id = index.write_tree().expect("write tree");
		let tree = repo.find_tree(tree_id).expect("find tree");
		let sig = Signature::now("Kate Tester", "kate@example.com").expect("signature");
		repo.commit(Some("HEAD"), &sig, &sig, "Initial IPC test commit", &tree, &[])
			.expect("create initial commit");
		drop(tree);
		drop(repo);

		let mut query = RepoIpcQuery::for_local_path_all(root.to_string_lossy().to_string());
		query.target = Some("src/hello.txt".to_string());
		let response = execute_repo_ipc_query(&query).expect("execute repo IPC query");

		assert!(response.resolved_repo_path.is_some());
		assert!(response.overview.is_some());
		assert!(response.branches.as_ref().is_some_and(|list| !list.is_empty()));
		assert_eq!(response.commits.as_ref().map(|page| page.commits.len()), Some(1));
		assert_eq!(response.authors.as_ref().map(|list| list.len()), Some(1));
		assert_eq!(response.file_content.as_deref(), Some("hello repo ipc\n"));
		assert!(response.item_properties.is_some());
		assert_eq!(
			response.git_settings.as_ref().and_then(|s| s.user_name.as_deref()),
			Some("Kate Tester")
		);
		assert!(response.repo_preferences.is_some());
		// No GitHub remote exists on this local temp repo, so gh sections record clean errors.
		assert!(response.section_errors.contains_key(SECTION_PULL_REQUESTS));
		assert!(response.section_errors.contains_key(SECTION_GITHUB_SETTINGS));

		let _ = fs::remove_dir_all(&root);
	}
}
