use crate::mini::MiniSurface;
use crash_helper::EnqueueTaskRequest;
use gitmanager_core::models::{CommitDetails, PullPreview, RepositoryCommitPreview, RepositoryFileEntry, WorktreeChange};
use crate::server::{GitManagerServer, WorkspaceHandle, WorkspaceStore};
use gpui_component::scroll::ScrollableElement;
use gpui_component::Disableable;
use gpui_kit::component::{
    h_flex, v_flex, StyledExt as _,
    ActiveTheme as _,
    Theme, ThemeMode,
    button::Button,
    Selectable as _,
    switch::Switch,
    input::{Input, InputEvent, InputState},
    Root,
};
use gpui_kit::{AppContext as _, Styled as _, *};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;


fn run_background_server_command(argument: &str) -> Result<(), String> {
    let app = std::env::current_exe()
        .map_err(|error| format!("Could not resolve the GitManager application path: {error}"))?;
    let parent = app.parent()
        .ok_or_else(|| "GitManager has no executable directory.".to_string())?;
    let server = parent.join(format!("gitmanager.server{}", std::env::consts::EXE_SUFFIX));
    if !server.is_file() {
        return Err(format!("The background server binary is missing: {}", server.display()));
    }
    let output = std::process::Command::new(&server)
        .arg(argument)
        .output()
        .map_err(|error| format!("Could not run the server registration helper: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if detail.is_empty() {
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    } else {
        detail
    };
    if detail.is_empty() {
        Err(format!("The server registration command exited with {}.", output.status))
    } else {
        Err(detail)
    }
}

fn install_background_server_startup() -> Result<(), String> {
    run_background_server_command("--install-user-service")
}

fn uninstall_background_server_startup() -> Result<(), String> {
    run_background_server_command("--uninstall-user-service")
}

fn format_bytes_for_ui(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 { value /= 1024.0; unit += 1; }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

fn element_key(value: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Repositories,
    Activity,
    Accounts,
    Settings,
    About,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Repositories => "Repositories",
            Self::Activity => "Activity",
            Self::Accounts => "Accounts",
            Self::Settings => "Settings",
            Self::About => "About GitManager",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Repositories => "Your local repositories and working trees.",
            Self::Activity => "Git operations, notifications, and reversible history.",
            Self::Accounts => "Saved provider identities and cached repository access.",
            Self::Settings => "Appearance and application behavior.",
            Self::About => "Build, framework, license, and project information.",
        }
    }
}

pub struct MainView {
    workspace: Entity<WorkspaceStore>,
    page: Page,
    notifications_open: bool,
    theme_dark: bool,
    setup_root: Option<PathBuf>,
    setup_step: u8,
    setup_error: Option<String>,
    setup_include_hidden: bool,
    setup_index_dependencies: bool,
    setup_show_dependencies: bool,
    setup_register_service: bool,
    selected_repo_id: Option<String>,
    repository_filter: Entity<InputState>,
    commit_message: Entity<InputState>,
    loaded_repo_path: Option<String>,
    browser_path: String,
    browser_entries: Vec<RepositoryFileEntry>,
    browser_loading: bool,
    browser_error: Option<String>,
    repo_changes: Vec<WorktreeChange>,
    repo_changes_loading: bool,
    repo_changes_error: Option<String>,
    repo_operation_status: Option<String>,
    selected_diff: Option<(String, bool, String)>,
    selected_commit_details: Option<CommitDetails>,
    commit_preview: Option<RepositoryCommitPreview>,
    pull_preview: Option<PullPreview>,
    pull_preview_error: Option<String>,
    _store_observer: Subscription,
    _filter_subscription: Subscription,
}

