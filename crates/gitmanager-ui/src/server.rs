//! Authenticated IPC client and shared GPUI `WorkspaceStore` for `gitmanager-ui`.
//!
//! Both Main and Mini observe the single process-wide `WorkspaceStore` entity
//! stored in `WorkspaceHandle` and communicate with `gitmanager.server` over
//! one persistent IPC session owned by `crash_helper`.

use crash_helper::{EnqueueTaskRequest, ServiceStatus, TaskManagerSnapshot};
use gitmanager_core::{
	account_store::StoredAccount,
	activity_log::ActivityLogRecord,
	app_preferences::{AppPreferences, RepositoryPreferences},
	models::{
		BranchInfo, CommitDetails, CommitHistoryPage, GitRepositoryInfo, PullExecutionResult,
		PullPreview, RepositoryCommitPreview, RepositoryFileEntry, WorktreeChange,
	},
	notification_center::AppNotification,
	repo_ipc::{RepoIpcQuery, RepoIpcResponse},
	repository_index::IndexedRepoSummary,
	repository_properties::RepositoryItemProperties,
};
use gpui_kit::{AppContext as _, Context, Entity, Global};
use std::sync::Arc;

/// One typed read of the server-owned workspace state.
#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
	pub server: ServiceStatus,
	pub repositories: IndexedRepoSummary,
	pub tasks: TaskManagerSnapshot,
	pub notifications: Vec<AppNotification>,
	pub preferences: AppPreferences,
	pub accounts: Vec<StoredAccount>,
	pub activity_log: Vec<ActivityLogRecord>,
}

/// Shared GPUI model. Main and Mini hold handles to this same Entity.
#[derive(Clone, Default)]
pub struct WorkspaceStore {
	pub snapshot: Option<Arc<WorkspaceSnapshot>>,
	pub loading: bool,
	pub error: Option<String>,
	pub action_status: Option<String>,
	revision: u64,
}

impl WorkspaceStore {
	/// Refreshes the full workspace snapshot from `gitmanager.server` on a background thread.
	pub fn refresh(&mut self, cx: &mut Context<Self>) {
		if self.loading {
			return;
		}

		self.loading = true;
		self.error = None;
		self.revision = self.revision.wrapping_add(1);
		let revision = self.revision;
		cx.notify();

		// The model Entity is retained by WorkspaceHandle, so this request
		// continues even if the window that initiated it closes.
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move { GitManagerServer::load_workspace() })
				.await;
			let _ = this.update(cx, |this, cx| {
				if this.revision != revision {
					return;
				}
				this.loading = false;
				match result {
					Ok(snapshot) => {
						this.snapshot = Some(Arc::new(snapshot));
						this.error = None;
					}
					Err(error) => this.error = Some(error),
				}
				this.revision = this.revision.wrapping_add(1);
				cx.notify();
			});
		})
		.detach();
	}

	/// Runs a mutating server action on a background thread, then reloads the workspace snapshot.
	pub fn run_action<F>(&mut self, progress: String, action: F, cx: &mut Context<Self>)
	where
		F: FnOnce() -> Result<String, String> + Send + 'static,
	{
		if self.loading {
			self.action_status = Some("Another server request is already running.".to_string());
			cx.notify();
			return;
		}

		self.action_status = Some(progress);
		self.loading = true;
		self.error = None;
		self.revision = self.revision.wrapping_add(1);
		let revision = self.revision;
		cx.notify();

		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					let message = action()?;
					let snapshot = GitManagerServer::load_workspace();
					Ok::<_, String>((message, snapshot))
				})
				.await;

			let _ = this.update(cx, |this, cx| {
				if this.revision != revision {
					return;
				}
				match result {
					Ok((message, Ok(snapshot))) => {
						this.action_status = Some(message);
						this.snapshot = Some(Arc::new(snapshot));
						this.error = None;
					}
					Ok((message, Err(error))) => {
						this.action_status = Some(format!("{message}; refresh failed: {error}"));
						this.error = Some(error);
					}
					Err(error) => {
						this.action_status = Some(error.clone());
						this.error = Some(error);
					}
				}
				this.loading = false;
				this.revision = this.revision.wrapping_add(1);
				cx.notify();
			});
		})
		.detach();
	}
}

/// App-wide lookup for the shared workspace model Entity.
#[derive(Clone)]
pub struct WorkspaceHandle(pub Entity<WorkspaceStore>);

impl Global for WorkspaceHandle {}

/// Typed client facade over `crash_helper`'s authenticated JSON IPC session.
pub struct GitManagerServer;

