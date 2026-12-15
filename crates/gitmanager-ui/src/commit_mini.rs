//! VS Code-style Mini Commit Tool (`commit_mini`).
//!
//! Opens as a dedicated native Mini window (`840 × 560`) with a Source Control
//! sidebar (commit message box, Staged Changes, Changes, per-file `+`/`−` and
//! bulk Stage All / Unstage All) paired with a live color-coded unified diff pane.

use crate::icons::{apply_native_window_icon, render_ring_spinner};
use crate::main_view::element_key;
use crate::server::{GitManagerServer, WorkspaceHandle, WorkspaceStore};
use crash_helper::EnqueueTaskRequest;
use gitmanager_core::models::WorktreeChange;
use gpui_kit::component::{
	button::Button, h_flex, input::{Textarea, TextareaState}, scroll::ScrollableElement as _,
	v_flex, ActiveTheme as _, StyledExt as _,
};
use gpui_kit::{
	AppContext as _, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
	Styled as _, *,
};

/// Opens the Mini Commit Tool window for a repository.
pub fn open_commit_mini_window(
	repo_name: String,
	repo_path: String,
	branch: String,
	cx: &mut App,
) {
	let title = format!("GitManager Mini · Commit — {repo_name}");
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::centered(None, size(px(860.), px(560.)), cx)),
		window_min_size: Some(size(px(640.), px(420.))),
		titlebar: Some(TitlebarOptions {
			title: Some(title.into()),
			..Default::default()
		}),
		app_id: Some("gitmanager-mini-commit".into()),
		..Default::default()
	};
	gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| CommitMiniView::new(repo_name, repo_path, branch, window, cx));
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	})
	.detach_and_log_err(cx);
}

/// Interactive VS Code-style Source Control & Commit Mini window.
pub struct CommitMiniView {
	workspace: Entity<WorkspaceStore>,
	repo_name: String,
	repo_path: String,
	branch: String,
	changes: Vec<WorktreeChange>,
	index_tree: String,
	selected_path: Option<(String, bool)>, // (relative_path, staged)
	diff_text: String,
	diff_loading: bool,
	loading: bool,
	busy: bool,
	status: Option<String>,
	error: Option<String>,
	message_state: Entity<TextareaState>,
	_store_observer: Subscription,
}

