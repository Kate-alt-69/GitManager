use crate::mini::MiniSurface;
use crash_helper::EnqueueTaskRequest;
use crate::service::{GitManagerService, WorkspaceHandle, WorkspaceStore};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    Selectable as _,
    switch::Switch,
    input::{Input, InputEvent, InputState},
    Root,
};
use gpui_kit::{AppContext as _, *};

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
            Self::Repositories => "Local repositories indexed by the background service.",
            Self::Activity => "Git operations, notifications, and reversible history.",
            Self::Accounts => "Saved provider identities and cached repository access.",
            Self::Settings => "Application behavior and background-service preferences.",
            Self::About => "Build, framework, license, and project information.",
        }
    }
}

pub struct MainView {
    workspace: Entity<WorkspaceStore>,
    page: Page,
    selected_repo_id: Option<String>,
    repository_filter: Entity<InputState>,
    _store_observer: Subscription,
    _filter_subscription: Subscription,
}

impl MainView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        let repository_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter repositories by name or path"));
        let filter_subscription = cx.subscribe_in(&repository_filter, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut view = Self {
            workspace: workspace.clone(),
            page: Page::Repositories,
            selected_repo_id: None,
            repository_filter,
            _store_observer: observer,
            _filter_subscription: filter_subscription,
        };
        if workspace.read(cx).snapshot.is_none() {
            view.refresh(cx);
        }
        view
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
            GitManagerService::request_scan().map(|_| "Repository scan requested".to_string())
        }, cx);
    }

    fn request_remote_check(&mut self, cx: &mut Context<Self>) {
        self.run_action("Checking remote repositories…", || {
            GitManagerService::request_remote_check().map(|_| "Remote check requested".to_string())
        }, cx);
    }

    fn cancel_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action(&format!("Canceling task {task_id}…"), move || {
            GitManagerService::cancel_task(task_id).map(|_| format!("Task {task_id} canceled"))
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
        let progress = format!("Queueing {title.to_lowercase()} for {repo_name}…");
        self.run_action(&progress, move || {
            let id = GitManagerService::enqueue_task(EnqueueTaskRequest {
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

    fn undo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state before Undo…", move || {
            GitManagerService::undo(task_id)
        }, cx);
    }

    fn redo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state before Redo…", move || {
            GitManagerService::redo(task_id)
        }, cx);
    }

    fn mark_notification_read(&mut self, id: String, cx: &mut Context<Self>) {
        self.run_action("Marking notification as read…", move || {
            GitManagerService::mark_notification_read(id).map(|_| "Notification marked as read".to_string())
        }, cx);
    }

    fn dismiss_notification(&mut self, id: String, cx: &mut Context<Self>) {
        self.run_action("Dismissing notification…", move || {
            GitManagerService::dismiss_notification(id).map(|_| "Notification dismissed".to_string())
        }, cx);
    }

    fn set_queue_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.run_action(
            if paused { "Pausing queued work…" } else { "Resuming queued work…" },
            move || GitManagerService::set_queue_paused(paused)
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
            GitManagerService::save_preferences(preferences)
                .map(|_| "Preferences saved".to_string())
        }, cx);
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
            return div()
                .p_3()
                .border_1()
                .border_color(cx.theme().border)
                .child("Connecting to gitmanager.service…");
        }
        if let Some(error) = &store.error {
            return div()
                .v_flex()
                .gap_2()
                .p_3()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().font_medium().child("Background service unavailable"))
                .child(div().text_sm().child(error.clone()));
        }
        if let Some(snapshot) = &store.snapshot {
            let state = if snapshot.service.suspended {
                "Paused"
            } else if snapshot.service.indexing {
                "Indexing repositories"
            } else if snapshot.service.remote_check_running || snapshot.service.remote_check_pending {
                "Checking remotes"
            } else {
                "Connected"
            };
            return div()
                .h_flex()
                .gap_2()
                .p_3()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().font_medium().child(format!("Service · {state}")))
                .child(div().text_sm().child(snapshot.service.message.clone()));
        }
        div().p_3().child("Waiting for service state")
    }

    fn render_repositories(&self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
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
                let selected = self.selected_repo_id.as_deref() == Some(repository.id.as_str())
                    || (self.selected_repo_id.is_none() && index == 0);
                let label = format!("{}   ·   {}", repository.name, repository.current_branch);
                list = list.child(
                    Button::new(("repository", repository.id.clone()))
                        .label(label)
                        .selected(selected)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_repo_id = Some(id.clone());
                            cx.notify();
                        })),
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

        let detail_view = if let Some(repository) = detail {
            let repo_name = repository.name.clone();
            let disk_path = repository.path.clone();
            let has_remote = repository.has_remote;
            let mut actions = h_flex().gap_2();
            if has_remote {
                let fetch_name = repo_name.clone();
                let fetch_path = disk_path.clone();
                let pull_name = repo_name.clone();
                let pull_path = disk_path.clone();
                actions = actions
                    .child(Button::new("repository-fetch").label("Fetch").on_click(cx.listener(move |this, _, _, cx| {
                        this.enqueue_repository_task(fetch_name.clone(), fetch_path.clone(), "fetch", cx);
                    })))
                    .child(Button::new("repository-pull").label("Pull").on_click(cx.listener(move |this, _, _, cx| {
                        this.enqueue_repository_task(pull_name.clone(), pull_path.clone(), "pull", cx);
                    })));
            }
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
                            .border_1()
                            .border_color(cx.theme().border)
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
                    .child(Button::new(("read-notification", id.clone())).label("Mark read").on_click(cx.listener(move |this, _, _, cx| this.mark_notification_read(id.clone(), cx))))
                    .child(Button::new(("dismiss-notification", dismiss_id.clone())).label("Dismiss").on_click(cx.listener(move |this, _, _, cx| this.dismiss_notification(dismiss_id.clone(), cx)))),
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

    fn render_settings(&self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let Some(snapshot) = &store.snapshot else {
            return div().v_flex().gap_4().child(self.render_heading()).child(self.render_status(store, cx));
        };
        let preferences = &snapshot.preferences;
        div()
            .v_flex()
            .gap_4()
            .child(self.render_heading())
            .child(div().font_medium().child("Notifications"))
            .child(
                Switch::new("in-app-notifications")
                    .label("In-app notifications")
                    .checked(preferences.in_app_notifications_enabled)
                    .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.in_app_notifications_enabled = *value))),
            )
            .child(
                Switch::new("system-notifications")
                    .label("System notifications")
                    .checked(preferences.os_notifications_enabled)
                    .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.os_notifications_enabled = *value))),
            )
            .child(div().font_medium().child("Repository indexing"))
            .child(
                Switch::new("show-dependency-repositories")
                    .label("Show dependency repositories")
                    .checked(preferences.show_dependency_repositories)
                    .on_change(cx.listener(|this, value, _, cx| this.update_preferences(cx, |preferences| preferences.show_dependency_repositories = *value))),
            )
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(div().font_medium().child("Scan roots"))
                    .child(div().text_sm().child(if preferences.scan_roots.is_empty() { "No scan roots configured".to_string() } else { preferences.scan_roots.join("\n") })),
            )
            .child(div().text_sm().child("Preference changes are written by gitmanager.service."))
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
        let navigation = v_flex()
            .w_56()
            .h_full()
            .gap_2()
            .p_3()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .p_2()
                    .child(div().font_bold().child("GitManager"))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Native workspace")),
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

        let content = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p_6()
            .v_flex()
            .gap_3()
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
            .child(navigation)
            .child(content)
    }
}
