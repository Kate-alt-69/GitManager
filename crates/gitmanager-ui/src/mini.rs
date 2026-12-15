use crate::syntax::{highlight_code_line, is_markdown_path, render_markdown_document};
use crate::commit_viewer_detail::format_commit_details_text;
use crate::icons::{display_path, render_file_icon, render_ring_spinner};
use crate::main_view::{focus_or_open_main, focus_or_open_main_for_commit};
use crate::mini_config::{MiniLaunchConfig, MiniTarget, MiniTargetType};
use crate::server::{GitManagerServer, WorkspaceHandle, WorkspaceStore};
use chrono::{Local, TimeZone};
use crash_helper::EnqueueTaskRequest;
use gitmanager_core::models::CommitDetails;
use gitmanager_core::repository_properties::{HistoryPoint, RenameEvent, RepositoryItemProperties};
use gpui_component::scroll::ScrollableElement;
use gpui_kit::component::{
	button::Button,
	h_flex,
	input::{Input, InputState, Textarea, TextareaState},
	v_flex,
	ActiveTheme as _,
	Root,
	Selectable as _,
	StyledExt as _,
};
use gpui_kit::{
	AppContext as _, InteractiveElement as _, ParentElement as _,
	StatefulInteractiveElement as _, Styled as _, *,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PropertiesTab {
	General,
	Object,
	History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MiniCommitAction {
	CommitOnly,
	CommitAndPush,
	SyncPullAndPush,
}

impl MiniCommitAction {
	fn label(self) -> &'static str {
		match self {
			Self::CommitOnly => "Commit this change",
			Self::CommitAndPush => "Commit & Push",
			Self::SyncPullAndPush => "Sync (Pull & Push)",
		}
	}
}

struct MiniFileEditor {
	repo_path: String,
	relative_path: String,
	source: String,
	branch: Option<String>,
	content: String,
	editing: bool,
	markdown_preview: bool,
	editor_state: Entity<TextareaState>,
	commit_message_input: Entity<InputState>,
	save_dialog_open: bool,
	commit_dropdown_open: bool,
	commit_action: MiniCommitAction,
	loading: bool,
	saving: bool,
	status: Option<String>,
	error: Option<String>,
}

/// Formats the dynamic Properties title:
/// - `kind_target`: e.g. `Folder - /plan/implementation`
/// - `window_title`: e.g. `Properties - Folder - /plan/implementation`
pub fn format_properties_title(properties: &RepositoryItemProperties) -> (String, String) {
	let rel = properties.relative_path.trim();
	let kind = if rel.is_empty() || rel == "." {
		"Repository".to_string()
	} else {
		let lower = properties.item_type.to_ascii_lowercase();
		if lower.contains("folder") || lower.contains("tree") || lower.contains("directory") {
			"Folder".to_string()
		} else if lower.contains("file") || lower.contains("blob") {
			"File".to_string()
		} else if lower.contains("symlink") || lower.contains("link") {
			"Symlink".to_string()
		} else {
			properties.item_type.clone()
		}
	};
	let target = if rel.is_empty() || rel == "." {
		"/".to_string()
	} else {
		format!("/{}", rel.trim_start_matches('/'))
	};
	let kind_target = format!("{kind} - {target}");
	let window_title = format!("Properties - {kind_target}");
	(kind_target, window_title)
}

fn format_properties_plain_text(
	properties: &RepositoryItemProperties,
	repo_path: Option<&str>,
) -> String {
	let date = |ts: Option<i64>| {
		ts.and_then(|v| Local.timestamp_opt(v, 0).single())
			.map(|v| v.format("%Y-%m-%d %H:%M").to_string())
			.unwrap_or_else(|| "Not available".to_string())
	};
	let clean_location = repo_path
		.map(|root| {
			let base = display_path(root);
			if properties.relative_path == "." || properties.relative_path.is_empty() {
				base
			} else {
				format!("{base}/{}", properties.relative_path)
			}
		})
		.unwrap_or_else(|| properties.relative_path.clone());
	let last_git = properties
		.last_git_commit
		.as_ref()
		.map(|c| {
			let sha: String = c.oid.chars().take(8).collect();
			format!("{sha} ({}) - {}", date(Some(c.timestamp)), c.oid)
		})
		.unwrap_or_else(|| "No commit recorded".to_string());
	let first_git = properties
		.first_git_commit
		.as_ref()
		.map(|c| {
			let sha: String = c.oid.chars().take(8).collect();
			format!("{sha} ({}) - {}", date(Some(c.timestamp)), c.oid)
		})
		.unwrap_or_else(|| "Not available".to_string());
	let (_, full_title) = format_properties_title(properties);
	let mut out = format!(
		"{full_title}\n\nLocation: {clean_location}\nRelative path: {}\nItem type: {}\nGit status: {}\nWorking-tree size: {}\nGit HEAD size: {}\nLast disk edit: {}\nLast Git edit: {last_git}\nFirst recorded: {first_git}\nUnique blob size: {}\n\nObject type: {}\nObject ID: {}\nFile mode: {}\nRecorded changes: {}\nRename events: {}",
		properties.relative_path,
		properties.item_type,
		if properties.tracked { "Tracked in Git" } else { "Untracked" },
		format_bytes(properties.filesystem_size_bytes),
		format_optional_bytes(properties.git_head_size_bytes),
		date(properties.last_filesystem_modified_unix),
		format_optional_bytes(properties.historical_unique_blob_bytes),
		properties.head_object_kind.as_deref().unwrap_or("No HEAD object"),
		properties.head_object_oid.as_deref().unwrap_or("Not present in HEAD"),
		properties.head_file_mode.map(|m| format!("{m:06o}")).unwrap_or_else(|| "Not present in HEAD".to_string()),
		properties.history.len(),
		properties.rename_events.len(),
	);
	if let Some(oid) = &properties.lfs_object_oid {
		out.push_str(&format!(
			"\nLFS pointer OID: sha256:{oid}\nLFS declared size: {}",
			format_optional_bytes(properties.lfs_object_size_bytes)
		));
	}
	out
}

struct MiniCommitViewer {
	repo_path: String,
	oid: String,
	details: Option<CommitDetails>,
	loading: bool,
	error: Option<String>,
	text_mode: bool,
	text_state: Entity<TextareaState>,
}

pub struct MiniSurface {
	workspace: Entity<WorkspaceStore>,
	_store_observer: Subscription,
	properties: Option<RepositoryItemProperties>,
	properties_text_mode: bool,
	properties_text_state: Option<Entity<TextareaState>>,
	file_editor: Option<MiniFileEditor>,
	commit_viewer: Option<MiniCommitViewer>,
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
            properties_text_mode: false,
            properties_text_state: None,
            file_editor: None,
            commit_viewer: None,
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

	pub fn new_properties(
		properties: RepositoryItemProperties,
		repo_path: String,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> Self {
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
		let plain = format_properties_plain_text(&properties, Some(&repo_path));
		let text_state = cx.new(|cx| {
			let mut s = TextareaState::new(window, cx);
			s.set_value(plain, window, cx);
			s
		});
		Self {
			workspace,
			_store_observer: observer,
			properties: Some(properties),
			properties_text_mode: false,
			properties_text_state: Some(text_state),
			file_editor: None,
			commit_viewer: None,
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

	/// Opens the Mini surface in `commit-viewer-mini` mode for a specific commit SHA.
	pub fn new_commit_viewer(
		repo_path: String,
		oid: String,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> Self {
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
		let text_state = cx.new(|cx| TextareaState::new(window, cx));
		let mut view = Self {
			workspace,
			_store_observer: observer,
			properties: None,
			properties_text_mode: false,
			properties_text_state: None,
			file_editor: None,
			commit_viewer: Some(MiniCommitViewer {
				repo_path: repo_path.clone(),
				oid: oid.clone(),
				details: None,
				loading: true,
				error: None,
				text_mode: false,
				text_state,
			}),
			rename_history: None,
			commit_history: None,
			history_repo_path: Some(repo_path),
			expanded_history_commit: None,
			expanded_history_details: None,
			history_details_loading: false,
			history_details_error: None,
			properties_tab: PropertiesTab::General,
			startup_error: None,
		};
		view.load_commit_viewer(window, cx);
		view
	}

	fn load_commit_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let Some(viewer) = self.commit_viewer.as_mut() else {
			return;
		};
		viewer.loading = true;
		viewer.error = None;
		let repo_path = viewer.repo_path.clone();
		let oid = viewer.oid.clone();
		let text_state = viewer.text_state.clone();
		cx.notify();
		cx.spawn_in(window, async move |this, cx| {
			let rp = repo_path.clone();
			let result = cx
				.background_spawn(async move { GitManagerServer::commit_details(rp, oid) })
				.await;
			let _ = this.update_in(cx, |this, window, cx| {
				if let Some(viewer) = this.commit_viewer.as_mut() {
					viewer.loading = false;
					match result {
						Ok(details) => {
							let formatted = format_commit_details_text(&repo_path, &details);
							text_state.update(cx, |s, cx| s.set_value(formatted, window, cx));
							viewer.details = Some(details);
							viewer.error = None;
						}
						Err(err) => {
							viewer.error = Some(err);
						}
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn open_commit_viewer_mini(&self, repo_path: String, oid: String, cx: &mut Context<Self>) {
		let short_oid: String = oid.chars().take(8).collect();
		let repo_name = std::path::Path::new(&repo_path)
			.file_name()
			.map(|n| n.to_string_lossy().to_string())
			.unwrap_or_else(|| "repository".to_string());
		let options = WindowOptions {
			window_bounds: Some(WindowBounds::centered(None, size(px(560.), px(440.)), cx)),
			window_min_size: Some(size(px(440.), px(340.))),
			titlebar: Some(gpui_kit::TitlebarOptions {
				title: Some(format!("Commit - {short_oid} - {repo_name}").into()),
				..Default::default()
			}),
			app_id: Some("gitmanager-commit-viewer-mini".into()),
			..Default::default()
		};
		cx.open_window(options, move |window, cx| {
			let view = cx.new(|cx| MiniSurface::new_commit_viewer(repo_path, oid, window, cx));
			cx.new(|cx| Root::new(view, window, cx))
		})
		.detach_and_log_err(cx);
	}

	fn render_commit_viewer(&mut self, cx: &mut Context<Self>) -> Div {
		let dark = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.map(|s| s.preferences.theme_mode == "dark")
			.unwrap_or(true);
		let border_color = cx.theme().border;
		let surface_bg = cx.theme().colors.group_box;
		let dim_color = cx.theme().muted_foreground;
		let accent_color: Hsla = if dark {
			rgb(0xf06d2f).into()
		} else {
			rgb(0xd9571d).into()
		};

		let Some(viewer) = &self.commit_viewer else {
			return div();
		};
		let repo_path = viewer.repo_path.clone();
		let oid = viewer.oid.clone();
		let short_oid: String = oid.chars().take(8).collect();
		let loading = viewer.loading;
		let error = viewer.error.clone();
		let text_mode = viewer.text_mode;
		let text_state = viewer.text_state.clone();
		let details = viewer.details.clone();

		let header = h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.gap_2()
			.px_3()
			.py_2()
			.bg(surface_bg)
			.border_b_1()
			.border_color(border_color)
			.child(
				h_flex()
					.items_baseline()
					.gap_2()
					.child(div().text_sm().font_semibold().child("Commit"))
					.child(div().text_xs().font_semibold().text_color(accent_color).child(short_oid)),
			)
			.child(
				h_flex()
					.items_center()
					.gap_1p5()
					.child(
						Button::new("mini-commit-ui")
							.label("UI")
							.selected(!text_mode)
							.on_click(cx.listener(|this, _, _, cx| {
								if let Some(v) = this.commit_viewer.as_mut() {
									v.text_mode = false;
								}
								cx.notify();
							})),
					)
					.child(
						Button::new("mini-commit-text")
							.label("Text")
							.selected(text_mode)
							.on_click(cx.listener(|this, _, _, cx| {
								if let Some(v) = this.commit_viewer.as_mut() {
									v.text_mode = true;
								}
								cx.notify();
							})),
					)
					.child(
						Button::new("mini-commit-open-detail")
							.label("Open in Main")
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_commit_in_main(repo_path.clone(), oid.clone(), cx);
							})),
					),
			);

		let body: AnyElement = if loading {
			div()
				.flex_1()
				.w_full()
				.flex()
				.items_center()
				.justify_center()
				.child(render_ring_spinner("mini-commit-ring", 28.0, dark, Some("Loading commit…")))
				.into_any_element()
		} else if let Some(err) = error {
			div()
				.flex_1()
				.w_full()
				.p_4()
				.text_xs()
				.text_color(rgb(0xe5534b))
				.child(err)
				.into_any_element()
		} else if text_mode {
			div()
				.flex_1()
				.w_full()
				.min_h_0()
				.p_2()
				.child(Textarea::new(&text_state).h_full().w_full())
				.into_any_element()
		} else if let Some(details) = details {
			let row = |label: &str, value: String| {
				h_flex()
					.w_full()
					.items_start()
					.gap_2()
					.child(div().w(px(96.)).flex_shrink_0().text_xs().text_color(dim_color).child(label.to_string()))
					.child(div().flex_1().min_w_0().text_xs().child(value))
			};
			v_flex()
				.flex_1()
				.w_full()
				.min_h_0()
				.overflow_y_scrollbar()
				.p_3()
				.gap_2p5()
				.child(div().text_sm().font_semibold().child(details.summary.clone()))
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child(format!(
							"{} files changed · +{} · -{}",
							details.files_changed, details.insertions, details.deletions
						)),
				)
				.child(div().w_full().border_t_1().border_color(border_color))
				.child(row("Commit", details.oid.clone()))
				.child(row("Author", format!("{} <{}>", details.author_name, details.author_email)))
				.child(row("Authored", details.authored_at.clone()))
				.child(div().w_full().border_t_1().border_color(border_color))
				.child(div().text_xs().child(details.message.trim().to_string()))
				.into_any_element()
		} else {
			div().flex_1().into_any_element()
		};

		v_flex()
			.size_full()
			.bg(cx.theme().background)
			.text_color(cx.theme().foreground)
			.child(header)
			.child(body)
	}

    /// Opens the Mini surface in File Viewer / Editor mode for a repository file.
    pub fn new_file_editor(
        repo_path: String,
        relative_path: String,
        source: String,
        branch: Option<String>,
        start_editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        let editor_state = cx.new(|cx| TextareaState::new(window, cx));
        let filename = relative_path.rsplit('/').next().unwrap_or(&relative_path);
        let default_msg = format!("Update {filename}");
        let commit_message_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(format!("Commit message (default: {default_msg})"))
        });
        let mut view = Self {
            workspace,
            _store_observer: observer,
            properties: None,
            properties_text_mode: false,
            properties_text_state: None,
            file_editor: Some(MiniFileEditor {
                repo_path: repo_path.clone(),
                relative_path: relative_path.clone(),
                source: source.clone(),
                branch: branch.clone(),
                content: String::new(),
                editing: start_editing && source == "local",
                markdown_preview: is_markdown_path(&relative_path),
                editor_state,
                commit_message_input,
                save_dialog_open: false,
                commit_dropdown_open: false,
                commit_action: MiniCommitAction::CommitOnly,
                loading: true,
                saving: false,
                status: None,
                error: None,
            }),
            commit_viewer: None,
            rename_history: None,
            commit_history: None,
            history_repo_path: Some(repo_path),
            expanded_history_commit: None,
            expanded_history_details: None,
            history_details_loading: false,
            history_details_error: None,
            properties_tab: PropertiesTab::General,
            startup_error: None,
        };
        view.load_editor_file(window, cx);
        view
    }

    fn load_editor_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.file_editor.as_mut() else {
            return;
        };
        editor.loading = true;
        editor.error = None;
        let repo_path = editor.repo_path.clone();
        let relative_path = editor.relative_path.clone();
        let source = editor.source.clone();
        let branch = editor.branch.clone();
        let editor_state = editor.editor_state.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    GitManagerServer::read_repository_file(repo_path, relative_path, source, branch)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(editor) = this.file_editor.as_mut() {
                    editor.loading = false;
                    match result {
                        Ok(content) => {
                            editor.content = content.clone();
                            editor.error = None;
                            editor_state.update(cx, |state, cx| {
                                state.set_value(content, window, cx);
                            });
                        }
                        Err(error) => {
                            editor.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

	fn save_editor_file_local(&mut self, cx: &mut Context<Self>) {
		let Some(editor) = self.file_editor.as_mut() else {
			return;
		};
		if editor.source != "local" || editor.saving {
			return;
		}
		let content = editor.editor_state.read(cx).value().to_string();
		let repo_path = editor.repo_path.clone();
		let relative_path = editor.relative_path.clone();
		editor.saving = true;
		editor.save_dialog_open = false;
		editor.commit_dropdown_open = false;
		editor.status = Some("Saving locally…".to_string());
		editor.error = None;
		cx.notify();
		cx.spawn(async move |this, cx| {
			let content_clone = content.clone();
			let result = cx
				.background_spawn(async move {
					GitManagerServer::write_repository_file(repo_path, relative_path, content_clone)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				if let Some(editor) = this.file_editor.as_mut() {
					editor.saving = false;
					match result {
						Ok(()) => {
							editor.content = content;
							editor.status = Some("Saved locally".to_string());
						}
						Err(error) => {
							editor.status = None;
							editor.error = Some(error);
						}
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn commit_editor_file(&mut self, action: MiniCommitAction, cx: &mut Context<Self>) {
		let Some(editor) = self.file_editor.as_mut() else {
			return;
		};
		if editor.source != "local" || editor.saving {
			return;
		}
		let content = editor.editor_state.read(cx).value().to_string();
		let raw_msg = editor.commit_message_input.read(cx).value().trim().to_string();
		let filename = editor
			.relative_path
			.rsplit('/')
			.next()
			.unwrap_or(&editor.relative_path)
			.to_string();
		let commit_message = if raw_msg.is_empty() {
			format!("Update {filename}")
		} else {
			raw_msg
		};
		let repo_path = editor.repo_path.clone();
		let relative_path = editor.relative_path.clone();
		let repo_name = std::path::Path::new(&repo_path)
			.file_name()
			.map(|n| n.to_string_lossy().to_string())
			.unwrap_or_else(|| "repository".to_string());

		editor.saving = true;
		editor.save_dialog_open = false;
		editor.commit_dropdown_open = false;
		editor.status = Some(match action {
			MiniCommitAction::CommitOnly => "Saving & committing…".to_string(),
			MiniCommitAction::CommitAndPush => "Committing & queuing push…".to_string(),
			MiniCommitAction::SyncPullAndPush => "Committing & queuing sync…".to_string(),
		});
		editor.error = None;
		cx.notify();

		cx.spawn(async move |this, cx| {
			let content_clone = content.clone();
			let result: Result<String, String> = cx
				.background_spawn(async move {
					GitManagerServer::write_repository_file(
						repo_path.clone(),
						relative_path.clone(),
						content_clone,
					)?;
					GitManagerServer::stage_repository_paths(
						repo_path.clone(),
						vec![relative_path],
					)?;
					let preview = GitManagerServer::preview_repository_commit(repo_path.clone())?;
					let (oid, _) = GitManagerServer::create_repository_commit(
						repo_path.clone(),
						commit_message,
						preview.index_tree,
					)?;
					let short_oid: String = oid.chars().take(8).collect();
					match action {
						MiniCommitAction::CommitOnly => Ok(format!("Committed {short_oid}")),
						MiniCommitAction::CommitAndPush => {
							GitManagerServer::enqueue_task(EnqueueTaskRequest {
								repo_name: repo_name.clone(),
								disk_path: repo_path,
								kind: "push".to_string(),
								title: Some(format!("Push {repo_name}")),
								clone_url: None,
								commit_message: None,
								branch: None,
								paths: None,
							})?;
							Ok(format!("Committed {short_oid} · push queued"))
						}
						MiniCommitAction::SyncPullAndPush => {
							GitManagerServer::enqueue_task(EnqueueTaskRequest {
								repo_name: repo_name.clone(),
								disk_path: repo_path.clone(),
								kind: "pull".to_string(),
								title: Some(format!("Pull {repo_name}")),
								clone_url: None,
								commit_message: None,
								branch: None,
								paths: None,
							})?;
							GitManagerServer::enqueue_task(EnqueueTaskRequest {
								repo_name: repo_name.clone(),
								disk_path: repo_path,
								kind: "push".to_string(),
								title: Some(format!("Push {repo_name}")),
								clone_url: None,
								commit_message: None,
								branch: None,
								paths: None,
							})?;
							Ok(format!("Committed {short_oid} · sync queued"))
						}
					}
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				if let Some(editor) = this.file_editor.as_mut() {
					editor.saving = false;
					match result {
						Ok(msg) => {
							editor.content = content;
							editor.status = Some(msg);
						}
						Err(error) => {
							editor.status = None;
							editor.error = Some(error);
						}
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

    fn open_editor_item_properties(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.file_editor else {
            return;
        };
        let repo_path = editor.repo_path.clone();
        let relative_path = editor.relative_path.clone();
        cx.spawn(async move |_this, cx| {
            let result = cx
                .background_spawn(async move {
                    GitManagerServer::repository_item_properties(repo_path.clone(), relative_path)
                        .map(|props| (props, repo_path))
                })
                .await;
            if let Ok((properties, repo_path)) = result {
                let _ = cx.update(|cx| {
                    let (_, window_title) = format_properties_title(&properties);
                    let options = WindowOptions {
                        window_bounds: Some(WindowBounds::centered(None, size(px(420.), px(540.)), cx)),
                        window_min_size: Some(size(px(420.), px(540.))),
                        titlebar: Some(gpui_kit::TitlebarOptions {
                            title: Some(window_title.into()),
                            ..Default::default()
                        }),
                        is_resizable: false,
                        app_id: Some("gitmanager-mini-properties".into()),
                        ..Default::default()
                    };
                    cx.open_window(options, |window, cx| {
                        crate::icons::apply_native_window_icon();
                        let view = cx.new(|cx| MiniSurface::new_properties(properties, repo_path, window, cx));
                        cx.new(|cx| Root::new(view, window, cx))
                    })
                    .detach_and_log_err(cx);
                });
            }
        })
        .detach();
    }

	fn render_file_editor(&mut self, cx: &mut Context<Self>) -> Div {
		let dark = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.map(|s| s.preferences.theme_mode == "dark")
			.unwrap_or(true);
		let border_color = cx.theme().border;
		let surface_bg = cx.theme().background;
		let header_bg = cx.theme().colors.group_box;
		let hover_bg = cx.theme().muted;
		let dim_color = cx.theme().muted_foreground;

		let Some(editor) = &self.file_editor else {
			return div();
		};
		let filename = editor
			.relative_path
			.rsplit('/')
			.next()
			.unwrap_or(&editor.relative_path)
			.to_string();
		let is_local = editor.source == "local";
		let editing = editor.editing;
		let markdown_preview = editor.markdown_preview;
		let is_md = is_markdown_path(&editor.relative_path);
		let loading = editor.loading;
		let saving = editor.saving;
		let save_dialog_open = editor.save_dialog_open;
		let commit_dropdown_open = editor.commit_dropdown_open;
		let commit_action = editor.commit_action;
		let commit_input = editor.commit_message_input.clone();
		let status = editor.status.clone();
		let error = editor.error.clone();
		let rel_path = editor.relative_path.clone();
		let content_snapshot = editor.content.clone();
		let editor_state = editor.editor_state.clone();

        let mut header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .bg(header_bg)
            .border_b_1()
            .border_color(border_color)
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(render_file_icon(dark))
                    .child(div().text_sm().font_semibold().whitespace_nowrap().child(filename))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_xs()
                            .truncate()
                            .text_color(dim_color)
                            .child(rel_path.clone()),
                    ),
            );

        let mut controls = h_flex().items_center().gap_1p5();
        if let Some(msg) = status {
            controls = controls.child(div().text_xs().text_color(dim_color).mr_1().child(msg));
        }
        if is_md && !editing {
            controls = controls.child(
                Button::new("mini-file-md-toggle")
                    .label(if markdown_preview { "Source" } else { "Preview" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ed) = this.file_editor.as_mut() {
                            ed.markdown_preview = !ed.markdown_preview;
                        }
                        cx.notify();
                    })),
            );
        }
        if is_local {
            controls = controls.child(
                Button::new("mini-file-mode-toggle")
                    .label(if editing { "Read" } else { "Edit" })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ed) = this.file_editor.as_mut() {
                            ed.editing = !ed.editing;
                            ed.status = None;
                        }
                        cx.notify();
                    })),
            );
            if editing {
                controls = controls.child(
                    Button::new("mini-file-save")
                        .label(if saving { "Saving…" } else { "Save" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ed) = this.file_editor.as_mut() {
                                if !ed.saving {
                                    ed.save_dialog_open = true;
                                    ed.commit_dropdown_open = false;
                                }
                            }
                            cx.notify();
                        })),
                );
            }
        }
        controls = controls.child(
            Button::new("mini-file-props")
                .label("Properties")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_editor_item_properties(cx);
                })),
        );
        header = header.child(controls);

        let body: AnyElement = if loading {
            div()
                .flex_1()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .child(render_ring_spinner("mini-file-loading-ring", 32.0, dark, Some("Loading file…")))
                .into_any_element()
        } else if let Some(err) = error {
            div()
                .flex_1()
                .w_full()
                .p_4()
                .text_xs()
                .text_color(rgb(0xe5534b))
                .child(err)
                .into_any_element()
        } else if editing {
            div()
                .flex_1()
                .w_full()
                .min_h_0()
                .p_2()
                .bg(surface_bg)
                .child(Textarea::new(&editor_state).h_full().w_full())
                .into_any_element()
        } else if is_md && markdown_preview {
            let rendered_md = render_markdown_document(
                &content_snapshot,
                dark,
                border_color,
                surface_bg,
                header_bg,
                dim_color,
                cx.theme().foreground,
            );
            div()
                .flex_1()
                .w_full()
                .min_h_0()
                .overflow_y_scrollbar()
                .bg(surface_bg)
                .child(rendered_md)
                .into_any_element()
        } else {
            let mut lines_col = v_flex()
                .w_full()
                .p_3()
                .gap(px(2.))
                .text_xs();
            for (idx, line) in content_snapshot.lines().take(2000).enumerate() {
                lines_col = lines_col.child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_3()
                        .child(
                            div()
                                .w(px(36.))
                                .flex_shrink_0()
                                .text_right()
                                .text_color(dim_color)
                                .child(format!("{}", idx + 1)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(cx.theme().foreground)
                                .child(highlight_code_line(line, &rel_path, dark)),
                        ),
                );
            }
            div()
                .flex_1()
                .w_full()
                .min_h_0()
                .bg(surface_bg)
                .overflow_y_scrollbar()
                .child(lines_col)
                .into_any_element()
        };

        let mut root = v_flex()
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(header)
            .child(body);

        if save_dialog_open {
            let mut dropdown_trigger = div().relative().child(
                Button::new("mini-save-commit-dropdown")
                    .label("▾")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ed) = this.file_editor.as_mut() {
                            ed.commit_dropdown_open = !ed.commit_dropdown_open;
                        }
                        cx.notify();
                    })),
            );

            if commit_dropdown_open {
                let mut opts = v_flex()
                    .w(px(210.))
                    .py_1()
                    .bg(header_bg)
                    .border_1()
                    .border_color(border_color)
                    .rounded(px(6.))
                    .shadow_lg();
                for (idx, (act, title, desc)) in [
                    (MiniCommitAction::CommitOnly, "Commit this change", "Save & commit locally"),
                    (MiniCommitAction::CommitAndPush, "Commit & Push", "Commit & push to remote"),
                    (MiniCommitAction::SyncPullAndPush, "Sync (Pull & Push)", "Commit, pull upstream & push"),
                ]
                .into_iter()
                .enumerate()
                {
                    opts = opts.child(
                        v_flex()
                            .id(("mini-commit-opt", idx as u64))
                            .cursor_pointer()
                            .px_3()
                            .py_1p5()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ed) = this.file_editor.as_mut() {
                                    ed.commit_action = act;
                                    ed.commit_dropdown_open = false;
                                }
                                cx.notify();
                            }))
                            .child(div().text_xs().font_semibold().child(title))
                            .child(div().text_xs().text_color(dim_color).child(desc)),
                    );
                }
                dropdown_trigger = dropdown_trigger.child(
                    deferred(div().absolute().top(px(34.)).right_0().child(opts)).with_priority(65),
                );
            }

            let dialog = v_flex()
                .w(px(440.))
                .gap_3()
                .p_4()
                .bg(header_bg)
                .border_1()
                .border_color(border_color)
                .rounded(px(8.))
                .shadow_lg()
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().font_semibold().child("Save Changes"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(dim_color)
                                .child("Do you want to save this to Local or Remote?"),
                        ),
                )
                .child(
                    v_flex()
                        .gap_1p5()
                        .pt_2()
                        .border_t_1()
                        .border_color(border_color)
                        .child(div().text_xs().font_semibold().child("Commit message (for Git commit / push / sync)"))
                        .child(Input::new(&commit_input)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(border_color)
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("mini-save-cancel")
                                        .label("Cancel")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(ed) = this.file_editor.as_mut() {
                                                ed.save_dialog_open = false;
                                                ed.commit_dropdown_open = false;
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("mini-save-local-only")
                                        .label("Save Locally")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save_editor_file_local(cx);
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("mini-save-commit-run")
                                        .label(commit_action.label())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.commit_editor_file(commit_action, cx);
                                        })),
                                )
                                .child(dropdown_trigger),
                        ),
                );

            root = root.child(
                deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x00000088))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(dialog),
                )
                .with_priority(60),
            );
        }

        root
    }

	pub fn new_configured(config: MiniLaunchConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
		if config.panel == "commit-viewer-mini" || config.panel == "commit" {
			if let Some(MiniTargetType::Commit(oid)) = config.target_type.clone() {
				if let MiniTarget::Path(path) = config.target {
					let repo_path = path.to_string_lossy().into_owned();
					let short_oid: String = oid.chars().take(8).collect();
					let repo_name = path
						.file_name()
						.map(|n| n.to_string_lossy().to_string())
						.unwrap_or_else(|| "repository".to_string());
					window.set_window_title(&format!("Commit - {short_oid} - {repo_name}"));
					return Self::new_commit_viewer(repo_path, oid, window, cx);
				}
			}
		}
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
		let mut view = Self {
			workspace,
			_store_observer: observer,
			properties: None,
			properties_text_mode: false,
			properties_text_state: None,
			file_editor: None,
			commit_viewer: None,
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
			MiniTarget::Path(path) => view.load_path_properties(path, config.target_type, window, cx),
			MiniTarget::Repository(repository) => {
				view.startup_error = Some(format!("Repository target '{repository}' is parsed; use --target=path:<repo-path> for local properties or commit-viewer-mini."));
			}
		}
		view
	}

	fn load_path_properties(
		&mut self,
		target: std::path::PathBuf,
		target_type: Option<MiniTargetType>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.startup_error = Some(format!("Loading properties for {}…", target.display()));
		cx.notify();
		cx.spawn_in(window, async move |this, cx| {
			let result = cx.background_spawn(async move {
				let target = std::fs::canonicalize(&target)
					.map_err(|error| format!("Could not open target path: {error}"))?;
				let metadata = std::fs::metadata(&target)
					.map_err(|error| format!("Could not inspect target path: {error}"))?;
				match target_type {
					Some(MiniTargetType::File) if !metadata.is_file() => return Err("The target-type is file, but the supplied path is not a file.".to_string()),
					Some(MiniTargetType::Folder) if !metadata.is_dir() => return Err("The target-type is folder, but the supplied path is not a folder.".to_string()),
					Some(MiniTargetType::Commit(_)) => return Err("Use --panel=commit-viewer-mini for commit targets.".to_string()),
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
			let _ = this.update_in(cx, |this, window, cx| {
				match result {
					Ok((properties, repo_path)) => {
						let (_, window_title) = format_properties_title(&properties);
						window.set_window_title(&window_title);
						let plain = format_properties_plain_text(&properties, Some(&repo_path));
						let text_state = cx.new(|cx| {
							let mut s = TextareaState::new(window, cx);
							s.set_value(plain, window, cx);
							s
						});
						this.properties = Some(properties);
						this.properties_text_state = Some(text_state);
						this.history_repo_path = Some(repo_path);
						this.startup_error = None;
					}
					Err(error) => this.startup_error = Some(error),
				}
				cx.notify();
			});
		}).detach();
	}

    #[allow(dead_code)]
    fn new_rename_history(events: Vec<RenameEvent>, cx: &mut Context<Self>) -> Self {
        let workspace = cx.global::<WorkspaceHandle>().0.clone();
        let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            _store_observer: observer,
            properties: None,
            properties_text_mode: false,
            properties_text_state: None,
            file_editor: None,
            commit_viewer: None,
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
            properties_text_mode: false,
            properties_text_state: None,
            file_editor: None,
            commit_viewer: None,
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
		focus_or_open_main_for_commit(repo_path, oid, cx);
	}

    #[allow(dead_code)]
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
		focus_or_open_main(cx);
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

fn clean_property_row(label: &str, value: &str, muted_fg: Hsla, fg: Hsla) -> Div {
	h_flex()
		.w_full()
		.items_start()
		.gap_2()
		.py(px(3.))
		.child(
			div()
				.w(px(126.))
				.flex_shrink_0()
				.text_xs()
				.text_color(muted_fg)
				.child(label.to_string()),
		)
		.child(
			div()
				.flex_1()
				.min_w_0()
				.text_xs()
				.text_color(fg)
				.child(value.to_string()),
		)
}

impl Render for MiniSurface {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.workspace.read(cx).clone();
        if self.file_editor.is_some() {
            return self.render_file_editor(cx);
        }
        if self.commit_viewer.is_some() {
            return self.render_commit_viewer(cx);
        }
        if self.properties.is_none() {
            if let Some(error) = &self.startup_error {
                let dark = store
                    .snapshot
                    .as_ref()
                    .map(|s| s.preferences.theme_mode == "dark")
                    .unwrap_or(true);
                let is_loading = error.starts_with("Loading properties");
                let panel = v_flex()
                    .size_full()
                    .p_5()
                    .gap_3()
                    .items_center()
                    .justify_center()
                    .child(if is_loading {
                        render_ring_spinner("mini-props-loading-ring", 36.0, dark, Some("Loading properties…"))
                    } else {
                        v_flex()
                            .gap_2()
                            .child(div().font_semibold().child("Mini · Properties"))
                            .child(div().text_sm().text_color(cx.theme().muted_foreground).child(error.clone()))
                    });
                return div()
                    .size_full()
                    .bg(cx.theme().background)
                    .text_color(cx.theme().foreground)
                    .child(panel);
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
                    let _short_oid = oid.chars().take(10).collect::<String>();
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
			let (kind_target, _) = format_properties_title(properties);
			let muted_fg = cx.theme().muted_foreground;
			let fg = cx.theme().foreground;
			let dark = store
				.snapshot
				.as_ref()
				.map(|s| s.preferences.theme_mode == "dark")
				.unwrap_or(true);
			let accent_color: Hsla = if dark {
				rgb(0xf06d2f).into()
			} else {
				rgb(0xd9571d).into()
			};
			let hover_bg = cx.theme().muted;
			let text_mode = self.properties_text_mode;
			let clean_location = self
				.history_repo_path
				.as_deref()
				.map(|root| {
					let base = display_path(root);
					if properties.relative_path == "." || properties.relative_path.is_empty() {
						base
					} else {
						format!("{base}/{}", properties.relative_path)
					}
				})
				.unwrap_or_else(|| properties.relative_path.clone());

			let mut panel = v_flex().size_full().gap_2p5().p_3()
				.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_2()
						.child(
							div()
								.min_w_0()
								.flex_1()
								.truncate()
								.text_sm()
								.font_semibold()
								.child(kind_target),
						)
						.child(
							h_flex()
								.flex_shrink_0()
								.items_center()
								.gap_1()
								.child(
									Button::new("properties-mode-ui")
										.label("UI")
										.selected(!text_mode)
										.on_click(cx.listener(|this, _, _, cx| {
											this.properties_text_mode = false;
											cx.notify();
										})),
								)
								.child(
									Button::new("properties-mode-text")
										.label("Text")
										.selected(text_mode)
										.on_click(cx.listener(|this, _, _, cx| {
											this.properties_text_mode = true;
											cx.notify();
										})),
								),
						),
				);

			if text_mode {
				if let Some(text_state) = self.properties_text_state.clone() {
					panel = panel
						.child(div().w_full().border_t_1().border_color(cx.theme().border))
						.child(
							div()
								.flex_1()
								.w_full()
								.min_h_0()
								.child(Textarea::new(&text_state).h_full().w_full()),
						);
				}
			} else {
				let mut body = v_flex().flex_1().w_full().min_h_0().overflow_y_scrollbar().gap_2();
				match self.properties_tab {
					PropertiesTab::General => {
						body = body
							.child(clean_property_row("Location", &clean_location, muted_fg, fg))
							.child(clean_property_row("Relative path", &properties.relative_path, muted_fg, fg))
							.child(clean_property_row("Item type", &properties.item_type, muted_fg, fg))
							.child(clean_property_row("Git status", if properties.tracked { "Tracked in Git" } else { "Untracked" }, muted_fg, fg))
							.child(clean_property_row("Working-tree size", &format_bytes(properties.filesystem_size_bytes), muted_fg, fg))
							.child(clean_property_row("Git HEAD size", &format_optional_bytes(properties.git_head_size_bytes), muted_fg, fg))
							.child(clean_property_row("Last disk edit", &date(properties.last_filesystem_modified_unix), muted_fg, fg));

						if let Some(commit) = &properties.last_git_commit {
							let short: String = commit.oid.chars().take(8).collect();
							let commit_oid = commit.oid.clone();
							let repo_path = self.history_repo_path.clone().unwrap_or_default();
							let label_text = format!("{short} · {}", date(Some(commit.timestamp)));
							body = body.child(
								h_flex()
									.w_full()
									.items_start()
									.gap_2()
									.py(px(3.))
									.child(div().w(px(126.)).flex_shrink_0().text_xs().text_color(muted_fg).child("Last Git edit"))
									.child(
										div()
											.id("prop-last-git-commit")
											.cursor_pointer()
											.px(px(4.))
											.mx(px(-4.))
											.rounded(px(3.))
											.text_xs()
											.font_semibold()
											.text_color(accent_color)
											.hover(move |s| s.bg(hover_bg))
											.on_click(cx.listener(move |this, _, _, cx| {
												this.open_commit_viewer_mini(repo_path.clone(), commit_oid.clone(), cx);
											}))
											.child(label_text),
									),
							);
						} else {
							body = body.child(clean_property_row("Last Git edit", "No commit recorded", muted_fg, fg));
						}

						if let Some(commit) = &properties.first_git_commit {
							let short: String = commit.oid.chars().take(8).collect();
							let commit_oid = commit.oid.clone();
							let repo_path = self.history_repo_path.clone().unwrap_or_default();
							let label_text = format!("{short} · {}", date(Some(commit.timestamp)));
							body = body.child(
								h_flex()
									.w_full()
									.items_start()
									.gap_2()
									.py(px(3.))
									.child(div().w(px(126.)).flex_shrink_0().text_xs().text_color(muted_fg).child("First recorded"))
									.child(
										div()
											.id("prop-first-git-commit")
											.cursor_pointer()
											.px(px(4.))
											.mx(px(-4.))
											.rounded(px(3.))
											.text_xs()
											.font_semibold()
											.text_color(accent_color)
											.hover(move |s| s.bg(hover_bg))
											.on_click(cx.listener(move |this, _, _, cx| {
												this.open_commit_viewer_mini(repo_path.clone(), commit_oid.clone(), cx);
											}))
											.child(label_text),
									),
							);
						}

						body = body
							.child(clean_property_row("Unique blob size", &format_optional_bytes(properties.historical_unique_blob_bytes), muted_fg, fg))
							.child(
								div()
									.pt_1()
									.text_xs()
									.text_color(muted_fg)
									.child("Git sizes are uncompressed blob bytes, not .git packfile disk usage."),
							);
					}
					PropertiesTab::Object => {
						body = body
							.child(clean_property_row("Object type", properties.head_object_kind.as_deref().unwrap_or("No HEAD object"), muted_fg, fg))
							.child(clean_property_row("Object ID", properties.head_object_oid.as_deref().unwrap_or("Not present in HEAD"), muted_fg, fg))
							.child(clean_property_row("File mode", &properties.head_file_mode.map(|mode| format!("{mode:06o}")).unwrap_or_else(|| "Not present in HEAD".to_string()), muted_fg, fg))
							.child(clean_property_row("Content size", &format_optional_bytes(properties.git_head_size_bytes), muted_fg, fg))
							.child(clean_property_row("Tracking", if properties.tracked { "Present in HEAD" } else { "Not present in HEAD" }, muted_fg, fg));
						if let Some(oid) = &properties.lfs_object_oid {
							body = body
								.child(clean_property_row("LFS pointer OID", &format!("sha256:{oid}"), muted_fg, fg))
								.child(clean_property_row("LFS declared size", &format_optional_bytes(properties.lfs_object_size_bytes), muted_fg, fg));
						}
					}
					PropertiesTab::History => {
						body = body
							.child(clean_property_row("Recorded changes", &properties.history.len().to_string(), muted_fg, fg))
							.child(clean_property_row("Rename events", if properties.rename_events.is_empty() { "None detected" } else { "Detected in Git history" }, muted_fg, fg))
							.child(
								div()
									.pt_1()
									.child(
										Button::new("properties-open-history-win")
											.label("Open Commit History Window")
											.on_click(cx.listener(|this, _, _, cx| {
												this.open_commit_history(cx);
											})),
									),
							);
					}
				}
				panel = panel
					.child(tabs)
					.child(div().w_full().border_t_1().border_color(cx.theme().border))
					.child(body);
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
            let dark = store
                .snapshot
                .as_ref()
                .map(|s| s.preferences.theme_mode == "dark")
                .unwrap_or(true);
            content = content.child(
                div()
                    .w_full()
                    .py_6()
                    .flex()
                    .justify_center()
                    .child(render_ring_spinner("mini-connect-ring", 28.0, dark, Some("Connecting to gitmanager.server…"))),
            );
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