impl CommitMiniView {
	pub fn new(
		repo_name: String,
		repo_path: String,
		branch: String,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> Self {
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
		let message_state = cx.new(|cx| {
			TextareaState::new(window, cx).placeholder("Commit message (summary on first line)…")
		});
		let mut view = Self {
			workspace,
			repo_name,
			repo_path,
			branch,
			changes: Vec::new(),
			index_tree: String::new(),
			selected_path: None,
			diff_text: String::new(),
			diff_loading: false,
			loading: true,
			busy: false,
			status: None,
			error: None,
			message_state,
			_store_observer: observer,
		};
		view.reload_changes(cx);
		view
	}

	fn reload_changes(&mut self, cx: &mut Context<Self>) {
		self.loading = true;
		self.error = None;
		let repo_path = self.repo_path.clone();
		cx.notify();

		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move { GitManagerServer::preview_repository_commit(repo_path) })
				.await;
			let _ = this.update(cx, |this, cx| {
				this.loading = false;
				match result {
					Ok(preview) => {
						this.changes = preview.changes;
						this.index_tree = preview.index_tree;
						this.error = None;
						// Auto-select first change if nothing is selected or selection disappeared
						let still_present = this.selected_path.as_ref().is_some_and(|(p, staged)| {
							this.changes.iter().any(|c| &c.path == p && c.staged == *staged)
						});
						if !still_present {
							if let Some(first) = this.changes.first() {
								let target = (first.path.clone(), first.staged);
								this.select_diff(target.0, target.1, cx);
							} else {
								this.selected_path = None;
								this.diff_text.clear();
							}
						}
					}
					Err(error) => {
						this.error = Some(error);
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn select_diff(&mut self, relative_path: String, staged: bool, cx: &mut Context<Self>) {
		self.selected_path = Some((relative_path.clone(), staged));
		self.diff_loading = true;
		self.diff_text.clear();
		let repo_path = self.repo_path.clone();
		cx.notify();

		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					GitManagerServer::read_repository_diff(repo_path, relative_path, staged)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.diff_loading = false;
				match result {
					Ok(diff) => this.diff_text = diff,
					Err(error) => this.diff_text = format!("Could not load diff: {error}"),
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn stage_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
		if paths.is_empty() || self.busy {
			return;
		}
		self.busy = true;
		self.error = None;
		let repo_path = self.repo_path.clone();
		cx.notify();

		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					GitManagerServer::stage_repository_paths(repo_path.clone(), paths)?;
					GitManagerServer::preview_repository_commit(repo_path)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match result {
					Ok(preview) => {
						this.changes = preview.changes;
						this.index_tree = preview.index_tree;
						this.status = Some("Staged changes.".to_string());
					}
					Err(error) => this.error = Some(error),
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn unstage_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
		if paths.is_empty() || self.busy {
			return;
		}
		self.busy = true;
		self.error = None;
		let repo_path = self.repo_path.clone();
		cx.notify();

		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					GitManagerServer::unstage_repository_paths(repo_path.clone(), paths)?;
					GitManagerServer::preview_repository_commit(repo_path)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match result {
					Ok(preview) => {
						this.changes = preview.changes;
						this.index_tree = preview.index_tree;
						this.status = Some("Unstaged changes.".to_string());
					}
					Err(error) => this.error = Some(error),
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn commit(&mut self, and_push: bool, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let message = self.message_state.read(cx).value().trim().to_string();
		if message.is_empty() {
			self.error = Some("Enter a commit message before committing.".to_string());
			cx.notify();
			return;
		}
		let has_staged = self.changes.iter().any(|c| c.staged);
		if !has_staged {
			self.error = Some("Stage at least one file before committing.".to_string());
			cx.notify();
			return;
		}
		self.busy = true;
		self.error = None;
		self.status = Some(if and_push {
			"Committing & pushing…".to_string()
		} else {
			"Creating commit…".to_string()
		});
		let repo_name = self.repo_name.clone();
		let repo_path = self.repo_path.clone();
		let expected_tree = self.index_tree.clone();
		let msg_state = self.message_state.clone();
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					let (oid, _) = GitManagerServer::create_repository_commit(
						repo_path.clone(),
						message.clone(),
						expected_tree,
					)?;
					let short_oid: String = oid.chars().take(8).collect();
					let _ = gitmanager_core::activity_log::record_activity(
						"commit",
						"completed",
						&repo_name,
						Some(repo_path.clone()),
						format!("Committed {short_oid} in {repo_name}"),
						message.lines().next().unwrap_or(&message).to_string(),
						Some(format!("Commit: {oid}\nPath: {repo_path}\nMessage:\n{message}")),
						None,
					);
					if and_push {
						let _ = GitManagerServer::enqueue_task(EnqueueTaskRequest {
							repo_name: repo_name.clone(),
							disk_path: repo_path.clone(),
							kind: "push".to_string(),
							title: Some(format!("Push {repo_name}")),
							clone_url: None,
							commit_message: None,
							branch: None,
							paths: None,
						});
					}
					let preview = GitManagerServer::preview_repository_commit(repo_path)?;
					Ok::<(String, gitmanager_core::models::RepositoryCommitPreview), String>((
						short_oid, preview,
					))
				})
				.await;

			let _ = this.update_in(cx, |this, window, cx| {
				this.busy = false;
				match result {
					Ok((short_oid, preview)) => {
						this.changes = preview.changes;
						this.index_tree = preview.index_tree;
						this.selected_path = None;
						this.diff_text.clear();
						this.status = Some(if and_push {
							format!("Committed {short_oid} and queued push.")
						} else {
							format!("Committed {short_oid}.")
						});
						msg_state.update(cx, |s, cx| s.set_value("", window, cx));
						this.workspace.update(cx, |store, cx| store.refresh(cx));
					}
					Err(error) => {
						this.error = Some(error);
					}
				}
				cx.notify();
			});
		})
		.detach();
	}
}

fn status_badge_color(code: &str, dark: bool) -> Hsla {
	match code.trim() {
		"A" | "?" | "??" => {
			if dark { rgb(0x3fb950).into() } else { rgb(0x1a7f37).into() }
		}
		"D" => {
			if dark { rgb(0xf85149).into() } else { rgb(0xcf222e).into() }
		}
		"M" | "R" => {
			if dark { rgb(0xd29922).into() } else { rgb(0x9a6700).into() }
		}
		_ => {
			if dark { rgb(0x8b949e).into() } else { rgb(0x57606a).into() }
		}
	}
}

impl Render for CommitMiniView {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let dark = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.map(|s| s.preferences.theme_mode == "dark")
			.unwrap_or(true);
		let border_color = cx.theme().border;
		let bg_color = cx.theme().background;
		let rail_bg = cx.theme().colors.group_box;
		let subtle_bg = cx.theme().secondary;
		let hover_bg = cx.theme().muted;
		let dim_color = cx.theme().muted_foreground;
		let fg_color = cx.theme().foreground;
		let accent: Hsla = if dark { rgb(0xf06d2f).into() } else { rgb(0xd9571d).into() };

		let staged: Vec<WorktreeChange> = self.changes.iter().filter(|c| c.staged).cloned().collect();
		let unstaged: Vec<WorktreeChange> = self
			.changes
			.iter()
			.filter(|c| !c.staged || !c.worktree_status.trim().is_empty())
			.cloned()
			.collect();

		let staged_paths: Vec<String> = staged.iter().map(|c| c.path.clone()).collect();
		let unstaged_paths: Vec<String> = unstaged.iter().map(|c| c.path.clone()).collect();
		let can_commit = !staged.is_empty() && !self.busy;

		// Left sidebar: Source Control
		let mut sidebar = v_flex()
			.w(px(310.))
			.h_full()
			.flex_shrink_0()
			.bg(rail_bg)
			.border_r_1()
			.border_color(border_color)
			.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.px_3()
					.py_2()
					.border_b_1()
					.border_color(border_color)
					.child(
						v_flex()
							.min_w_0()
							.flex_1()
							.child(div().text_xs().font_semibold().truncate().child(self.repo_name.clone()))
							.child(
								div()
									.text_xs()
									.text_color(dim_color)
									.truncate()
									.child(format!("Branch: {}", self.branch)),
							),
					)
					.child(
						Button::new("commit-mini-refresh")
							.label("Refresh")
							.on_click(cx.listener(|this, _, _, cx| this.reload_changes(cx))),
					),
			)
			.child(
				v_flex()
					.w_full()
					.p_2p5()
					.gap_2()
					.border_b_1()
					.border_color(border_color)
					.child(div().w_full().h(px(74.)).child(Textarea::new(&self.message_state).h_full().w_full()))
					.child(
						h_flex()
							.w_full()
							.items_center()
							.gap_1p5()
							.child(
								div()
									.id("commit-mini-submit")
									.flex_1()
									.cursor(if can_commit {
										CursorStyle::PointingHand
									} else {
										CursorStyle::Arrow
									})
									.py_1p5()
									.rounded(px(4.))
									.bg(if can_commit { accent } else { subtle_bg })
									.flex()
									.items_center()
									.justify_center()
									.text_xs()
									.font_semibold()
									.text_color(if can_commit {
										Hsla::from(rgb(0xffffff))
									} else {
										dim_color
									})
									.on_click(cx.listener(|this, _, window, cx| {
										this.commit(false, window, cx);
									}))
									.child(format!("Commit ({})", staged.len())),
							)
							.child(
								Button::new("commit-mini-push")
									.label("Commit & Push")
									.on_click(cx.listener(|this, _, window, cx| {
										this.commit(true, window, cx);
									})),
							),
					),
			);

		if let Some(err) = &self.error {
			sidebar = sidebar.child(
				div()
					.px_3()
					.py_1p5()
					.text_xs()
					.text_color(rgb(0xf85149))
					.child(err.clone()),
			);
		} else if let Some(msg) = &self.status {
			sidebar = sidebar.child(
				div()
					.px_3()
					.py_1p5()
					.text_xs()
					.text_color(dim_color)
					.child(msg.clone()),
			);
		}

		let mut file_lists = v_flex().w_full().flex_1().min_h_0().overflow_y_scrollbar().p_2().gap_2();

		if self.loading {
			file_lists = file_lists.child(
				div()
					.py_6()
					.flex()
					.items_center()
					.justify_center()
					.child(render_ring_spinner("commit-mini-spin", 22.0, dark, Some("Loading changes…"))),
			);
		} else if self.changes.is_empty() {
			file_lists = file_lists.child(
				div()
					.p_3()
					.text_xs()
					.text_color(dim_color)
					.child("Working tree is clean — nothing to commit."),
			);
		} else {
			// Staged Changes group
			let mut staged_section = v_flex().w_full().gap_0p5().child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.px_1p5()
					.py_1()
					.child(
						div()
							.text_xs()
							.font_semibold()
							.text_color(dim_color)
							.child(format!("Staged Changes ({})", staged.len())),
					)
					.child(
						div()
							.id("commit-unstage-all")
							.cursor_pointer()
							.px_1p5()
							.py_0p5()
							.rounded(px(3.))
							.text_xs()
							.text_color(dim_color)
							.hover(move |s| s.bg(hover_bg).text_color(fg_color))
							.on_click(cx.listener(move |this, _, _, cx| {
								this.unstage_paths(staged_paths.clone(), cx);
							}))
							.child("− All"),
					),
			);

			for item in &staged {
				let key = element_key(&format!("s:{}", item.path));
				let sel_path = item.path.clone();
				let unstage_path = item.path.clone();
				let is_sel = self
					.selected_path
					.as_ref()
					.is_some_and(|(p, s)| p == &item.path && *s);
				let badge = if item.index_status.trim().is_empty() {
					"M".to_string()
				} else {
					item.index_status.trim().to_string()
				};
				staged_section = staged_section.child(
					h_flex()
						.id(("commit-staged-row", key))
						.w_full()
						.cursor_pointer()
						.items_center()
						.justify_between()
						.gap_1p5()
						.px_2()
						.py_1()
						.rounded(px(4.))
						.bg(if is_sel { hover_bg } else { Hsla::transparent_black() })
						.hover(move |s| s.bg(hover_bg))
						.on_click(cx.listener(move |this, _, _, cx| {
							this.select_diff(sel_path.clone(), true, cx);
						}))
						.child(
							h_flex()
								.min_w_0()
								.flex_1()
								.items_center()
								.gap_1p5()
								.child(
									div()
										.w(px(14.))
										.text_xs()
										.font_bold()
										.text_color(status_badge_color(&badge, dark))
										.child(badge),
								)
								.child(div().min_w_0().flex_1().text_xs().truncate().child(item.path.clone())),
						)
						.child(
							div()
								.id(("commit-unstage-one", key))
								.cursor_pointer()
								.px_1p5()
								.rounded(px(3.))
								.text_xs()
								.text_color(dim_color)
								.hover(move |s| s.bg(subtle_bg).text_color(fg_color))
								.on_click(cx.listener(move |this, _, _, cx| {
									this.unstage_paths(vec![unstage_path.clone()], cx);
								}))
								.child("−"),
						),
				);
			}
			file_lists = file_lists.child(staged_section);

			// Unstaged / Working Tree Changes group
			let mut changes_section = v_flex().w_full().gap_0p5().child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.px_1p5()
					.py_1()
					.child(
						div()
							.text_xs()
							.font_semibold()
							.text_color(dim_color)
							.child(format!("Changes ({})", unstaged.len())),
					)
					.child(
						div()
							.id("commit-stage-all")
							.cursor_pointer()
							.px_1p5()
							.py_0p5()
							.rounded(px(3.))
							.text_xs()
							.text_color(dim_color)
							.hover(move |s| s.bg(hover_bg).text_color(fg_color))
							.on_click(cx.listener(move |this, _, _, cx| {
								this.stage_paths(unstaged_paths.clone(), cx);
							}))
							.child("+ All"),
					),
			);

			for item in &unstaged {
				let key = element_key(&format!("u:{}", item.path));
				let sel_path = item.path.clone();
				let stage_path = item.path.clone();
				let is_sel = self
					.selected_path
					.as_ref()
					.is_some_and(|(p, s)| p == &item.path && !*s);
				let badge = if item.worktree_status.trim().is_empty() {
					"M".to_string()
				} else {
					item.worktree_status.trim().to_string()
				};
				changes_section = changes_section.child(
					h_flex()
						.id(("commit-unstaged-row", key))
						.w_full()
						.cursor_pointer()
						.items_center()
						.justify_between()
						.gap_1p5()
						.px_2()
						.py_1()
						.rounded(px(4.))
						.bg(if is_sel { hover_bg } else { Hsla::transparent_black() })
						.hover(move |s| s.bg(hover_bg))
						.on_click(cx.listener(move |this, _, _, cx| {
							this.select_diff(sel_path.clone(), false, cx);
						}))
						.child(
							h_flex()
								.min_w_0()
								.flex_1()
								.items_center()
								.gap_1p5()
								.child(
									div()
										.w(px(14.))
										.text_xs()
										.font_bold()
										.text_color(status_badge_color(&badge, dark))
										.child(badge),
								)
								.child(div().min_w_0().flex_1().text_xs().truncate().child(item.path.clone())),
						)
						.child(
							div()
								.id(("commit-stage-one", key))
								.cursor_pointer()
								.px_1p5()
								.rounded(px(3.))
								.text_xs()
								.text_color(dim_color)
								.hover(move |s| s.bg(subtle_bg).text_color(fg_color))
								.on_click(cx.listener(move |this, _, _, cx| {
									this.stage_paths(vec![stage_path.clone()], cx);
								}))
								.child("+"),
						),
				);
			}
			file_lists = file_lists.child(changes_section);
		}

		sidebar = sidebar.child(file_lists);

		// Right pane: Color-coded Unified Diff Viewer
		let diff_header_title = match &self.selected_path {
			Some((path, staged)) => format!(
				"{path}  ·  {}",
				if *staged { "Staged Diff" } else { "Working Tree Diff" }
			),
			None => "Select a changed file to inspect its diff".to_string(),
		};

		let add_bg: Hsla = if dark { rgba(0x2ea04324).into() } else { rgba(0x2da44e1e).into() };
		let del_bg: Hsla = if dark { rgba(0xf8514924).into() } else { rgba(0xcf222e1c).into() };
		let add_fg: Hsla = if dark { rgb(0x56d364).into() } else { rgb(0x116329).into() };
		let del_fg: Hsla = if dark { rgb(0xff7b72).into() } else { rgb(0x82071e).into() };
		let hunk_fg: Hsla = if dark { rgb(0x79c0ff).into() } else { rgb(0x0550ae).into() };

		let diff_body: AnyElement = if self.diff_loading {
			div()
				.flex_1()
				.w_full()
				.flex()
				.items_center()
				.justify_center()
				.child(render_ring_spinner("commit-diff-spin", 24.0, dark, Some("Loading diff…")))
				.into_any_element()
		} else if self.diff_text.trim().is_empty() {
			div()
				.flex_1()
				.w_full()
				.p_4()
				.text_xs()
				.text_color(dim_color)
				.child(if self.selected_path.is_some() {
					"No text diff available for this file (untracked or binary)."
				} else {
					"Click any staged or modified file on the left to inspect its diff."
				})
				.into_any_element()
		} else {
			let mut lines = v_flex().w_full().py_2().text_xs();
			for line in self.diff_text.lines().take(1500) {
				let (line_bg, line_fg) = if line.starts_with("+++") || line.starts_with("---") {
					(Hsla::transparent_black(), dim_color)
				} else if line.starts_with('+') {
					(add_bg, add_fg)
				} else if line.starts_with('-') {
					(del_bg, del_fg)
				} else if line.starts_with("@@") {
					(Hsla::transparent_black(), hunk_fg)
				} else {
					(Hsla::transparent_black(), fg_color)
				};
				lines = lines.child(
					div()
						.w_full()
						.px_3()
						.py(px(1.))
						.bg(line_bg)
						.text_color(line_fg)
						.child(if line.is_empty() { " ".to_string() } else { line.to_string() }),
				);
			}
			div()
				.flex_1()
				.w_full()
				.min_h_0()
				.overflow_y_scrollbar()
				.bg(bg_color)
				.child(lines)
				.into_any_element()
		};

		let right_pane = v_flex()
			.flex_1()
			.min_w_0()
			.h_full()
			.bg(bg_color)
			.child(
				h_flex()
					.w_full()
					.items_center()
					.px_3()
					.py_2()
					.bg(rail_bg)
					.border_b_1()
					.border_color(border_color)
					.text_xs()
					.font_medium()
					.text_color(dim_color)
					.child(diff_header_title),
			)
			.child(diff_body);

		h_flex()
			.size_full()
			.bg(bg_color)
			.text_color(fg_color)
			.child(sidebar)
			.child(right_pane)
	}
}
