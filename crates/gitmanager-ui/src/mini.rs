use crate::main_view::MainView;
use crate::server::{GitManagerServer, WorkspaceHandle, WorkspaceStore};
use crate::mini_config::{MiniLaunchConfig, MiniTarget, MiniTargetType};
use gitmanager_core::models::CommitDetails;
use gitmanager_core::repository_properties::{HistoryPoint, RepositoryItemProperties, RenameEvent};
use chrono::{Local, TimeZone};
use gpui_component::scroll::ScrollableElement;
use gpui_kit::component::{
    h_flex, v_flex, StyledExt as _,
    ActiveTheme as _,
    button::Button,
    Selectable as _,
    Root,
};
use gpui_kit::{AppContext as _, Styled as _, *};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PropertiesTab { General, Object, History }

pub struct MiniSurface {
    workspace: Entity<WorkspaceStore>,
    _store_observer: Subscription,
    properties: Option<RepositoryItemProperties>,
    rename_history: Option<Vec<RenameEvent>>,
    commit_history: Option<Vec<HistoryPoint>>,
    history_repo_path: Option<String>,
    expanded_history_commit: Option<String>,
    expanded_history_details: Option<CommitDetails>,
    history_details_loading: bool,
    history_details_error: Option<String>,
    properties_tab: PropertiesTab,
    startup_error: Option<String>,
}