impl MainView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |this, store, cx| {
            let (theme_dark, matching_repo_id) = {
                let snapshot = store.read(cx).snapshot.as_ref();
                (
                    snapshot.map(|snapshot| snapshot.preferences.theme_mode == "dark"),
                    if this.selected_repo_id.is_none() {
                        this.loaded_repo_path.as_deref().and_then(|path| {
                            snapshot.and_then(|snapshot| {
                                snapshot.repositories.repositories.iter()
                                    .find(|repository| repository.path == path)
                                    .map(|repository| repository.id.clone())
                            })
                        })
                    } else {
                        None
                    },
                )
            };
            if let Some(theme_dark) = theme_dark {
                if this.theme_dark != theme_dark {
                    this.theme_dark = theme_dark;
                    Theme::change(
                        if theme_dark { ThemeMode::Dark } else { ThemeMode::Light },
                        None,
                        cx,
                    );
                }
            }
            if this.selected_repo_id.is_none() {
                this.selected_repo_id = matching_repo_id;
            }
            if this.loaded_repo_path.is_none() {
                if let Some(path) = this.workspace.read(cx).snapshot.as_ref()
                    .and_then(|snapshot| snapshot.repositories.repositories.first())
                    .map(|repository| repository.path.clone())
                {
                    this.load_repository_changes(path, cx);
                }
            }
            cx.notify();
        });
        let repository_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter repositories by name or path"));
        let commit_message = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message (max 200 characters)"));
        let filter_subscription = cx.subscribe_in(&repository_filter, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut view = Self {
            workspace: workspace.clone(),
            page: Page::Repositories,
            notifications_open: false,
            theme_dark: workspace.read(cx).snapshot.as_ref().map(|snapshot| snapshot.preferences.theme_mode == "dark").unwrap_or(false),
            setup_root: None,
            setup_step: 0,
            setup_error: None,
            setup_include_hidden: false,
            setup_index_dependencies: true,
            setup_show_dependencies: true,
            setup_register_service: true,
            selected_repo_id: None,
            repository_filter,
            commit_message,
            loaded_repo_path: None,
            browser_path: String::new(),
            browser_entries: Vec::new(),
            browser_loading: false,
            browser_error: None,
            repo_changes: Vec::new(),
            repo_changes_loading: false,
            repo_changes_error: None,
            repo_operation_status: None,
            selected_diff: None,
            selected_commit_details: None,
            commit_preview: None,
            pull_preview: None,
            pull_preview_error: None,
            _store_observer: observer,
            _filter_subscription: filter_subscription,
        };
        Theme::change(
            if view.theme_dark { ThemeMode::Dark } else { ThemeMode::Light },
            None,
            cx,
        );
        if workspace.read(cx).snapshot.is_none() {
            view.refresh(cx);
        } else if let Some(path) = workspace.read(cx).snapshot.as_ref()
            .and_then(|snapshot| snapshot.repositories.repositories.first())
            .map(|repository| repository.path.clone())
        {
            view.load_repository_changes(path, cx);
        }
        view
    }

    pub fn new_for_commit(
        window: &mut Window,
        repo_path: String,
        oid: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::new(window, cx);
        let selected_repo_id = view.workspace.read(cx).snapshot.as_ref()
            .and_then(|snapshot| snapshot.repositories.repositories.iter().find(|repository| repository.path == repo_path))
            .map(|repository| repository.id.clone());
        view.selected_repo_id = selected_repo_id;
        view.load_repository_changes(repo_path.clone(), cx);
        view.load_commit_details(repo_path, oid, cx);
        view
    }

    fn load_commit_details(&mut self, repo_path: String, oid: String, cx: &mut Context<Self>) {
        self.repo_operation_status = Some("Loading commit details…".to_string());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::commit_details(repo_path, oid)
            }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(details) => {
                        this.selected_commit_details = Some(details);
                        this.repo_operation_status = None;
                    }
                    Err(error) => this.repo_operation_status = Some(format!("Commit details unavailable: {error}")),
                }
                cx.notify();
            });
        }).detach();
    }

    fn nav_button(
        &self,
        id: &'static str,
        label: &'static str,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .label(label)
            .selected(self.page == page)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.workspace.update(cx, |store, cx| store.refresh(cx));
    }

    fn run_action<F>(&mut self, progress: &str, action: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> Result<String, String> + Send + 'static,
    {
        self.workspace.update(cx, |store, cx| {
            store.run_action(progress.to_string(), action, cx)
        });
    }

    fn request_scan(&mut self, cx: &mut Context<Self>) {
        self.run_action("Refreshing repository index…", || {
            GitManagerServer::request_scan().map(|_| "Repository scan requested".to_string())
        }, cx);
    }

    fn request_remote_check(&mut self, cx: &mut Context<Self>) {
        self.run_action("Checking remote repositories…", || {
            GitManagerServer::request_remote_check().map(|_| "Remote check requested".to_string())
        }, cx);
    }

    fn cancel_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action(&format!("Canceling task {task_id}…"), move || {
            GitManagerServer::cancel_task(task_id).map(|_| format!("Task {task_id} canceled"))
        }, cx);
    }

    fn enqueue_repository_task(
        &mut self,
        repo_name: String,
        disk_path: String,
        kind: &'static str,
        cx: &mut Context<Self>,
    ) {
        let kind = kind.to_string();
        let title = match kind.as_str() {
            "fetch" => "Fetch remote updates",
            "pull" => "Pull remote changes",
            _ => "Git operation",
        }.to_string();
        let progress_title = title.to_lowercase();
        let progress = format!("Queueing {progress_title} for {repo_name}…");
        self.run_action(&progress, move || {
            let id = GitManagerServer::enqueue_task(EnqueueTaskRequest {
                repo_name,
                disk_path,
                kind,
                title: Some(title),
                clone_url: None,
                commit_message: None,
                branch: None,
                paths: None,
            })?;
            Ok(format!("Task #{id} queued"))
        }, cx);
    }

    fn load_repository_files(&mut self, repo_path: String, relative_path: String, cx: &mut Context<Self>) {
        self.browser_path = relative_path.clone();
        self.browser_loading = true;
        self.browser_error = None;
        cx.notify();
        let requested_repo_path = repo_path.clone();
        let requested_relative_path = relative_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::repository_files(repo_path, relative_path)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.loaded_repo_path.as_deref() != Some(requested_repo_path.as_str())
                    || this.browser_path != requested_relative_path {
                    return;
                }
                this.browser_loading = false;
                match result {
                    Ok(entries) => {
                        this.browser_entries = entries;
                        this.browser_error = None;
                    }
                    Err(error) => this.browser_error = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn load_repository_changes(&mut self, repo_path: String, cx: &mut Context<Self>) {
        let repository_changed = self.loaded_repo_path.as_deref() != Some(repo_path.as_str());
        if repository_changed {
            self.browser_path.clear();
            self.browser_entries.clear();
            self.load_repository_files(repo_path.clone(), String::new(), cx);
        }
        if self.loaded_repo_path.as_deref() == Some(repo_path.as_str()) && !self.repo_changes_loading {
            return;
        }
        self.loaded_repo_path = Some(repo_path.clone());
        if repository_changed {
            self.repo_changes.clear();
        }
        self.repo_changes_loading = true;
        self.repo_changes_error = None;
        self.repo_operation_status = Some("Loading working-tree changes…".to_string());
        self.selected_diff = None;
        self.commit_preview = None;
        self.pull_preview = None;
        cx.notify();

        let requested_repo_path = repo_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::repository_changes(repo_path)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.loaded_repo_path.as_deref() != Some(requested_repo_path.as_str()) {
                    return;
                }
                this.repo_changes_loading = false;
                match result {
                    Ok(changes) => {
                        this.repo_changes = changes;
                        this.repo_changes_error = None;
                        this.repo_operation_status = None;
                    }
                    Err(error) => {
                        this.repo_changes_error = Some(error.clone());
                        this.repo_operation_status = Some(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn run_repository_change<F>(
        &mut self,
        repo_path: String,
        status: &'static str,
        action: F,
        cx: &mut Context<Self>,
    )
    where
        F: FnOnce() -> Result<Vec<WorktreeChange>, String> + Send + 'static,
    {
        if self.repo_changes_loading {
            self.repo_operation_status = Some("Another repository operation is already running.".to_string());
            cx.notify();
            return;
        }
        self.loaded_repo_path = Some(repo_path);
        self.repo_changes_loading = true;
        self.repo_changes_error = None;
        self.repo_operation_status = Some(status.to_string());
        self.selected_diff = None;
        self.commit_preview = None;
        self.pull_preview = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { action() }).await;
            let _ = this.update(cx, |this, cx| {
                this.repo_changes_loading = false;
                match result {
                    Ok(changes) => {
                        this.repo_changes = changes;
                        this.repo_changes_error = None;
                        this.repo_operation_status = Some("Working tree updated".to_string());
                        let workspace = this.workspace.clone();
                        workspace.update(cx, |store, cx| store.refresh(cx));
                    }
                    Err(error) => {
                        this.repo_changes_error = Some(error.clone());
                        this.repo_operation_status = Some(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn stage_repository_file(&mut self, repo_path: String, relative_path: String, cx: &mut Context<Self>) {
        let action_path = repo_path.clone();
        self.run_repository_change(repo_path, "Staging selected file…", move || {
            GitManagerServer::stage_repository_paths(action_path, vec![relative_path])
        }, cx);
    }

    fn unstage_repository_file(&mut self, repo_path: String, relative_path: String, cx: &mut Context<Self>) {
        let action_path = repo_path.clone();
        self.run_repository_change(repo_path, "Unstaging selected file…", move || {
            GitManagerServer::unstage_repository_paths(action_path, vec![relative_path])
        }, cx);
    }

    fn load_repository_diff(
        &mut self,
        repo_path: String,
        relative_path: String,
        staged: bool,
        cx: &mut Context<Self>,
    ) {
        self.repo_operation_status = Some("Loading file diff…".to_string());
        self.selected_diff = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let request_path = repo_path.clone();
            let request_file = relative_path.clone();
            let result = cx.background_spawn(async move {
                GitManagerServer::read_repository_diff(request_path, request_file, staged)
            }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(diff) => {
                        this.selected_diff = Some((relative_path, staged, diff));
                        this.repo_operation_status = None;
                    }
                    Err(error) => this.repo_operation_status = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn preview_repository_commit(&mut self, repo_path: String, cx: &mut Context<Self>) {
        self.repo_operation_status = Some("Building a commit preview…".to_string());
        self.commit_preview = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::preview_repository_commit(repo_path)
            }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(preview) => {
                        this.repo_changes = preview.changes.clone();
                        this.commit_preview = Some(preview);
                        this.repo_operation_status = None;
                    }
                    Err(error) => this.repo_operation_status = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn create_repository_commit(&mut self, repo_path: String, cx: &mut Context<Self>) {
        if self.repo_changes_loading {
            self.repo_operation_status = Some("Wait for the current repository operation to finish.".to_string());
            cx.notify();
            return;
        }
        let message = self.commit_message.read(cx).value().trim().to_string();
        if message.is_empty() {
            self.repo_operation_status = Some("Enter a commit message first.".to_string());
            cx.notify();
            return;
        }
        let Some(preview) = self.commit_preview.clone() else {
            self.repo_operation_status = Some("Preview the staged index before committing.".to_string());
            cx.notify();
            return;
        };
        let expected_index_tree = preview.index_tree;
        self.repo_changes_loading = true;
        self.repo_operation_status = Some("Creating commit…".to_string());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::create_repository_commit(repo_path, message, expected_index_tree)
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.repo_changes_loading = false;
                match result {
                    Ok((oid, changes)) => {
                        this.repo_changes = changes;
                        this.commit_preview = None;
                        this.selected_diff = None;
                        this.repo_changes_error = None;
                        this.repo_operation_status = Some(format!("Created commit {}", oid.chars().take(12).collect::<String>()));
                        let workspace = this.workspace.clone();
                        workspace.update(cx, |store, cx| store.refresh(cx));
                    }
                    Err(error) => this.repo_operation_status = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn execute_repository_pull(&mut self, repo_path: String, cx: &mut Context<Self>) {
        if self.repo_changes_loading {
            self.repo_operation_status = Some("Wait for the current repository operation to finish.".to_string());
            cx.notify();
            return;
        }
        let Some(preview) = self.pull_preview.clone() else {
            self.repo_operation_status = Some("Create a fresh pull preview before syncing.".to_string());
            cx.notify();
            return;
        };
        if !preview.can_pull {
            self.repo_operation_status = Some("This branch is not a fast-forward pull candidate.".to_string());
            cx.notify();
            return;
        }
        let mode = if preview.changes.is_empty() { "none" } else { "stash" }.to_string();
        self.repo_changes_loading = true;
        self.repo_operation_status = Some(if mode == "stash" {
            "Saving local changes to a stash, then pulling…".to_string()
        } else {
            "Applying fast-forward pull…".to_string()
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                let changes_path = repo_path.clone();
                let pull = GitManagerServer::prepare_repository_pull(repo_path, preview, mode);
                let changes = GitManagerServer::repository_changes(changes_path);
                (pull, changes)
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.repo_changes_loading = false;
                let (pull, changes) = result;
                if let Ok(changes) = changes {
                    this.repo_changes = changes;
                    this.repo_changes_error = None;
                }
                this.pull_preview = None;
                match pull {
                    Ok(pull) => {
                        this.pull_preview = None;
                        this.pull_preview_error = None;
                        this.repo_operation_status = Some(if pull.stash_created {
                            format!("{} Local changes remain saved in your Git stash.", pull.message)
                        } else {
                            pull.message
                        });
                    }
                    Err(error) => {
                        this.repo_operation_status = Some(error.clone());
                        this.pull_preview_error = Some(error);
                    }
                }
                let workspace = this.workspace.clone();
                workspace.update(cx, |store, cx| store.refresh(cx));
                cx.notify();
            });
        }).detach();
    }

    fn preview_repository_pull(&mut self, repo_path: String, cx: &mut Context<Self>) {
        self.repo_operation_status = Some("Checking remote and local pull state…".to_string());
        self.pull_preview = None;
        self.pull_preview_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::preview_repository_pull(repo_path)
            }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(preview) => {
                        this.pull_preview = Some(preview);
                        this.pull_preview_error = None;
                        this.repo_operation_status = None;
                    }
                    Err(error) => {
                        this.pull_preview_error = Some(error.clone());
                        this.repo_operation_status = Some(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn undo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state before Undo…", move || {
            GitManagerServer::undo(task_id)
        }, cx);
    }

    fn redo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state before Redo…", move || {
            GitManagerServer::redo(task_id)
        }, cx);
    }

    fn mark_notification_read(&mut self, id: String, cx: &mut Context<Self>) {
        self.run_action("Marking notification as read…", move || {
            GitManagerServer::mark_notification_read(id).map(|_| "Notification marked as read".to_string())
        }, cx);
    }

    fn dismiss_notification(&mut self, id: String, cx: &mut Context<Self>) {
        self.run_action("Dismissing notification…", move || {
            GitManagerServer::dismiss_notification(id).map(|_| "Notification dismissed".to_string())
        }, cx);
    }

    fn set_queue_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.run_action(
            if paused { "Pausing queued work…" } else { "Resuming queued work…" },
            move || GitManagerServer::set_queue_paused(paused)
                .map(|_| if paused { "Task queue paused".to_string() } else { "Task queue resumed".to_string() }),
            cx,
        );
    }

    fn update_preferences(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut gitmanager_core::app_preferences::AppPreferences),
    ) {
        let Some(mut preferences) = self.workspace.read(cx)
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.preferences.clone())
        else {
            return;
        };
        update(&mut preferences);
        self.run_action("Saving preferences…", move || {
            GitManagerServer::save_preferences(preferences)
                .map(|_| "Preferences saved".to_string())
        }, cx);
    }

    fn open_item_properties(&mut self, repo_path: String, relative_path: String, cx: &mut Context<Self>) {
        self.repo_operation_status = Some(format!("Loading properties for {relative_path}…"));
        cx.notify();
        let properties_repo_path = repo_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::repository_item_properties(repo_path, relative_path)
            }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(properties) => {
                        let options = WindowOptions {
                            window_bounds: Some(WindowBounds::centered(None, size(px(440.), px(560.)), cx)),
                            window_min_size: Some(size(px(380.), px(420.))),
                            app_id: Some("gitmanager-properties".into()),
                            ..Default::default()
                        };
                        cx.open_window(options, move |window, cx| {
                            let view = cx.new(move |cx| MiniSurface::new_properties(properties, properties_repo_path, cx));
                            cx.new(|cx| Root::new(view, window, cx))
                        }).detach_and_log_err(cx);
                        this.repo_operation_status = None;
                    }
                    Err(error) => this.repo_operation_status = Some(format!("Properties unavailable: {error}")),
                }
                cx.notify();
            });
        }).detach();
    }

    fn open_mini(&self, cx: &mut Context<Self>) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(420.), px(460.)), cx)),
            window_min_size: Some(size(px(380.), px(320.))),
            app_id: Some("gitmanager-mini".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| MiniSurface::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    }

    fn render_heading(&self) -> Div {
        div()
            .v_flex()
            .gap_1()
            .child(div().text_xl().font_bold().child(self.page.title()))
            .child(
                div()
                    .text_sm()
                    
                    .child(self.page.description()),
            )
    }

    fn render_status(&self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        if store.loading {
            return div().p_2().text_sm().text_color(cx.theme().muted_foreground)
                .child("Loading workspace…");
        }
        if let Some(snapshot) = &store.snapshot {
            let state = if snapshot.server.suspended {
                "Paused"
            } else if snapshot.server.indexing {
                "Indexing repositories"
            } else if snapshot.server.remote_check_running || snapshot.server.remote_check_pending {
                "Checking remotes"
            } else {
                "Ready"
            };
            return div().text_xs().text_color(cx.theme().muted_foreground)
                .child(format!("Server · {state}"));
        }
        div()
    }

    fn render_repository_workspace(&mut self, repo_path: String, has_remote: bool, cx: &mut Context<Self>) -> Div {
        let mut rows = v_flex().gap_2();
        let staged_count = self.repo_changes.iter().filter(|change| change.staged).count();
        for change in self.repo_changes.iter().take(100) {
            let relative_path = change.path.clone();
            let mut row = h_flex()
                .items_center()
                .gap_2()
                .p_2()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .v_flex()
                        .gap_1()
                        .child(div().text_sm().font_medium().child(relative_path.clone()))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground)
                            .child(format!("Index: {} · Working tree: {}", change.index_status, change.worktree_status))),
                );

            if change.worktree_status != "Clean" {
                let stage_repo = repo_path.clone();
                let stage_file = relative_path.clone();
                row = row.child(
                    Button::new(("stage-file", element_key(&relative_path)))
                        .label("Stage")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.stage_repository_file(stage_repo.clone(), stage_file.clone(), cx);
                        })),
                );
            }
            if change.staged {
                let unstage_repo = repo_path.clone();
                let unstage_file = relative_path.clone();
                row = row.child(
                    Button::new(("unstage-file", element_key(&relative_path)))
                        .label("Unstage")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.unstage_repository_file(unstage_repo.clone(), unstage_file.clone(), cx);
                        })),
                );
                let diff_repo = repo_path.clone();
                let diff_file = relative_path.clone();
                row = row.child(
                    Button::new(("staged-diff", element_key(&relative_path)))
                        .label("Staged diff")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_repository_diff(diff_repo.clone(), diff_file.clone(), true, cx);
                        })),
                );
            }
            if change.worktree_status != "Clean" {
                let diff_repo = repo_path.clone();
                let diff_file = relative_path.clone();
                row = row.child(
                    Button::new(("working-diff", element_key(&relative_path)))
                        .label("Working diff")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_repository_diff(diff_repo.clone(), diff_file.clone(), false, cx);
                        })),
                );
            }
            let properties_repo = repo_path.clone();
            let properties_path = relative_path.clone();
            row = row.child(
                Button::new(("file-properties", element_key(&relative_path)))
                    .label("Properties")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_item_properties(properties_repo.clone(), properties_path.clone(), cx);
                    })),
            );
            rows = rows.child(row);
        }

        if self.repo_changes_loading {
            rows = rows.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Loading repository changes…"));
        } else if let Some(error) = &self.repo_changes_error {
            rows = rows.child(div().text_sm().child(error.clone()));
        } else if self.repo_changes.is_empty() {
            rows = rows.child(div().p_2().text_sm().child("Working tree clean."));
        } else if self.repo_changes.len() > 100 {
            rows = rows.child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child(format!("Showing 100 of {} changed files", self.repo_changes.len())));
        }

        let mut browser_rows = v_flex().gap_2();
        for entry in self.browser_entries.iter().take(200) {
            let entry_path = entry.path.clone();
            let mut browser_row = h_flex().items_center().gap_2().p_2()
                .border_1().border_color(cx.theme().border)
                .child(div().flex_1().min_w_0().text_sm().child(if entry.is_dir { format!("▸  {}", entry.name) } else { entry.name.clone() }))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(if entry.is_dir { "Folder".to_string() } else { format_bytes_for_ui(entry.size_bytes) }));
            if entry.is_dir {
                let open_repo = repo_path.clone();
                let open_path = entry_path.clone();
                browser_row = browser_row.child(Button::new(("open-folder", element_key(&entry_path))).label("Open")
                    .on_click(cx.listener(move |this, _, _, cx| this.load_repository_files(open_repo.clone(), open_path.clone(), cx))));
            }
            let properties_repo = repo_path.clone();
            let properties_path = entry_path.clone();
            browser_row = browser_row.child(Button::new(("browser-properties", element_key(&entry_path))).label("Properties")
                .on_click(cx.listener(move |this, _, _, cx| this.open_item_properties(properties_repo.clone(), properties_path.clone(), cx))));
            browser_rows = browser_rows.child(browser_row);
        }
        if self.browser_loading {
            browser_rows = browser_rows.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Loading folder…"));
        } else if let Some(error) = &self.browser_error {
            browser_rows = browser_rows.child(div().text_sm().child(error.clone()));
        } else if self.browser_entries.is_empty() {
            browser_rows = browser_rows.child(div().text_sm().text_color(cx.theme().muted_foreground).child("This folder is empty."));
        }
        let browser_parent = self.browser_path.rsplit_once('/').map(|(parent, _)| parent.to_string()).unwrap_or_default();
        let browser_up = repo_path.clone();
        let browser_panel = v_flex().gap_2()
            .child(h_flex().items_center().gap_2()
                .child(div().font_medium().child("Files and folders"))
                .child(div().flex_1())
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(if self.browser_path.is_empty() { "/".to_string() } else { format!("/{}", self.browser_path) }))
                .child(Button::new("browser-up").label("Up").disabled(self.browser_path.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| this.load_repository_files(browser_up.clone(), browser_parent.clone(), cx)))))
            .child(browser_rows);

        let refresh_path = repo_path.clone();
        let preview_path = repo_path.clone();
        let commit_path = repo_path.clone();
        let pull_path = repo_path.clone();
        let pull_action_path = repo_path.clone();
        let mut panel = div()
            .v_flex()
            .gap_3()
            .child(div().font_medium().child(format!("Working tree · {} staged", staged_count)))
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("refresh-repository-changes").label("Refresh files").on_click(cx.listener(move |this, _, _, cx| {
                        this.loaded_repo_path = None;
                        this.load_repository_changes(refresh_path.clone(), cx);
                    })))
                    .child(Button::new("preview-repository-commit").label("Preview commit").on_click(cx.listener(move |this, _, _, cx| {
                        this.preview_repository_commit(preview_path.clone(), cx);
                    }))),
            )
            .child(rows)
            .child(browser_panel)
            .child(div().font_medium().child("Commit"))
            .child(Input::new(&self.commit_message))
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("create-repository-commit").label("Commit staged files").on_click(cx.listener(move |this, _, _, cx| {
                        this.create_repository_commit(commit_path.clone(), cx);
                    }))),
            );

        if let Some(preview) = &self.commit_preview {
            let preview_staged = preview.changes.iter().filter(|change| change.staged).count();
            let tree = preview.index_tree.chars().take(12).collect::<String>();
            panel = panel.child(
                div().p_2().border_1().border_color(cx.theme().border)
                    .text_sm()
                    .child(format!("Commit preview · {preview_staged} staged file(s) · index {tree}")),
            );
        }

        if let Some((file, staged, diff)) = &self.selected_diff {
            panel = panel.child(
                div()
                    .v_flex()
                    .gap_2()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(div().font_medium().child(format!("{} diff · {}", if *staged { "Staged" } else { "Working tree" }, file)))
                    .child(div().text_sm().child(diff.clone())),
            );
        }

        if has_remote {
            panel = panel
                .child(div().font_medium().child("Pull preview"))
                .child(Button::new("preview-repository-pull").label("Check pull changes").on_click(cx.listener(move |this, _, _, cx| {
                    this.preview_repository_pull(pull_path.clone(), cx);
                })));

            if let Some(preview) = &self.pull_preview {
                let can_pull = preview.can_pull;
                let has_local_changes = !preview.changes.is_empty();
                panel = panel.child(
                    div().v_flex().gap_1().p_3().border_1().border_color(cx.theme().border)
                        .child(div().font_medium().child(format!("{} → {}/{}", preview.branch, preview.remote_name, preview.remote_branch)))
                        .child(format!("{} ahead · {} behind", preview.commits_ahead, preview.commits_behind))
                        .child(format!("{} local change(s)", preview.changes.len()))
                        .child(if can_pull { "Fast-forward pull is available." } else { "Pull is blocked by the current branch state." }),
                );
                if can_pull {
                    let label = if has_local_changes { "Stash changes & pull" } else { "Pull fast-forward" };
                    panel = panel.child(
                        Button::new("execute-repository-pull")
                            .label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.execute_repository_pull(pull_action_path.clone(), cx);
                            })),
                    );
                }
            }
            if let Some(error) = &self.pull_preview_error {
                panel = panel.child(div().text_sm().child(error.clone()));
            }
        }
        if let Some(status) = &self.repo_operation_status {
            panel = panel.child(div().text_sm().text_color(cx.theme().muted_foreground).child(status.clone()));
        }

        if let Some(details) = &self.selected_commit_details {
            panel = panel.child(div().v_flex().gap_2().p_3().border_1().border_color(cx.theme().border)
                .child(div().font_medium().child(format!("Commit · {}", details.short_oid)))
                .child(div().text_sm().child(details.summary.clone()))
                .child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .child(format!("{} <{}> · {}", details.author_name, details.author_email, details.authored_at)))
                .child(div().text_sm().child(details.message.clone()))
                .child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .child(format!("{} files · +{} · -{}", details.files_changed, details.insertions, details.deletions))));
        }
        panel
    }

    fn render_repositories(&mut self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let mut list = v_flex().gap_2();
        let filter = self.repository_filter.read(cx).value().to_string().to_lowercase();
        if let Some(snapshot) = &store.snapshot {
            let filtered_repositories = snapshot.repositories.repositories.iter()
                .filter(|repository| {
                    filter.is_empty()
                        || repository.name.to_lowercase().contains(&filter)
                        || repository.path.to_lowercase().contains(&filter)
                })
                .collect::<Vec<_>>();
            list = list.child(Input::new(&self.repository_filter));
            for (index, repository) in filtered_repositories.iter().take(80).enumerate() {
                let id = repository.id.clone();
                let repository_path = repository.path.clone();
                let selected = self.selected_repo_id.as_deref() == Some(repository.id.as_str())
                    || (self.selected_repo_id.is_none() && index == 0);
                let label = format!("{}   ·   {}", repository.name, repository.current_branch);
                let task = snapshot.tasks.groups.iter()
                    .find(|group| group.repo_name == repository.name)
                    .and_then(|group| group.tasks.iter()
                        .find(|task| task.status == "running" || task.status == "queued"));
                let task_line = task.map(|task| {
                    format!("{} · {}% · {}", task.title, task.progress, task.phase)
                });
                let activity = if let Some(task_line) = task_line {
                    format!("⟳  {task_line}")
                } else if repository.dirty_files_count > 0 {
                    format!("{} local change(s)", repository.dirty_files_count)
                } else {
                    "Working tree clean".to_string()
                };
                list = list.child(
                    div()
                        .v_flex()
                        .gap_1()
                        .p_2()
                        .bg(cx.theme().colors.group_box)
                        .border_1()
                        .border_color(if selected { rgb(0x4f83b8) } else if self.theme_dark { rgb(0x424b58) } else { rgb(0xd8dee8) })
                        .child(
                            Button::new(("repository", element_key(&repository.id)))
                                .label(label)
                                .selected(selected)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.selected_repo_id = Some(id.clone());
                                    this.load_repository_changes(repository_path.clone(), cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(if task.is_some() { rgb(0x62a7e8) } else if self.theme_dark { rgb(0xa4afbd) } else { rgb(0x687586) })
                                .child(activity),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(if self.theme_dark { rgb(0xa4afbd) } else { rgb(0x7b8492) })
                                .child(format!("{} · {} changed · {}", repository.current_branch, repository.dirty_files_count, if repository.has_remote { "Remote" } else { "Local" })),
                        ),
                );
            }
            if snapshot.repositories.repositories.is_empty() {
                list = list.child(
                    div()
                        .p_4()
                        .child(div().font_medium().child("No repositories indexed"))
                        .child(div().text_sm().child("Run a scan to find local Git repositories.")),
                );
            } else if filtered_repositories.is_empty() {
                list = list.child(div().p_3().text_sm().child("No repositories match this filter."));
            } else if filtered_repositories.len() > 80 {
                list = list.child(
                    div()
                        .text_sm()
                        .child(format!("Showing 80 of {} matching repositories", filtered_repositories.len())),
                );
            }
        } else if store.loading {
            for _ in 0..5 {
                list = list.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_3()
                        .bg(cx.theme().colors.group_box)
                        .border_1()
                        .border_color(if self.theme_dark { rgb(0x424b58) } else { rgb(0xe0e5ec) })
                        .child(div().h_3().w_32().bg(cx.theme().muted))
                        .child(div().h_2().w_48().bg(cx.theme().muted)),
                );
            }
        } else {
            list = list.child(div().p_4().child("Repository data is not available."));
        }

        let detail_filter = self.repository_filter.read(cx).value().to_string().to_lowercase();
        let detail = store.snapshot.as_ref().and_then(|snapshot| {
            snapshot.repositories.repositories.iter()
                .find(|repo| {
                    self.selected_repo_id.as_deref() == Some(repo.id.as_str())
                        && (detail_filter.is_empty()
                            || repo.name.to_lowercase().contains(&detail_filter)
                            || repo.path.to_lowercase().contains(&detail_filter))
                })
                .or_else(|| snapshot.repositories.repositories.iter().find(|repo| {
                    detail_filter.is_empty()
                        || repo.name.to_lowercase().contains(&detail_filter)
                        || repo.path.to_lowercase().contains(&detail_filter)
                }))
        });
        if let Some(path) = detail.map(|repository| repository.path.clone()) {
            if self.loaded_repo_path.as_deref() != Some(path.as_str()) {
                self.load_repository_changes(path, cx);
            }
        }

        let detail_view = if let Some(repository) = detail {
            let repo_name = repository.name.clone();
            let disk_path = repository.path.clone();
            let has_remote = repository.has_remote;
            let mut actions = h_flex().gap_2();
            if has_remote {
                let fetch_name = repo_name.clone();
                let fetch_path = disk_path.clone();
                actions = actions.child(
                    Button::new("repository-fetch").label("Fetch").on_click(cx.listener(move |this, _, _, cx| {
                        this.enqueue_repository_task(fetch_name.clone(), fetch_path.clone(), "fetch", cx);
                    })),
                );
            }
            let workspace_panel = self.render_repository_workspace(disk_path.clone(), has_remote, cx);
            div()
                .v_flex()
                .gap_3()
                .child(div().text_lg().font_semibold().child(repository.name.clone()))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(repository.path.clone()))
                .child(actions)
                .child(div().font_medium().child("Repository status"))
                .child(format!("Branch   {}", repository.current_branch))
                .child(format!("Changes   {}", repository.dirty_files_count))
                .child(format!("Commits loaded   {}", repository.total_commits_loaded))
                .child(format!("Remote   {}", if has_remote { "Configured" } else { "Local only" }))
                .child(format!("Provider   {}", if repository.primary_provider.is_empty() { "Local" } else { repository.primary_provider.as_str() }))
                .child(workspace_panel)
        } else {
            div()
                .v_flex()
                .gap_2()
                .child(div().font_medium().child("Select a repository"))
                .child(div().text_sm().child("Repository details and Git actions will appear here."))
        };

        let overview = if let Some(snapshot) = &store.snapshot {
            let repository_count = snapshot.repositories.repositories.len();
            let dirty_count = snapshot.repositories.repositories.iter()
                .filter(|repository| repository.dirty_files_count > 0)
                .count();
            h_flex()
                .gap_2()
                .child(
                    div().flex_1().p_3().border_1().border_color(cx.theme().border)
                        .v_flex().gap_1()
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Repositories"))
                        .child(div().text_lg().font_semibold().child(repository_count.to_string()))
                )
                .child(
                    div().flex_1().p_3().border_1().border_color(cx.theme().border)
                        .v_flex().gap_1()
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child("With local changes"))
                        .child(div().text_lg().font_semibold().child(dirty_count.to_string()))
                )
                .child(
                    div().flex_1().p_3().border_1().border_color(cx.theme().border)
                        .v_flex().gap_1()
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Running / queued"))
                        .child(div().text_lg().font_semibold().child(format!("{} / {}", snapshot.tasks.total_running, snapshot.tasks.total_queued)))
                )
        } else {
            div().child("Workspace summary unavailable")
        };

        div()
            .v_flex()
            .gap_4()
            .child(self.render_heading())
            .child(overview)
            .child(
                h_flex()
                    .gap_2()
                    .child(Button::new("refresh-workspace").label("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                    .child(Button::new("scan-repositories").label("Scan").on_click(cx.listener(|this, _, _, cx| this.request_scan(cx))))
                    .child(Button::new("check-remotes").label("Check remotes").on_click(cx.listener(|this, _, _, cx| this.request_remote_check(cx))))
                    .child(Button::new("open-mini").label("Open Mini").on_click(cx.listener(|this, _, _, cx| this.open_mini(cx)))),
            )
            .child(self.render_status(store, cx))
            .child(
                h_flex()
                    .items_stretch()
                    .gap_4()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w_64()
                            .min_w_0()
                            .v_flex()
                            .gap_2()
                            .child(div().font_medium().child("Local repositories"))
                            .child(list),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p_4()
                            .bg(cx.theme().colors.group_box)
                            .border_1()
                            .border_color(if self.theme_dark { rgb(0x424b58) } else { rgb(0xd9e0e8) })
                            .child(detail_view),
                    ),
            )
    }

    fn render_activity(&self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let Some(snapshot) = &store.snapshot else {
            return div().v_flex().gap_4().child(self.render_heading()).child(self.render_status(store, cx));
        };

        let queue_paused = snapshot.tasks.paused;
        let mut tasks = v_flex().gap_2();
        let mut visible_tasks = 0usize;
        for group in &snapshot.tasks.groups {
            for task in &group.tasks {
                if visible_tasks >= 12 { break; }
                visible_tasks += 1;
                let task_id = task.id;
                let can_cancel = task.status == "queued" || task.status == "running";
                let mut row = h_flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .gap_1()
                            .child(div().font_medium().child(format!("{} · {}", group.repo_name, task.title)))
                            .child(div().text_sm().child(format!("{} · {}% · {}", task.status, task.progress, task.phase))),
                    );
                if can_cancel {
                    row = row.child(Button::new(("cancel-task", task_id)).label("Cancel").on_click(cx.listener(move |this, _, _, cx| this.cancel_task(task_id, cx))));
                }
                tasks = tasks.child(row);
            }
        }
        if visible_tasks == 0 {
            tasks = tasks.child(div().p_3().child("No active or queued tasks."));
        }

        let mut history = v_flex().gap_2();
        for entry in snapshot.tasks.history.iter().take(8) {
            let mut row = h_flex()
                .items_center()
                .gap_3()
                .p_3()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .v_flex()
                        .gap_1()
                        .child(div().font_medium().child(format!("{} · {}", entry.repo_name, entry.title)))
                        .child(div().text_sm().child(format!("{} · {}", entry.status, entry.revert_note))),
                );
            if entry.reversible && entry.status == "applied" {
                let task_id = entry.id;
                row = row.child(Button::new(("undo-task", task_id)).label("Undo").on_click(cx.listener(move |this, _, _, cx| this.undo_task(task_id, cx))));
            } else if entry.reversible && entry.status == "reverted" {
                let task_id = entry.id;
                row = row.child(Button::new(("redo-task", task_id)).label("Redo").on_click(cx.listener(move |this, _, _, cx| this.redo_task(task_id, cx))));
            }
            history = history.child(row);
        }
        if snapshot.tasks.history.is_empty() {
            history = history.child(div().p_3().child("No completed task history yet."));
        }

        let mut notifications = v_flex().gap_2();
        for notification in snapshot.notifications.iter().take(6) {
            let id = notification.id.clone();
            let dismiss_id = id.clone();
            let mut row = div()
                .v_flex()
                .gap_2()
                .p_3()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().font_medium().child(notification.title.clone()))
                .child(div().text_sm().child(notification.body.clone()));
            row = row.child(
                h_flex()
                    .gap_2()
                    .child(Button::new(("read-notification", element_key(&id))).label("Mark read").on_click(cx.listener(move |this, _, _, cx| this.mark_notification_read(id.clone(), cx))))
                    .child(Button::new(("dismiss-notification", element_key(&dismiss_id))).label("Dismiss").on_click(cx.listener(move |this, _, _, cx| this.dismiss_notification(dismiss_id.clone(), cx)))),
            );
            notifications = notifications.child(row);
        }
        if snapshot.notifications.is_empty() {
            notifications = notifications.child(div().p_3().child("No notifications."));
        }

        div()
            .v_flex()
            .gap_4()
            .child(self.render_heading())
            .child(
                h_flex()
                    .gap_2()
                    .child(div().font_medium().child(format!("{} running · {} queued", snapshot.tasks.total_running, snapshot.tasks.total_queued)))
                    .child(Button::new("toggle-task-queue").label(if queue_paused { "Resume queue" } else { "Pause queue" }).on_click(cx.listener(move |this, _, _, cx| this.set_queue_paused(!queue_paused, cx))))
                    .child(Button::new("activity-refresh").label("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                    .child(Button::new("activity-mini").label("Open Mini").on_click(cx.listener(|this, _, _, cx| this.open_mini(cx)))),
            )
            .child(div().font_medium().child("Active tasks"))
            .child(tasks)
            .child(div().font_medium().child("Recent history"))
            .child(history)
            .child(div().font_medium().child("Notifications"))
            .child(notifications)
    }

    fn render_accounts(&self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let Some(snapshot) = &store.snapshot else {
            return div().v_flex().gap_4().child(self.render_heading()).child(self.render_status(store, cx));
        };
        let mut accounts = v_flex().gap_2();
        {
            for account in &snapshot.accounts {
                accounts = accounts.child(
                    div()
                        .v_flex()
                        .gap_1()
                        .p_3()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(div().font_medium().child(format!("{} · {}", account.metadata.display_name, account.metadata.account_login)))
                        .child(div().text_sm().child(format!("{} · {} cached repositories", account.metadata.provider, account.repositories.len())))
                        .child(div().text_sm().child(account.metadata.profile_url.clone())),
                );
            }
            if snapshot.accounts.is_empty() {
                accounts = accounts.child(
                    div()
                        .p_4()
                        .child(div().font_medium().child("No provider accounts connected"))
                        .child(div().text_sm().child("Saved account metadata will appear here after an account is connected.")),
                );
            }
        }
        div().v_flex().gap_4().child(self.render_heading()).child(accounts)
    }

    fn security_worker_available() -> bool {
        // Fail closed until gitmanager.server exposes an authenticated worker
        // health/capability response over the existing IPC session. Checking
        // whether a sidecar file exists is not proof that the worker is alive.
        false
    }


    fn pick_setup_root(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose the folder containing your repositories".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        this.setup_root = paths.into_iter().next();
                        this.setup_error = None;
                    }
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(error)) => {
                        this.setup_error = Some(format!("Could not open the folder picker: {error}"));
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn finish_first_run(&mut self, store: &WorkspaceStore, cx: &mut Context<Self>) {
        let Some(root) = self.setup_root.clone() else {
            self.setup_error = Some("Choose your repository folder before continuing.".to_string());
            cx.notify();
            return;
        };
        let canonical_root = match std::fs::canonicalize(&root) {
            Ok(path) if path.is_dir() => path,
            Ok(_) => {
                self.setup_error = Some("The selected path is not a directory.".to_string());
                cx.notify();
                return;
            }
            Err(error) => {
                self.setup_error = Some(format!("The selected folder is unavailable: {error}"));
                cx.notify();
                return;
            }
        };

        let mut preferences = store.snapshot.as_ref()
            .map(|snapshot| snapshot.preferences.clone())
            .unwrap_or_default();
        preferences.scan_roots = vec![canonical_root.to_string_lossy().to_string()];
        preferences.include_hidden_dirs = self.setup_include_hidden;
        preferences.index_dependency_repositories = self.setup_index_dependencies;
        preferences.show_dependency_repositories = self.setup_show_dependencies;
        preferences.first_run_complete = true;

        let register_service = self.setup_register_service;
        self.setup_error = None;
        self.run_action("Preparing GitManager and starting repository indexing…", move || {
            GitManagerServer::save_preferences(preferences)?;
            GitManagerServer::request_scan()?;
            if register_service {
                match install_background_server_startup() {
                    Ok(()) => Ok("Setup complete. Repository indexing has started and the background server is registered for future sign-ins.".to_string()),
                    Err(error) => Ok(format!("Setup complete and indexing has started, but automatic server startup could not be registered: {error}")),
                }
            } else {
                Ok("Setup complete. Repository indexing has started. The background server will run while GitManager is open.".to_string())
            }
        }, cx);
    }

    fn render_first_run_setup(&mut self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let selected_root = self.setup_root.as_ref()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_else(|| "No folder selected".to_string());
        let mut panel = div()
            .w_full()
            .max_w(px(720.))
            .v_flex()
            .gap_4()
            .p_6()
            .bg(cx.theme().colors.group_box)
            .border_1()
            .border_color(cx.theme().border)
            .child(div().text_xl().font_semibold().child("Set up GitManager"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child(if self.setup_step == 0 {
                    "Step 1 of 2 · Choose your repository folder."
                } else {
                    "Step 2 of 2 · Choose how GitManager indexes repositories."
                }));

        if self.setup_step == 0 {
            panel = panel
                .child(div().font_medium().child("Repository folder"))
                .child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("Choose the parent folder that contains your repositories. GitManager scans beneath this folder; it will not move or modify your projects."))
                .child(
                    h_flex().items_center().gap_2()
                        .child(div().flex_1().min_w_0().p_3().border_1().border_color(cx.theme().border)
                            .child(selected_root))
                        .child(Button::new("setup-pick-root").label("Choose folder")
                            .on_click(cx.listener(|this, _, _, cx| this.pick_setup_root(cx)))),
                )
                .child(
                    h_flex().justify_end()
                        .child(Button::new("setup-continue")
                            .label("Continue")
                            .disabled(self.setup_root.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.setup_step = 1;
                                this.setup_error = None;
                                cx.notify();
                            }))),
                );
        } else {
            panel = panel
                .child(div().font_medium().child("Indexing options"))
                .child(Switch::new("setup-index-hidden")
                    .label("Include hidden folders")
                    .checked(self.setup_include_hidden)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.setup_include_hidden = *value;
                        cx.notify();
                    })))
                .child(Switch::new("setup-index-dependencies")
                    .label("Index nested dependency repositories")
                    .checked(self.setup_index_dependencies)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.setup_index_dependencies = *value;
                        cx.notify();
                    })))
                .child(Switch::new("setup-show-dependencies")
                    .label("Show dependency repositories in the workspace")
                    .checked(self.setup_show_dependencies)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.setup_show_dependencies = *value;
                        cx.notify();
                    })))
                .child(Switch::new("setup-register-server")
                    .label("Start the background server when I sign in")
                    .checked(self.setup_register_service)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.setup_register_service = *value;
                        cx.notify();
                    })))
                .child(
                    h_flex().justify_between()
                        .child(Button::new("setup-back").label("Back")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.setup_step = 0;
                                this.setup_error = None;
                                cx.notify();
                            })))
                        .child(Button::new("setup-finish")
                            .label("Finish setup")
                            .disabled(self.setup_root.is_none() || store.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let store = this.workspace.read(cx).clone();
                                this.finish_first_run(&store, cx);
                            }))),
                );
        }

        if let Some(error) = &self.setup_error {
            panel = panel.child(div().text_sm().text_color(cx.theme().colors.danger_foreground).child(error.clone()));
        }
        if store.loading {
            panel = panel.child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Preparing your settings and starting the server…"));
        }

        div().size_full().flex().items_center().justify_center()
            .p_6().bg(cx.theme().background).text_color(cx.theme().foreground)
            .child(panel)
    }

        fn render_settings(&mut self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let preferences = store.snapshot.as_ref()
            .map(|snapshot| snapshot.preferences.clone())
            .unwrap_or_default();
        let connected = store.snapshot.is_some();
        let theme_dark = self.theme_dark;
        let theme_label = if theme_dark { "Dark" } else { "Light" };
        div()
            .v_flex()
            .gap_4()
            .child(self.render_heading())
            .child(div().font_medium().child("Appearance"))
            .child(
                div().v_flex().gap_2().p_3()
                    .border_1().border_color(cx.theme().border)
                    .child(div().font_medium().child("Color theme"))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground)
                        .child("Use the classic GitManager palette with light or dark surfaces."))
                    .child(
                        h_flex().items_center().justify_between()
                            .child(div().font_medium().child(theme_label))
                            .child(Switch::new("appearance-dark-mode")
                                .label("Dark mode")
                                .checked(theme_dark)
                                .on_change(cx.listener(|this, value, _, cx| {
                                    this.theme_dark = *value;
                                    Theme::change(
                                        if *value { ThemeMode::Dark } else { ThemeMode::Light },
                                        None,
                                        cx,
                                    );
                                    let mode = if *value { "dark" } else { "light" }.to_string();
                                    this.update_preferences(cx, move |preferences| preferences.theme_mode = mode);
                                    cx.notify();
                                }))),
                ),
            )
            .child(div().font_medium().child("Notifications"))
            .child(
                Switch::new("in-app-notifications")
                    .label("In-app notifications")
                    .checked(preferences.in_app_notifications_enabled)
                    .disabled(!connected)
                    .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.in_app_notifications_enabled = *value))),
            )
            .child(
                Switch::new("system-notifications")
                    .label("System notifications")
                    .checked(preferences.os_notifications_enabled)
                    .disabled(!connected)
                    .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.os_notifications_enabled = *value))),
            )
            .child(div().font_medium().child("Repository indexing"))
            .child(
                Switch::new("show-dependency-repositories")
                    .label("Show dependency repositories")
                    .checked(preferences.show_dependency_repositories)
                    .disabled(!connected)
                    .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.show_dependency_repositories = *value))),
            )
            .child(
                div().v_flex().gap_2().p_3().border_1().border_color(cx.theme().border)
                    .child(div().font_medium().child("Background server"))
                    .child(div().text_sm().text_color(cx.theme().muted_foreground)
                        .child("Register the server to start at sign-in, or remove that registration. This does not stop the server in the current session."))
                    .child(h_flex().gap_2()
                        .child(Button::new("register-background-server")
                            .label("Start at sign-in")
                            .disabled(!connected || store.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_action("Registering background server…", || {
                                    install_background_server_startup()
                                        .map(|_| "Background server registered for sign-in.".to_string())
                                }, cx);
                            })))
                        .child(Button::new("unregister-background-server")
                            .label("Remove registration")
                            .disabled(!connected || store.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_action("Removing background server registration…", || {
                                    uninstall_background_server_startup()
                                        .map(|_| "Background server sign-in registration removed.".to_string())
                                }, cx);
                            })))),
            )
            .child(div().font_medium().child("Security"))
            .child(
                div().v_flex().gap_2().p_3()
                    .bg(cx.theme().colors.group_box)
                    .border_1().border_color(if theme_dark { rgb(0x424b58) } else { rgb(0xd3dae3) })
                    .child(
                        h_flex().items_center().justify_between()
                            .child(div().flex_1().min_w_0().v_flex().gap_1()
                                .child(div().font_medium().child("Protect Git Push"))
                                .child(div().text_sm().child("Scan outgoing commits before GitManager starts a push.")))
                            .child(Switch::new("protect-git-push")
                                .checked(preferences.protect_git_push)
                                .disabled(!Self::security_worker_available() || !connected)
                                .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.protect_git_push = *value)))),
                    )
                    .child(div().text_xs().text_color(cx.theme().muted_foreground)
                        .child("Push protection stays enabled by default. The control unlocks when the server confirms its security worker is healthy.")),
            )
            .child(div().font_medium().child("Troubleshoot"))
            .child(
                div().v_flex().gap_1().p_3().border_1().border_color(cx.theme().border)
                    .child(div().font_medium().child("Diagnostics and logs"))
                    .child(div().text_sm().child("Live App, Server, and configured CloudNode logs will appear here when the log-stream endpoint is available.")),
            )
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(if connected {
                "Preference changes are saved by gitmanager.server."
            } else {
                "Workspace settings are available. Server-backed controls are read-only until the workspace connects."
            }))
    }

    fn render_about(&self, cx: &mut Context<Self>) -> Div {
        div()
            .v_flex()
            .gap_4()
            .child(self.render_heading())
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .p_4()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(div().text_lg().font_semibold().child("GitManager"))
                    .child("A focused workspace for local and remote Git repositories.")
                    .child(format!("Native UI preview · {}", env!("CARGO_PKG_VERSION"))),
            )
            .child(div().font_medium().child("Application"))
            .child("Rust desktop application")
            .child(div().font_medium().child("UI"))
            .child("GPUI + GPUI Kit 0.13.0")
            .child(div().font_medium().child("License"))
            .child("Apache-2.0")
            .child(div().font_medium().child("Project"))
            .child("Kate-alt-69 / GitManager")
    }
}

