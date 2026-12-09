use crash_helper::{EnqueueTaskRequest, ServiceStatus, TaskManagerSnapshot};
use gpui_kit::{Entity, Global};
use std::sync::Arc;
use gitmanager_core::{
    account_store::StoredAccount,
    app_preferences::AppPreferences,
    models::GitRepositoryInfo,
    notification_center::AppNotification,
    repository_index::IndexedRepoSummary,
};

/// One typed read of the service-owned workspace state.
/// Main and Mini both use this client; neither owns a competing repository or task model.
#[derive(Debug, Clone)]
pub struct WorkspaceSnapshot {
    pub service: ServiceStatus,
    pub repositories: IndexedRepoSummary,
    pub tasks: TaskManagerSnapshot,
    pub notifications: Vec<AppNotification>,
    pub preferences: AppPreferences,
    pub accounts: Vec<StoredAccount>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitManagerService;

/// One application-wide snapshot observed by every Main and Mini window.
/// The service remains the durable source of truth; this is only the UI cache.
#[derive(Clone, Default)]
pub struct WorkspaceStore {
    pub snapshot: Option<Arc<WorkspaceSnapshot>>,
    pub loading: bool,
    pub error: Option<String>,
    pub revision: u64,
}


/// App-wide lookup for the shared workspace model Entity.
#[derive(Clone)]
pub struct WorkspaceHandle(pub Entity<WorkspaceStore>);

impl Global for WorkspaceHandle {}

impl GitManagerService {
    pub fn load_workspace() -> Result<WorkspaceSnapshot, String> {
        // One authenticated request returns the complete UI snapshot and the
        // service status from the same response frame.
        let (service, payload) = crash_helper::service_load_workspace_snapshot()?;
        if service.service_generation < crash_helper::SERVICE_GENERATION
            || service.protocol_version < crash_helper::SERVICE_PROTOCOL_VERSION
        {
            return Err(format!(
                "The background service is outdated (generation {}, protocol {}). Restart GitManager to update it.",
                service.service_generation, service.protocol_version
            ));
        }

        let repositories = decode_field(&payload, "repositories", "repository index")?;
        let tasks = decode_field(&payload, "tasks", "TaskManager snapshot")?;
        let notifications = decode_field(&payload, "notifications", "notification history")?;
        let preferences = decode_field(&payload, "preferences", "application preferences")?;
        let accounts = decode_field(&payload, "accounts", "saved account metadata")?;

        Ok(WorkspaceSnapshot {
            service,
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

    pub fn repository_name(repository: &GitRepositoryInfo) -> String {
        repository.name.clone()
    }
}

fn decode_field<T: serde::de::DeserializeOwned>(
    payload: &serde_json::Value,
    field: &str,
    description: &str,
) -> Result<T, String> {
    let value = payload.get(field).cloned().ok_or_else(|| {
        format!("The background service omitted the {description} field from its workspace snapshot.")
    })?;
    decode(value, description)
}

fn decode<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
    description: &str,
) -> Result<T, String> {
    serde_json::from_value(value)
        .map_err(|error| format!("The background service returned an invalid {description}: {error}"))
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