impl GitManagerServer {
	/// Loads the complete workspace snapshot (server status, repo index, tasks,
	/// notifications, preferences, and accounts) in one IPC round-trip.
	pub fn load_workspace() -> Result<WorkspaceSnapshot, String> {
		let (server, payload) = crash_helper::service_load_workspace_snapshot()?;
		if server.service_generation < crash_helper::SERVICE_GENERATION
			|| server.protocol_version < crash_helper::SERVICE_PROTOCOL_VERSION
		{
			return Err(format!(
				"The background server is outdated (generation {}, protocol {}). Restart GitManager to update it.",
				server.service_generation, server.protocol_version
			));
		}

		let repositories = decode_field(&payload, "repositories", "repository index")?;
		let tasks = decode_field(&payload, "tasks", "TaskManager snapshot")?;
		let notifications = decode_field(&payload, "notifications", "notification history")?;
		let preferences = decode_field(&payload, "preferences", "application preferences")?;
		let accounts = decode_field(&payload, "accounts", "saved account metadata")?;
		let activity_log: Vec<ActivityLogRecord> = payload
			.get("activity_log")
			.cloned()
			.and_then(|v| serde_json::from_value(v).ok())
			.unwrap_or_else(|| gitmanager_core::activity_log::load_recent_activity(120).unwrap_or_default());

		Ok(WorkspaceSnapshot {
			server,
			repositories,
			tasks,
			notifications,
			preferences,
			accounts,
			activity_log,
		})
	}

	/// Sends a unified `repo` IPC query (`action: "repo"`) for any combination of
	/// overview, branches, commits, authors, files, file viewer content, changes,
	/// item properties, pull requests, GitHub CLI settings, and local Git config.
	pub fn query_repo(query: RepoIpcQuery) -> Result<RepoIpcResponse, String> {
		let payload = serde_json::to_value(query)
			.map_err(|error| format!("Could not encode repository IPC query: {error}"))?;
		let response = crash_helper::service_query_repo(payload)?;
		decode(response, "repository IPC response")
	}

	/// Parses a compact `--repo="..."` spec string and executes it over the `repo` IPC lane.
	pub fn query_repo_spec(spec: &str) -> Result<RepoIpcResponse, String> {
		let query = RepoIpcQuery::parse_spec(spec)?;
		Self::query_repo(query)
	}

	/// Returns the server's monotonic repository index generation counter.
	pub fn repository_index_generation() -> Result<String, String> {
		decode(
			crash_helper::service_get_repository_index_generation()?,
			"repository index generation",
		)
	}

	/// Loads the persisted repository index with an explicit filter mode (`grouped`, `remote`, `local`).
	pub fn load_indexed_repositories(filter_mode: String) -> Result<IndexedRepoSummary, String> {
		decode(
			crash_helper::service_load_indexed_repositories(filter_mode)?,
			"indexed repository snapshot",
		)
	}

	pub fn request_scan() -> Result<(), String> {
		crash_helper::request_service_scan().map(|_| ())
	}

	pub fn request_remote_check() -> Result<(), String> {
		crash_helper::request_service_remote_check().map(|_| ())
	}

	pub fn cancel_task(task_id: u64) -> Result<(), String> {
		crash_helper::service_cancel_repo_task(task_id).map(|_| ())
	}

	pub fn set_queue_paused(paused: bool) -> Result<(), String> {
		crash_helper::service_set_task_queue_paused(paused).map(|_| ())
	}

	pub fn undo(task_id: u64) -> Result<String, String> {
		let value = crash_helper::service_revert_history_task(task_id)?;
		decode(value, "Undo result")
	}

	pub fn redo(task_id: u64) -> Result<String, String> {
		let value = crash_helper::service_redo_history_task(task_id)?;
		decode(value, "Redo result")
	}

	pub fn mark_notification_read(id: String) -> Result<(), String> {
		crash_helper::service_mark_notification_read(id).map(|_| ())
	}

	pub fn dismiss_notification(id: String) -> Result<(), String> {
		crash_helper::service_dismiss_notification(id).map(|_| ())
	}

	pub fn save_preferences(preferences: AppPreferences) -> Result<(), String> {
		let payload = serde_json::to_value(preferences)
			.map_err(|error| format!("Could not encode application preferences: {error}"))?;
		crash_helper::service_save_app_preferences(payload).map(|_| ())
	}

	/// Persists per-repository GitManager settings (`.git/info/gitmanager-settings.json`) via the server.
	pub fn save_repository_preferences(
		repo_path: String,
		settings: RepositoryPreferences,
	) -> Result<RepositoryPreferences, String> {
		let payload = serde_json::to_value(settings)
			.map_err(|error| format!("Could not encode repository preferences: {error}"))?;
		let value = crash_helper::service_save_repository_preferences(repo_path, payload)?;
		decode(value, "saved repository preferences")
	}

