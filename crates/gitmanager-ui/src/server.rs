use crash_helper::{EnqueueTaskRequest, ServiceStatus, TaskManagerSnapshot};
use gpui_kit::{AppContext as _, Context, Entity, Global};
use std::sync::Arc;
use gitmanager_core::{
    account_store::StoredAccount,
    app_preferences::AppPreferences,
    models::GitRepositoryInfo,
    notification_center::AppNotification,
    repository_index::IndexedRepoSummary,
};

/// One typed read of the server-owned workspace state.
#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
    pub server: ServiceStatus,
    pub repositories: IndexedRepoSummary,
    pub tasks: TaskManagerSnapshot,
    pub notifications: Vec<AppNotification>,
    pub preferences: AppPreferences,
    pub accounts: Vec<StoredAccount>,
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

    pub fn run_action<F>(
        &mut self,
        progress: String,
        action: F,
        cx: &mut Context<Self>,
    ) where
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
            let result = cx.background_spawn(async move {
                let message = action()?;
                let snapshot = GitManagerServer::load_workspace();
                Ok::<_, String>((message, snapshot))
            }).await;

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
                    }
                    Err(error) => {
                        this.action_status = Some(error);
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

pub struct GitManagerServer;

impl GitManagerServer {
    pub fn load_workspace() -> Result<WorkspaceSnapshot, String> {
        // One authenticated request returns the complete UI snapshot and the
        // server status from the same response frame.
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

        Ok(WorkspaceSnapshot {
            server,
            repositories,
            tasks,
            notifications,
            preferences,
            accounts,
        })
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

    pub fn enqueue_task(request: EnqueueTaskRequest) -> Result<u64, String> {
        let payload = serde_json::to_value(request)
            .map_err(|error| format!("Could not encode TaskManager request: {error}"))?;
        let value = crash_helper::service_enqueue_repo_task(payload)?;
        decode(value, "new TaskManager task ID")
    }

    pub fn commit_details(repo_path: String, oid: String) -> Result<gitmanager_core::models::CommitDetails, String> {
        decode(
            crash_helper::load_service_commit_details(repo_path, oid)?,
            "commit details",
        )
    }

    pub fn repository_name(repository: &GitRepositoryInfo) -> String {
        repository.name.clone()
    }

    pub fn repository_changes(repo_path: String) -> Result<Vec<gitmanager_core::models::WorktreeChange>, String> {
        decode(crash_helper::service_get_repository_changes(repo_path)?, "repository changes")
    }

    pub fn repository_files(
        repo_path: String,
        relative_path: String,
    ) -> Result<Vec<gitmanager_core::models::RepositoryFileEntry>, String> {
        decode(
            crash_helper::load_service_repository_files(repo_path, Some(relative_path), "local".to_string(), None)?,
            "repository directory",
        )
    }

    pub fn repository_item_properties(
        repo_path: String,
        relative_path: String,
    ) -> Result<gitmanager_core::repository_properties::RepositoryItemProperties, String> {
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
    ) -> Result<Vec<gitmanager_core::models::WorktreeChange>, String> {
        decode(
            crash_helper::service_stage_repository_paths(repo_path, paths)?,
            "staged repository changes",
        )
    }

    pub fn unstage_repository_paths(
        repo_path: String,
        paths: Vec<String>,
    ) -> Result<Vec<gitmanager_core::models::WorktreeChange>, String> {
        decode(
            crash_helper::service_unstage_repository_paths(repo_path, paths)?,
            "unstaged repository changes",
        )
    }

    pub fn preview_repository_commit(
        repo_path: String,
    ) -> Result<gitmanager_core::models::RepositoryCommitPreview, String> {
        decode(
            crash_helper::service_preview_repository_commit(repo_path)?,
            "repository commit preview",
        )
    }

    pub fn create_repository_commit(
        repo_path: String,
        message: String,
        expected_index_tree: String,
    ) -> Result<(String, Vec<gitmanager_core::models::WorktreeChange>), String> {
        decode(
            crash_helper::service_create_repository_commit(repo_path, message, expected_index_tree)?,
            "repository commit result",
        )
    }

    pub fn preview_repository_pull(
        repo_path: String,
    ) -> Result<gitmanager_core::models::PullPreview, String> {
        decode(
            crash_helper::service_preview_repository_pull(repo_path)?,
            "repository pull preview",
        )
    }

    pub fn prepare_repository_pull(
        repo_path: String,
        preview: gitmanager_core::models::PullPreview,
        mode: String,
    ) -> Result<gitmanager_core::models::PullExecutionResult, String> {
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