impl Render for MainView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.workspace.read(cx).clone();
        if store.snapshot.as_ref().is_some_and(|snapshot| !snapshot.preferences.first_run_complete) {
            return self.render_first_run_setup(&store, cx);
        }
        let navigation = v_flex()
            .w_56()
            .h_full()
            .gap_2()
            .p_3()
            .border_r_1()
            .border_color(if self.theme_dark { rgb(0x424b58) } else { rgb(0xd5dde7) })
            .child(
                div()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .p_2()
                    .h_16()
                    .child(
                        img(std::sync::Arc::new(Image::from_bytes(
                            ImageFormat::Png,
                            include_bytes!("../../../frontend/static/image/git-managar-orange_default-black.png").to_vec(),
                        )))
                        .w(px(44.))
                        .h(px(44.)),
                    ),
            )
            .child(self.nav_button("nav-repositories", "Repositories", Page::Repositories, cx))
            .child(self.nav_button("nav-activity", "Activity", Page::Activity, cx))
            .child(self.nav_button("nav-accounts", "Accounts", Page::Accounts, cx))
            .child(div().flex_1())
            .child(self.nav_button("nav-settings", "Settings", Page::Settings, cx))
            .child(self.nav_button("nav-about", "About", Page::About, cx));

        let content = match self.page {
            Page::Repositories => self.render_repositories(&store, cx),
            Page::Activity => self.render_activity(&store, cx),
            Page::Accounts => self.render_accounts(&store, cx),
            Page::Settings => self.render_settings(&store, cx),
            Page::About => self.render_about(cx),
        };

        let unread_count = store.snapshot.as_ref()
            .map(|snapshot| snapshot.notifications.iter().filter(|item| !item.read).count())
            .unwrap_or(0);
        let notification_button = Button::new("main-notifications")
            .label(if unread_count > 0 {
                format!("Notifications · {unread_count}")
            } else {
                "Notifications".to_string()
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.notifications_open = !this.notifications_open;
                cx.notify();
            }));

        let mut top_bar = v_flex()
            .items_end()
            .gap_2()
            .child(h_flex().w_full().justify_end().child(notification_button));

        if self.notifications_open {
            let mut notification_panel = div()
                .w(px(380.))
                .v_flex()
                .gap_2()
                .p_3()
                .bg(cx.theme().colors.group_box)
                .border_1()
                .border_color(if self.theme_dark { rgb(0x424b58) } else { rgb(0xcbd5e1) })
                .child(div().font_semibold().child("Notifications"));
            if let Some(snapshot) = &store.snapshot {
                for notification in snapshot.notifications.iter().take(5) {
                    let id = notification.id.clone();
                    let dismiss_id = id.clone();
                    notification_panel = notification_panel.child(
                        div()
                            .v_flex()
                            .gap_1()
                            .p_2()
                            .border_b_1()
                            .border_color(if self.theme_dark { rgb(0x424b58) } else { rgb(0xe5e9ef) })
                            .child(div().font_medium().child(notification.title.clone()))
                            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(notification.body.clone()))
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(Button::new(("main-notification-read", element_key(&id)))
                                        .label("Mark read")
                                        .on_click(cx.listener(move |this, _, _, cx| this.mark_notification_read(id.clone(), cx))))
                                    .child(Button::new(("main-notification-dismiss", element_key(&dismiss_id)))
                                        .label("Dismiss")
                                        .on_click(cx.listener(move |this, _, _, cx| this.dismiss_notification(dismiss_id.clone(), cx)))),
                            ),
                    );
                }
                if snapshot.notifications.is_empty() {
                    notification_panel = notification_panel.child(div().text_sm().text_color(cx.theme().muted_foreground).child("You're all caught up."));
                }
            } else {
                notification_panel = notification_panel.child(div().text_sm().child("Notifications are unavailable until the server connects."));
            }
            top_bar = top_bar.child(notification_panel);
        }

        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scrollbar()
            .p_6()
            .v_flex()
            .gap_3()
            .child(top_bar)
            .child(content);

        let content = if let Some(status) = store.action_status.clone() {
            content.child(div().text_sm().text_color(cx.theme().muted_foreground).child(status))
        } else {
            content
        };

        h_flex()
            .size_full()
            .items_stretch()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(navigation.bg(cx.theme().colors.group_box))
            .child(content.bg(cx.theme().background))
    }
}
