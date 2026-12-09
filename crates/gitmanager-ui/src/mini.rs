use crate::main_view::MainView;
use crate::service::{GitManagerService, WorkspaceHandle, WorkspaceStore};
use gpui_kit::component::{
    ActiveTheme as _,
    button::Button,
    Root,
};
use gpui_kit::{AppContext as _, *};

pub struct MiniSurface {
    workspace: Entity<WorkspaceStore>,
    action_status: Option<String>,
    _store_observer: Subscription,
    request_task: Option<Task<()>>,
}

impl MiniSurface {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        let mut view = Self {
            workspace: workspace.clone(),
            action_status: None,
            _store_observer: observer,
            request_task: None,
        };
        if workspace.read(cx).snapshot.is_none() {
            view.refresh(cx);
        }
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.workspace.read(cx).loading {
            return;
        }
        let revision = self.workspace.update(cx, |store, model_cx| {
            store.loading = true;
            store.error = None;
            store.revision = store.revision.wrapping_add(1);
            let revision = store.revision;
            model_cx.notify();
            revision
        });

        self.request_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { GitManagerService::load_workspace() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.workspace.update(cx, |store, model_cx| {
                    if store.revision != revision {
                        return;
                    }
                    store.loading = false;
                    match result {
                        Ok(snapshot) => {
                            store.snapshot = Some(std::sync::Arc::new(snapshot));
                            store.error = None;
                        }
                        Err(error) => store.error = Some(error),
                    }
                    store.revision = store.revision.wrapping_add(1);
                    model_cx.notify();
                });
            });
        }));
    }

    fn run_action<F>(&mut self, progress: &str, action: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> Result<String, String> + Send + 'static,
    {
        if self.workspace.read(cx).loading {
            self.action_status = Some("Another service request is already running.".to_string());
            cx.notify();
            return;
        }
        self.action_status = Some(progress.to_string());
        let revision = self.workspace.update(cx, |store, model_cx| {
            store.loading = true;
            store.error = None;
            store.revision = store.revision.wrapping_add(1);
            let revision = store.revision;
            model_cx.notify();
            revision
        });
        cx.notify();

        self.request_task = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                let message = action()?;
                let snapshot = GitManagerService::load_workspace();
                Ok::<_, String>((message, snapshot))
            }).await;

            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((message, Ok(snapshot))) => {
                        this.action_status = Some(message);
                        this.workspace.update(cx, |store, model_cx| {
                            if store.revision != revision {
                                return;
                            }
                            store.snapshot = Some(std::sync::Arc::new(snapshot));
                            store.loading = false;
                            store.error = None;
                            store.revision = store.revision.wrapping_add(1);
                            model_cx.notify();
                        });
                    }
                    Ok((message, Err(error))) => {
                        this.action_status = Some(format!("{message}; refresh failed: {error}"));
                        this.workspace.update(cx, |store, model_cx| {
                            if store.revision == revision {
                                store.loading = false;
                                store.revision = store.revision.wrapping_add(1);
                            }
                            model_cx.notify();
                        });
                    }
                    Err(error) => {
                        this.action_status = Some(error.clone());
                        this.workspace.update(cx, |store, model_cx| {
                            if store.revision == revision {
                                store.loading = false;
                                store.revision = store.revision.wrapping_add(1);
                            }
                            model_cx.notify();
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    fn cancel_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action(&format!("Canceling task {task_id}…"), move || {
            GitManagerService::cancel_task(task_id).map(|_| format!("Task {task_id} canceled"))
        }, cx);
    }

    fn undo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state…", move || {
            GitManagerService::undo(task_id)
        }, cx);
    }

    fn mark_read(&mut self, id: String, cx: &mut Context<Self>) {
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

    fn open_main(&self, cx: &mut Context<Self>) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
            window_min_size: Some(size(px(960.), px(620.))),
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

impl Render for MiniSurface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.workspace.read(cx).clone();
        let mut content = v_flex().size_full().gap_3().p_4();
        content = content.child(
            h_flex()
                .items_center()
                .gap_2()
                .child(div().font_semibold().child("GitManager · Mini"))
                .child(div().flex_1())
                .child(Button::new("mini-refresh").label("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
        );

        if store.loading {
            content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child("Connecting to gitmanager.service…"));
        } else if let Some(error) = &store.error {
            content = content.child(
                div()
                    .v_flex()
                    .gap_2()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(div().font_medium().child("Service unavailable"))
                    .child(div().text_sm().child(error.clone()))
                    .child(Button::new("retry-service").label("Retry connection").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
            );
        } else if let Some(snapshot) = &store.snapshot {
            let service_state = if snapshot.service.suspended {
                "Paused"
            } else if snapshot.service.indexing {
                "Indexing repositories"
            } else if snapshot.service.remote_check_running || snapshot.service.remote_check_pending {
                "Checking latest remote commits"
            } else {
                "Connected"
            };
            content = content.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().font_medium().child(format!("Service · {service_state}")))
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

            let failed = snapshot.tasks.history.iter().rev().find(|entry| entry.status == "failed");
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

            let undo_entry = snapshot.tasks.history.iter().rev().find(|entry| entry.status == "applied" && entry.reversible);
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

        if let Some(status) = &self.action_status {
            content = content.child(div().text_sm().text_color(cx.theme().muted_foreground).child(status.clone()));
        }

        div()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(content)
    }
}