impl MiniSurface {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        let mut view = Self {
            workspace: workspace.clone(),
            _store_observer: observer,
            properties: None,
            rename_history: None,
            commit_history: None,
            history_repo_path: None,
            expanded_history_commit: None,
            expanded_history_details: None,
            history_details_loading: false,
            history_details_error: None,
            properties_tab: PropertiesTab::General,
            startup_error: None,
        };
        if workspace.read(cx).snapshot.is_none() {
            view.refresh(cx);
        }
        view
    }

    pub fn new_properties(properties: RepositoryItemProperties, repo_path: String, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            _store_observer: observer,
            properties: Some(properties),
            rename_history: None,
            commit_history: None,
            history_repo_path: Some(repo_path),
            expanded_history_commit: None,
            expanded_history_details: None,
            history_details_loading: false,
            history_details_error: None,
            properties_tab: PropertiesTab::General,
            startup_error: None,
        }
    }

    pub fn new_configured(config: MiniLaunchConfig, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        let mut view = Self {
            workspace,
            _store_observer: observer,
            properties: None,
            rename_history: None,
            commit_history: None,
            history_repo_path: None,
            expanded_history_commit: None,
            expanded_history_details: None,
            history_details_loading: false,
            history_details_error: None,
            properties_tab: PropertiesTab::General,
            startup_error: None,
        };
        match config.target {
            MiniTarget::Path(path) => view.load_path_properties(path, config.target_type, cx),
            MiniTarget::Repository(repository) => {
                view.startup_error = Some(format!("Repository target '{repository}' is parsed, but no repository Mini panel is registered yet. The properties panel currently requires a local path target."));
            }
        }
        view
    }

    fn load_path_properties(&mut self, target: std::path::PathBuf, target_type: Option<MiniTargetType>, cx: &mut Context<Self>) {
        self.startup_error = Some(format!("Loading properties for {}…", target.display()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                let target = std::fs::canonicalize(&target)
                    .map_err(|error| format!("Could not open target path: {error}"))?;
                let metadata = std::fs::metadata(&target)
                    .map_err(|error| format!("Could not inspect target path: {error}"))?;
                match target_type {
                    Some(MiniTargetType::File) if !metadata.is_file() => return Err("The target-type is file, but the supplied path is not a file.".to_string()),
                    Some(MiniTargetType::Folder) if !metadata.is_dir() => return Err("The target-type is folder, but the supplied path is not a folder.".to_string()),
                    Some(MiniTargetType::Commit(_)) => return Err("A commit target is not supported by the properties panel. Use a repository commit panel once one is registered.".to_string()),
                    Some(MiniTargetType::PullRequest(_)) => return Err("Pull-request targets are reserved for a future PR panel; no PR Mini panel is registered yet.".to_string()),
                    Some(MiniTargetType::Other { kind, .. }) => return Err(format!("Target type '{kind}' is not supported by the properties panel.")),
                    _ => {}
                }
                let snapshot = GitManagerServer::load_workspace()?;
                let repository = snapshot.repositories.repositories.iter()
                    .filter_map(|repository| {
                        let root = std::fs::canonicalize(&repository.path).ok()?;
                        let relative = target.strip_prefix(&root).ok()?;
                        Some((root, relative.to_path_buf()))
                    })
                    .max_by_key(|(root, _)| root.components().count())
                    .ok_or_else(|| "The target is not inside a repository indexed by GitManager. Open the repository in GitManager first, then retry.".to_string())?;
                let relative_path = if repository.1.as_os_str().is_empty() {
                    ".".to_string()
                } else {
                    repository.1.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")
                };
                let repo_path = repository.0.to_string_lossy().into_owned();
                let properties = GitManagerServer::repository_item_properties(repo_path.clone(), relative_path)?;
                Ok((properties, repo_path))
            }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((properties, repo_path)) => {
                        this.properties = Some(properties);
                        this.history_repo_path = Some(repo_path);
                        this.startup_error = None;
                    }
                    Err(error) => this.startup_error = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn new_rename_history(events: Vec<RenameEvent>, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            _store_observer: observer,
            properties: None,
            rename_history: Some(events),
            commit_history: None,
            history_repo_path: None,
            expanded_history_commit: None,
            expanded_history_details: None,
            history_details_loading: false,
            history_details_error: None,
            properties_tab: PropertiesTab::General,
            startup_error: None,
        }
    }

    fn new_commit_history(
        commits: Vec<HistoryPoint>,
        repo_path: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            _store_observer: observer,
            properties: None,
            rename_history: None,
            commit_history: Some(commits),
            history_repo_path: Some(repo_path),
            expanded_history_commit: None,
            expanded_history_details: None,
            history_details_loading: false,
            history_details_error: None,
            properties_tab: PropertiesTab::History,
            startup_error: None,
        }
    }

    fn load_history_commit_details(&mut self, oid: String, cx: &mut Context<Self>) {
        let Some(repo_path) = self.history_repo_path.clone() else {
            self.history_details_error = Some("Repository path is unavailable.".to_string());
            self.history_details_loading = false;
            cx.notify();
            return;
        };
        self.history_details_loading = true;
        self.history_details_error = None;
        self.expanded_history_details = None;
        cx.notify();
        let request_oid = oid.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                GitManagerServer::commit_details(repo_path, request_oid)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.expanded_history_commit.as_deref() != Some(oid.as_str()) {
                    return;
                }
                this.history_details_loading = false;
                match result {
                    Ok(details) => {
                        this.expanded_history_details = Some(details);
                        this.history_details_error = None;
                    }
                    Err(error) => this.history_details_error = Some(error),
                }
                cx.notify();
            });
        }).detach();
    }

    fn open_commit_history(&self, cx: &mut Context<Self>) {
        let commits = self.properties.as_ref().map(|properties| properties.history.clone()).unwrap_or_default();
        let repo_path = self.history_repo_path.clone().unwrap_or_default();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(680.), px(560.)), cx)),
            window_min_size: Some(size(px(560.), px(420.))),
            app_id: Some("gitmanager-item-history".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| Self::new_commit_history(commits, repo_path, cx));
            cx.new(|cx| Root::new(view, window, cx))
        }).detach_and_log_err(cx);
    }

    fn open_commit_in_main(&self, repo_path: String, oid: String, cx: &mut Context<Self>) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
            window_min_size: Some(size(px(960.), px(620.))),
            titlebar: Some(gpui_kit::TitlebarOptions { title: Some("GitManager".into()), ..Default::default() }),
            app_id: Some("gitmanager-main".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| MainView::new_for_commit(window, repo_path, oid, cx));
            cx.new(|cx| Root::new(view, window, cx))
        }).detach_and_log_err(cx);
    }

    fn open_rename_history(&self, cx: &mut Context<Self>) {
        let events = self.properties.as_ref().map(|properties| properties.rename_events.clone()).unwrap_or_default();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(520.), px(360.)), cx)),
            window_min_size: Some(size(px(420.), px(260.))),
            app_id: Some("gitmanager-mini-mini".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| Self::new_rename_history(events, cx));
            cx.new(|cx| Root::new(view, window, cx))
        }).detach_and_log_err(cx);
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

    fn cancel_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action(&format!("Canceling task {task_id}…"), move || {
            GitManagerServer::cancel_task(task_id).map(|_| format!("Task {task_id} canceled"))
        }, cx);
    }

    fn undo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state…", move || {
            GitManagerServer::undo(task_id)
        }, cx);
    }

    fn mark_read(&mut self, id: String, cx: &mut Context<Self>) {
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

    fn open_main(&self, cx: &mut Context<Self>) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
            window_min_size: Some(size(px(960.), px(620.))),
            titlebar: Some(gpui_kit::TitlebarOptions { title: Some("GitManager".into()), ..Default::default() }),
            app_id: Some("gitmanager-main".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| MainView::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    }
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

fn format_optional_bytes(bytes: Option<u64>) -> String {
    bytes.map(format_bytes).unwrap_or_else(|| "Not tracked".to_string())
}

fn property_row(label: &str, value: &str) -> Div {
    h_flex().items_start().gap_2()
        .child(div().w(px(144.)).text_xs().child(label.to_string()))
        .child(div().flex_1().text_sm().child(value.to_string()))
}

impl Render for MiniSurface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.workspace.read(cx).clone();
        if self.properties.is_none() {
            if let Some(error) = &self.startup_error {
                let message = if error.starts_with("Loading properties") { "Loading properties…".to_string() } else { error.clone() };
                return div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground)
                    .child(v_flex().size_full().justify_center().gap_2().p_4()
                        .child(div().font_semibold().child("Mini · Properties"))
                        .child(div().text_sm().text_color(cx.theme().muted_foreground).child(message)));
            }
        }
        if let Some(commits) = &self.commit_history {
            let mut timeline = v_flex().size_full().overflow_y_scrollbar().gap_2().p_4()
                .child(div().font_semibold().child("History"));
            if commits.is_empty() {
                timeline = timeline.child(div().text_sm().text_color(cx.theme().muted_foreground)
                    .child("No commits changing this item were found in the current branch history."));
            } else {
                for (index, commit) in commits.iter().rev().enumerate() {
                    let oid = commit.oid.clone();
                    let expanded = self.expanded_history_commit.as_deref() == Some(oid.as_str());
                    let short_oid = oid.chars().take(10).collect::<String>();
                    let date = Local.timestamp_opt(commit.timestamp, 0).single()
                        .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| commit.timestamp.to_string());
                    let mut row = v_flex().gap_1().p_3().border_1().border_color(cx.theme().border)
                        .child(Button::new(("history-commit", index as u64))
                            .label(format!("{}  ·  {}", date, commit.summary))
                            .selected(expanded)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded_history_commit = if this.expanded_history_commit.as_deref() == Some(oid.as_str()) {
                                    None
                                } else { Some(oid.clone()) };
                                this.expanded_history_details = None;
                                this.history_details_error = None;
                                if let Some(selected_oid) = this.expanded_history_commit.clone() {
                                    this.load_history_commit_details(selected_oid, cx);
                                } else {
                                    this.history_details_loading = false;
                                }
                                cx.notify();
                            })));
                    if expanded {
                        let author = commit.author.clone();
                        let full_oid = commit.oid.clone();
                        let repo_path = self.history_repo_path.clone().unwrap_or_default();
                        row = row.child(div().text_xs().text_color(cx.theme().muted_foreground).child(commit.oid.clone()));
                        if self.history_details_loading {
                            row = row.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Loading commit details…"));
                        } else if let Some(error) = &self.history_details_error {
                            row = row.child(div().text_sm().text_color(cx.theme().muted_foreground).child(error.clone()));
                        } else if let Some(details) = &self.expanded_history_details {
                            row = row.child(div().text_sm().child(format!("Changed by {} <{}>", details.author_name, details.author_email)))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("Authored {}", details.authored_at)))
                                .child(div().text_sm().child(details.message.clone()))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground)
                                    .child(format!("{} files changed · +{} · -{}", details.files_changed, details.insertions, details.deletions)));
                        } else {
                            row = row.child(div().text_sm().child(format!("Changed by {author}")));
                        }
                        row = row.child(Button::new(("history-view-full", index as u64))
                                .label("View full commit")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_commit_in_main(repo_path.clone(), full_oid.clone(), cx);
                                })));
                    }
                    timeline = timeline.child(row);
                }
            }
            return div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground).child(timeline);
        }
        if let Some(events) = &self.rename_history {
            let mut timeline = v_flex().size_full().overflow_y_scrollbar().gap_3().p_4()
                .child(div().font_semibold().child("Rename history"));
            if events.is_empty() {
                timeline = timeline.child(div().text_sm().child("Git did not report a confident rename for this item."));
            } else {
                for event in events {
                    let date = Local.timestamp_opt(event.commit.timestamp, 0).single()
                        .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| event.commit.timestamp.to_string());
                    let short_oid = event.commit.oid.chars().take(10).collect::<String>();
                    timeline = timeline.child(
                        div().v_flex().gap_1().p_3().border_1().border_color(cx.theme().border)
                            .child(div().text_xs().child(date))
                            .child(div().text_sm().child(format!("{} → {}", event.old_path, event.new_path)))
                            .child(div().text_xs().child(format!("{} · {}", event.commit.summary, short_oid))),
                    );
                }
            }
            return div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground).child(timeline);
        }
        if let Some(properties) = &self.properties {
            let date = |timestamp: Option<i64>| timestamp.and_then(|value| Local.timestamp_opt(value, 0).single())
                .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "Not available".to_string());
            let tab_button = |id: &'static str, label: &'static str, selected: bool| {
                Button::new(id).label(label).selected(selected).on_click(cx.listener(move |this, _, _, cx| {
                    this.properties_tab = match id {
                        "properties-tab-object" => PropertiesTab::Object,
                        "properties-tab-history" => PropertiesTab::History,
                        _ => PropertiesTab::General,
                    };
                    if id == "properties-tab-history" {
                        this.open_commit_history(cx);
                    }
                    cx.notify();
                }))
            };
            let tabs = h_flex().gap_1()
                .child(tab_button("properties-tab-general", "General", self.properties_tab == PropertiesTab::General))
                .child(tab_button("properties-tab-object", "Object", self.properties_tab == PropertiesTab::Object))
                .child(tab_button("properties-tab-history", "History", self.properties_tab == PropertiesTab::History));
            let mut panel = v_flex().size_full().overflow_y_scrollbar().gap_3().p_3()
                .child(div().font_semibold().child("Properties"))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(properties.relative_path.clone()))
                .child(tabs);
            match self.properties_tab {
                PropertiesTab::General => {
                    panel = panel.child(property_row("Item type", &properties.item_type))
                        .child(property_row("Git status", if properties.tracked { "Tracked" } else { "Untracked" }))
                        .child(property_row("Working-tree size", &format_bytes(properties.filesystem_size_bytes)))
                        .child(property_row("Git HEAD size", &format_optional_bytes(properties.git_head_size_bytes)))
                        .child(property_row("Last filesystem edit", &date(properties.last_filesystem_modified_unix)));
                    if let Some(commit) = &properties.last_git_commit {
                        panel = panel.child(property_row("Last Git edit", &format!("{} · {}", date(Some(commit.timestamp)), commit.summary)));
                    } else {
                        panel = panel.child(property_row("Last Git edit", "No commit recorded for this path"));
                    }
                    if let Some(commit) = &properties.first_git_commit {
                        panel = panel.child(property_row("First recorded", &date(Some(commit.timestamp))));
                    }
                    panel = panel.child(property_row("Historical unique blob size", &format_optional_bytes(properties.historical_unique_blob_bytes)))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground)
                            .child("Git sizes are uncompressed blob bytes, not .git packfile disk usage."));
                }
                PropertiesTab::Object => {
                    panel = panel.child(property_row("Object type", properties.head_object_kind.as_deref().unwrap_or("No HEAD object")))
                        .child(property_row("Object ID", properties.head_object_oid.as_deref().unwrap_or("Not present in HEAD")))
                        .child(property_row("File mode", &properties.head_file_mode.map(|mode| format!("{mode:06o}")).unwrap_or_else(|| "Not present in HEAD".to_string())))
                        .child(property_row("Object content size", &format_optional_bytes(properties.git_head_size_bytes)))
                        .child(property_row("Tracking", if properties.tracked { "Present in HEAD" } else { "Not present in HEAD" }));
                    if let Some(oid) = &properties.lfs_object_oid {
                        panel = panel.child(property_row("LFS pointer OID", &format!("sha256:{oid}")))
                            .child(property_row("LFS declared size", &format_optional_bytes(properties.lfs_object_size_bytes)));
                    }
                }
                PropertiesTab::History => {
                    panel = panel.child(property_row("Recorded changes", &properties.history.len().to_string()))
                        .child(property_row("Rename events", if properties.rename_events.is_empty() { "None detected" } else { "Detected in Git history" }))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground)
                            .child("Commit history opens in a separate, larger Mini window."));
                }
            }
            if properties.history_truncated {
                panel = panel.child(div().text_xs().text_color(cx.theme().muted_foreground)
                    .child("History scan reached its safety limit; results may be incomplete."));
            }
            return div().size_full().bg(cx.theme().background).text_color(cx.theme().foreground).child(panel);
        }
        let mut content = v_flex().size_full().overflow_y_scrollbar().gap_3().p_4();
        content = content.child(
            h_flex()
                .items_center()
                .gap_2()
                .child(div().font_semibold().child("GitManager · Mini"))
                .child(div().flex_1())
                .child(Button::new("mini-refresh").label("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
        );

        if store.loading {
            content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Connecting to gitmanager.server…"));
        } else if let Some(snapshot) = &store.snapshot {
            let server_state = if snapshot.server.suspended {
                "Paused"
            } else if snapshot.server.indexing {
                "Indexing repositories"
            } else if snapshot.server.remote_check_running || snapshot.server.remote_check_pending {
                "Checking latest remote commits"
            } else {
                "Connected"
            };
            content = content.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().font_medium().child(format!("Server · {server_state}")))
                    .child(div().flex_1())
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("{} running · {} queued", snapshot.tasks.total_running, snapshot.tasks.total_queued))),
            );

            let queue_paused = snapshot.tasks.paused;
            content = content.child(
                h_flex()
                    .gap_2()
                    .child(Button::new("mini-pause-queue").label(if queue_paused { "Resume queue" } else { "Pause queue" }).on_click(cx.listener(move |this, _, _, cx| this.set_queue_paused(!queue_paused, cx))))
                    .child(Button::new("mini-open-main").label("Open Main").on_click(cx.listener(|this, _, _, cx| this.open_main(cx)))),
            );

            let mut task_list = v_flex().gap_2();
            let mut task_count = 0usize;
            for group in &snapshot.tasks.groups {
                for task in &group.tasks {
                    if task_count >= 4 { break; }
                    task_count += 1;
                    let task_id = task.id;
                    let can_cancel = task.status == "running" || task.status == "queued";
                    let mut row = h_flex()
                        .items_center()
                        .gap_2()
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
                                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(format!("{} · {}% · {}", task.status, task.progress, task.phase))),
                        );
                    if can_cancel {
                        row = row.child(Button::new(("mini-cancel", task_id)).label("Cancel").on_click(cx.listener(move |this, _, _, cx| this.cancel_task(task_id, cx))));
                    }
                    task_list = task_list.child(row);
                }
            }
            if task_count == 0 {
                task_list = task_list.child(div().text_sm().text_color(cx.theme().muted_foreground).child("No active Git operations."));
            }
            content = content.child(div().font_medium().child("Tasks")).child(task_list);

            let failed = snapshot.tasks.history.iter().find(|entry| entry.status == "failed");
            if let Some(entry) = failed {
                content = content.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_3()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(div().font_medium().child(format!("Needs attention · {}", entry.repo_name)))
                        .child(div().text_sm().child(entry.revert_note.clone()))
                        .child(Button::new("review-failed-task").label("Review in Main").on_click(cx.listener(|this, _, _, cx| this.open_main(cx)))),
                );
            }

            let undo_entry = snapshot.tasks.history.iter().find(|entry| entry.status == "applied" && entry.reversible);
            if let Some(entry) = undo_entry {
                let task_id = entry.id;
                content = content.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_sm().child(format!("Undo available · {}", entry.title)))
                        .child(Button::new("mini-undo").label("Undo").on_click(cx.listener(move |this, _, _, cx| this.undo_task(task_id, cx)))),
                );
            }

            let unread = snapshot.notifications.iter().find(|notification| !notification.read);
            if let Some(notification) = unread {
                let id = notification.id.clone();
                let dismiss_id = id.clone();
                content = content.child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_3()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(div().font_medium().child(notification.title.clone()))
                        .child(div().text_sm().child(notification.body.clone()))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(Button::new("mini-mark-read").label("Mark read").on_click(cx.listener(move |this, _, _, cx| this.mark_read(id.clone(), cx))))
                                .child(Button::new("mini-dismiss").label("Dismiss").on_click(cx.listener(move |this, _, _, cx| this.dismiss_notification(dismiss_id.clone(), cx)))),
                        ),
                );
            } else {
                content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child("No unread notifications."));
            }
        }

        if let Some(status) = &store.action_status {
            content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child(status.clone()));
        }

        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(content)
    }
}