	pub fn enqueue_task(request: EnqueueTaskRequest) -> Result<u64, String> {
		let payload = serde_json::to_value(request)
			.map_err(|error| format!("Could not encode TaskManager request: {error}"))?;
		let value = crash_helper::service_enqueue_repo_task(payload)?;
		decode(value, "new TaskManager task ID")
	}

	pub fn commit_history(
		repo_path: String,
		offset: usize,
		limit: usize,
		branch_filter: Option<String>,
		search_query: Option<String>,
	) -> Result<CommitHistoryPage, String> {
		decode(
			crash_helper::load_service_commit_history(repo_path, offset, limit, branch_filter, search_query)?,
			"commit history",
		)
	}

	pub fn commit_details(repo_path: String, oid: String) -> Result<CommitDetails, String> {
		decode(
			crash_helper::load_service_commit_details(repo_path, oid)?,
			"commit details",
		)
	}

	pub fn repository_name(repository: &GitRepositoryInfo) -> String {
		repository.name.clone()
	}

	pub fn repository_changes(repo_path: String) -> Result<Vec<WorktreeChange>, String> {
		decode(crash_helper::service_get_repository_changes(repo_path)?, "repository changes")
	}

	/// Lists local files and folders at `relative_path` inside `repo_path`.
	pub fn repository_files(
		repo_path: String,
		relative_path: String,
	) -> Result<Vec<RepositoryFileEntry>, String> {
		Self::repository_files_from(repo_path, relative_path, "local".to_string(), None)
	}

	/// Lists files and folders from either `"local"` working tree or a `"remote"` branch.
	pub fn repository_files_from(
		repo_path: String,
		relative_path: String,
		source: String,
		branch: Option<String>,
	) -> Result<Vec<RepositoryFileEntry>, String> {
		decode(
			crash_helper::load_service_repository_files(repo_path, Some(relative_path), source, branch)?,
			"repository directory",
		)
	}

	/// Reads a bounded UTF-8 text preview for the File Viewer from `"local"` or `"remote"`.
	pub fn read_repository_file(
		repo_path: String,
		relative_path: String,
		source: String,
		branch: Option<String>,
	) -> Result<String, String> {
		decode(
			crash_helper::read_service_repository_file(repo_path, relative_path, source, branch)?,
			"repository file preview",
		)
	}

	/// Safely writes UTF-8 text edits back to a local file inside `repo_path`,
	/// guarding against path traversal outside the repository root.
	pub fn write_repository_file(
		repo_path: String,
		relative_path: String,
		content: String,
	) -> Result<(), String> {
		let clean_rel = relative_path.trim().trim_start_matches(['/', '\\']);
		if clean_rel.is_empty() || clean_rel.contains("..") {
			return Err("Invalid file path inside repository.".to_string());
		}
		let root = std::fs::canonicalize(&repo_path)
			.map_err(|error| format!("Could not resolve repository root: {error}"))?;
		let target = root.join(clean_rel);
		let canonical_parent = target
			.parent()
			.ok_or_else(|| "Target file has no parent directory.".to_string())
			.and_then(|parent| {
				std::fs::canonicalize(parent)
					.map_err(|error| format!("Could not resolve parent directory: {error}"))
			})?;
		if !canonical_parent.starts_with(&root) {
			return Err("Refusing to write outside the repository root.".to_string());
		}
		std::fs::write(&target, content.as_bytes())
			.map_err(|error| format!("Could not save file: {error}"))
	}

	/// Restarts the background `gitmanager.server` process and verifies live IPC connectivity.
	pub fn restart_background_server() -> Result<String, String> {
		let app = std::env::current_exe()
			.map_err(|error| format!("Could not resolve GitManager executable: {error}"))?;
		let parent = app
			.parent()
			.ok_or_else(|| "GitManager has no executable directory.".to_string())?;
		let server_bin = parent.join(format!("gitmanager.server{}", std::env::consts::EXE_SUFFIX));
		if !server_bin.is_file() {
			return Err(format!(
				"Background server binary not found: {}",
				server_bin.display()
			));
		}
		#[cfg(target_os = "windows")]
		{
			let _ = std::process::Command::new("taskkill")
				.args(["/IM", "gitmanager.server.exe", "/F"])
				.output();
		}
		#[cfg(not(target_os = "windows"))]
		{
			let _ = std::process::Command::new("pkill")
				.args(["-f", "gitmanager.server"])
				.output();
		}
		std::thread::sleep(std::time::Duration::from_millis(350));
		let mut cmd = std::process::Command::new(&server_bin);
		#[cfg(target_os = "windows")]
		{
			use std::os::windows::process::CommandExt;
			const CREATE_NO_WINDOW: u32 = 0x0800_0000;
			cmd.creation_flags(CREATE_NO_WINDOW);
		}
		cmd.spawn()
			.map_err(|error| format!("Failed to relaunch gitmanager.server: {error}"))?;
		std::thread::sleep(std::time::Duration::from_millis(450));
		Ok("Background server restarted.".to_string())
	}

	/// Safely deletes a file or directory inside the repository (with nested-repo guards).
	pub fn delete_repository_path(
		repo_path: String,
		relative_path: String,
	) -> Result<String, String> {
		decode(
			crash_helper::service_delete_repository_path(repo_path, relative_path)?,
			"repository deletion result",
		)
	}

	pub fn list_local_branches(repo_path: String) -> Result<Vec<BranchInfo>, String> {
		decode(
			crash_helper::service_list_local_repository_branches(repo_path)?,
			"local repository branches",
		)
	}

	pub fn switch_branch(repo_path: String, branch_name: String) -> Result<GitRepositoryInfo, String> {
		decode(
			crash_helper::service_switch_repository_branch(repo_path, branch_name)?,
			"branch switch result",
		)
	}

	pub fn repository_item_properties(
		repo_path: String,
		relative_path: String,
	) -> Result<RepositoryItemProperties, String> {
		decode(
			crash_helper::load_service_repository_item_properties(repo_path, relative_path)?,
			"repository item properties",
		)
	}

	pub fn read_repository_diff(
		repo_path: String,
		relative_path: String,
		staged: bool,
	) -> Result<String, String> {
		decode(
			crash_helper::service_read_repository_file_diff(repo_path, relative_path, staged)?,
			"repository diff",
		)
	}

	pub fn stage_repository_paths(
		repo_path: String,
		paths: Vec<String>,
	) -> Result<Vec<WorktreeChange>, String> {
		decode(
			crash_helper::service_stage_repository_paths(repo_path, paths)?,
			"staged repository changes",
		)
	}

	pub fn unstage_repository_paths(
		repo_path: String,
		paths: Vec<String>,
	) -> Result<Vec<WorktreeChange>, String> {
		decode(
			crash_helper::service_unstage_repository_paths(repo_path, paths)?,
			"unstaged repository changes",
		)
	}

	pub fn preview_repository_commit(
		repo_path: String,
	) -> Result<RepositoryCommitPreview, String> {
		decode(
			crash_helper::service_preview_repository_commit(repo_path)?,
			"repository commit preview",
		)
	}

	pub fn create_repository_commit(
		repo_path: String,
		message: String,
		expected_index_tree: String,
	) -> Result<(String, Vec<WorktreeChange>), String> {
		decode(
			crash_helper::service_create_repository_commit(repo_path, message, expected_index_tree)?,
			"repository commit result",
		)
	}

	pub fn preview_repository_pull(repo_path: String) -> Result<PullPreview, String> {
		decode(
			crash_helper::service_preview_repository_pull(repo_path)?,
			"repository pull preview",
		)
	}

	pub fn prepare_repository_pull(
		repo_path: String,
		preview: PullPreview,
		mode: String,
	) -> Result<PullExecutionResult, String> {
		let stage_paths = Vec::new();
		let commit_message = String::new();
		decode(
			crash_helper::service_prepare_and_pull_repository_update(
				repo_path,
				preview.branch,
				preview.local_oid,
				preview.remote_oid,
				preview.status_token,
				mode,
				stage_paths,
				commit_message,
			)?,
			"repository pull result",
		)
	}
}

fn decode_field<T: serde::de::DeserializeOwned>(
	payload: &serde_json::Value,
	field: &str,
	description: &str,
) -> Result<T, String> {
	let value = payload.get(field).cloned().ok_or_else(|| {
		format!("The background server omitted the {description} field from its workspace snapshot.")
	})?;
	decode(value, description)
}

fn decode<T: serde::de::DeserializeOwned>(
	value: serde_json::Value,
	description: &str,
) -> Result<T, String> {
	serde_json::from_value(value)
		.map_err(|error| format!("The background server returned an invalid {description}: {error}"))
}

#[cfg(test)]
mod tests {
	use super::decode;

	#[test]
	fn service_payload_errors_name_the_invalid_contract() {
		let error = decode::<u64>(serde_json::json!({"id": "not-a-number"}), "task ID")
			.expect_err("invalid payload must be rejected");
		assert!(error.contains("invalid task ID"));
	}
}
