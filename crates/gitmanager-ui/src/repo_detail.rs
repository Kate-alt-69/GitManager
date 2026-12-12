//! Repository Detailed View footprint for GPUI, powered by the unified `repo` IPC lane.
//!
//! Includes:
//! - Top header bar with `← Repositories`, `<user> / <repo-name>`, clickable `CI <bubble>`,
//!   active branch label, and an **Actions** dropdown listing all repository actions.
//! - Clean underline tabs (no pills): **Overview**, **Files & Viewer**, and **Settings**.

use crate::icons::{
	ci_results_url, display_path, open_external_url, render_ci_bubble, render_dots_vertical_icon,
	render_file_icon, render_folder_icon, render_provider_icon, render_repo_icon,
	render_ring_spinner, RepoProvider,
};
use crate::main_view::{element_key, MainView};
use crate::repo_cards::{default_branch_name, derive_ci_state, display_owner, short_sha_8};
use crate::server::WorkspaceStore;
use gitmanager_core::models::GitRepositoryInfo;
use gpui_kit::component::{
	button::Button, h_flex, input::Input, switch::Switch, v_flex, ActiveTheme as _, StyledExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
	InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, *,
};

/// Active tab inside the Repository Detailed View.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailTab {
	Overview,
	Files,
	Settings,
}

/// Sub-tab inside the Repository Settings panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoSettingsTab {
	GitManager,
	LocalGit,
	Remote,
}

impl RepoSettingsTab {
	fn label(self) -> &'static str {
		match self {
			Self::GitManager => "GitManager",
			Self::LocalGit => "Local Git",
			Self::Remote => "Remote",
		}
	}
}

/// Renders the full Repository Detailed View for the selected repository.
pub fn render_repository_detail_view(
	view: &mut MainView,
	repo: &GitRepositoryInfo,
	store: &WorkspaceStore,
	cx: &mut Context<MainView>,
) -> Div {
	let dark = view.theme_dark;
	let border_color = cx.theme().border;
	let surface_bg = cx.theme().colors.group_box;
	let subtle_bg = cx.theme().muted;
	let accent_color: Hsla = if dark {
		rgb(0xf06d2f).into()
	} else {
		rgb(0xd9571d).into()
	};
	let dim_color = cx.theme().muted_foreground;

	let owner = display_owner(repo);
	let provider = RepoProvider::from_repo(repo);
	let tasks = store.snapshot.as_ref().map(|snapshot| &snapshot.tasks);
	let ci_state = derive_ci_state(repo, tasks);
	let ci_url = ci_results_url(repo);

	let ci_button = div()
		.id("detail-ci-btn")
		.cursor_pointer()
		.px(px(6.))
		.py(px(3.))
		.rounded(px(3.))
		.hover(move |s| s.bg(subtle_bg))
		.on_click(cx.listener(move |this, _, _, cx| {
			if let Some(url) = &ci_url {
				match open_external_url(url) {
					Ok(()) => this.repo_operation_status = Some(format!("Opened CI results: {url}")),
					Err(error) => this.repo_operation_status = Some(error),
				}
				cx.notify();
			} else {
				this.detail_tab = DetailTab::Overview;
				cx.notify();
			}
		}))
		.child(render_ci_bubble(ci_state, dark));

	let latest_sha = repo.commits.first().map(short_sha_8);
	let mut meta_parts = vec![repo.current_branch.clone()];
	if repo.dirty_files_count > 0 {
		meta_parts.push(format!("{} modified", repo.dirty_files_count));
	}
	if let Some(sha) = latest_sha {
		meta_parts.push(sha);
	}
	meta_parts.push(display_path(&repo.path));

	let mut actions_trigger = div().relative().child(
		Button::new("detail-actions-toggle")
			.label("Actions ▾")
			.on_click(cx.listener(|this, _, _, cx| {
				this.detail_actions_open = !this.detail_actions_open;
				this.open_file_menu_path = None;
				cx.notify();
			})),
	);

	if view.detail_actions_open {
		let repo_name = repo.name.clone();
		let repo_path = repo.path.clone();
		let menu_item = |id: &'static str, label: &'static str, on_click: Box<dyn Fn(&mut MainView, &ClickEvent, &mut Window, &mut Context<MainView>)>| {
			div()
				.id(id)
				.cursor_pointer()
				.w_full()
				.px_3()
				.py(px(6.))
				.text_xs()
				.text_color(cx.theme().foreground)
				.hover(move |s| s.bg(subtle_bg))
				.on_click(cx.listener(move |this, ev, win, cx| on_click(this, ev, win, cx)))
				.child(label)
		};

		let mut menu = v_flex()
			.w(px(200.))
			.py_1()
			.bg(surface_bg)
			.border_1()
			.border_color(border_color)
			.rounded(px(6.))
			.shadow_lg();

		if repo.has_remote {
			let fetch_name = repo_name.clone();
			let fetch_path = repo_path.clone();
			let pull_name = repo_name.clone();
			let pull_path = repo_path.clone();
			let push_name = repo_name.clone();
			let push_path = repo_path.clone();
			menu = menu
				.child(menu_item(
					"act-fetch",
					"Fetch Remote",
					Box::new(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.enqueue_repo_task(fetch_name.clone(), fetch_path.clone(), "fetch", format!("Fetch {fetch_name}"), cx);
					}),
				))
				.child(menu_item(
					"act-pull",
					"Pull Upstream",
					Box::new(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.enqueue_repo_task(pull_name.clone(), pull_path.clone(), "pull", format!("Pull {pull_name}"), cx);
					}),
				))
				.child(menu_item(
					"act-push",
					"Push Branch",
					Box::new(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.enqueue_repo_task(push_name.clone(), push_path.clone(), "push", format!("Push {push_name}"), cx);
					}),
				))
				.child(div().w_full().my_1().border_t_1().border_color(border_color));
		}

		let mini_path = repo_path.clone();
		menu = menu
			.child(menu_item(
				"act-mini-props",
				"Open Mini Properties",
				Box::new(move |this, _, _, cx| {
					this.detail_actions_open = false;
					this.open_mini_for_repository(mini_path.clone(), cx);
				}),
			))
			.child(menu_item(
				"act-reindex",
				"Re-index Workspace",
				Box::new(|this, _, _, cx| {
					this.detail_actions_open = false;
					this.request_scan(cx);
				}),
			));

		actions_trigger = actions_trigger.child(
			deferred(div().absolute().top(px(34.)).right_0().child(menu)).with_priority(40),
		);
	}

	let mut right_controls = h_flex().items_center().gap_1p5();
	if repo.has_remote {
		let quick_pull_name = repo.name.clone();
		let quick_pull_path = repo.path.clone();
		right_controls = right_controls.child(
			Button::new("detail-quick-pull")
				.label("Pull")
				.on_click(cx.listener(move |this, _, _, cx| {
					this.enqueue_repo_task(
						quick_pull_name.clone(),
						quick_pull_path.clone(),
						"pull",
						format!("Pull {quick_pull_name}"),
						cx,
					);
				})),
		);
	}
	right_controls = right_controls
		.child(
			Button::new("detail-quick-mini")
				.label("Mini")
				.on_click(cx.listener({
					let mini_path = repo.path.clone();
					move |this, _, _, cx| {
						this.open_mini_for_repository(mini_path.clone(), cx);
					}
				})),
		)
		.child(
			Button::new("detail-refresh-ipc")
				.label(if view.detail_loading {
					"Refreshing…"
				} else {
					"Refresh"
				})
				.on_click(cx.listener({
					let repo_path = repo.path.clone();
					move |this, _, _, cx| {
						this.load_repository_detail_ipc(repo_path.clone(), cx);
					}
				})),
		)
		.child(actions_trigger)
		.child(view.render_alerts_button(store, cx));

	let header = h_flex()
		.w_full()
		.flex_wrap()
		.items_center()
		.justify_between()
		.gap_3()
		.pb_3()
		.border_b_1()
		.border_color(border_color)
		.child(
			h_flex()
				.min_w_0()
				.flex_1()
				.items_center()
				.gap_3()
				.child(
					Button::new("detail-back")
						.label("← Repositories")
						.on_click(cx.listener(|this, _, _, cx| {
							this.close_repository_detail(cx);
						})),
				)
				.child(
					v_flex()
						.min_w_0()
						.flex_1()
						.gap(px(2.))
						.child(
							h_flex()
								.items_center()
								.gap_2()
								.child(render_repo_icon(dark))
								.child(
									h_flex()
										.items_baseline()
										.gap(px(4.))
										.text_base()
										.font_semibold()
										.child(owner.clone())
										.child(div().text_color(dim_color).font_normal().child("/"))
										.child(repo.name.clone()),
								)
								.child(render_provider_icon(provider, dark))
								.child(ci_button),
						)
						.child(
							div()
								.min_w_0()
								.truncate()
								.text_xs()
								.text_color(dim_color)
								.child(meta_parts.join(" · ")),
						),
				),
		)
		.child(right_controls);

	let mut root = v_flex().w_full().gap_3().child(header);

	// Clean underline tabs (NO pills)
	let tabs = h_flex()
		.w_full()
		.items_center()
		.gap_5()
		.border_b_1()
		.border_color(border_color)
		.child(render_tab_button(
			"tab-overview",
			"Overview",
			DetailTab::Overview,
			view.detail_tab,
			accent_color,
			cx,
		))
		.child(render_tab_button(
			"tab-files",
			"Files",
			DetailTab::Files,
			view.detail_tab,
			accent_color,
			cx,
		))
		.child(render_tab_button(
			"tab-settings",
			"Settings",
			DetailTab::Settings,
			view.detail_tab,
			accent_color,
			cx,
		));

	root = root.child(tabs);

	if let Some(status) = &view.repo_operation_status {
		root = root.child(
			div()
				.text_xs()
				.text_color(cx.theme().muted_foreground)
				.child(status.clone()),
		);
	}

	let tab_content = match view.detail_tab {
		DetailTab::Overview => render_overview_panel(view, repo, dark, border_color, surface_bg, subtle_bg, accent_color, dim_color, cx),
		DetailTab::Files => render_files_panel(view, repo, dark, border_color, surface_bg, subtle_bg, accent_color, dim_color, cx),
		DetailTab::Settings => render_settings_panel(view, repo, border_color, surface_bg, subtle_bg, accent_color, dim_color, cx),
	};

	root.child(tab_content)
}

fn render_tab_button(
	id: &'static str,
	label: &'static str,
	tab: DetailTab,
	active: DetailTab,
	accent: Hsla,
	cx: &mut Context<MainView>,
) -> Stateful<Div> {
	let is_active = tab == active;
	let mut btn = div()
		.id(id)
		.cursor_pointer()
		.pb_2()
		.text_sm()
		.border_b_2()
		.on_click(cx.listener(move |this, _, _, cx| {
			this.detail_tab = tab;
			cx.notify();
		}))
		.child(label);

	if is_active {
		btn = btn
			.font_semibold()
			.text_color(cx.theme().foreground)
			.border_color(accent);
	} else {
		btn = btn
			.text_color(cx.theme().muted_foreground)
			.border_color(transparent_black());
	}
	btn
}

#[allow(clippy::too_many_arguments)]
fn render_overview_panel(
	view: &MainView,
	repo: &GitRepositoryInfo,
	_dark: bool,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	accent_color: Hsla,
	dim_color: Hsla,
	cx: &mut Context<MainView>,
) -> Div {
	let ipc = view.detail_ipc.as_ref();
	let commits = ipc
		.and_then(|res| res.commits.as_ref().map(|page| page.commits.as_slice()))
		.unwrap_or(repo.commits.as_slice());
	let authors = ipc
		.and_then(|res| res.authors.as_deref())
		.unwrap_or(&[]);
	let prs = ipc
		.and_then(|res| res.pull_requests.as_deref())
		.unwrap_or(&[]);
	let changes_count = ipc
		.and_then(|res| res.changes.as_ref().map(Vec::len))
		.unwrap_or(repo.dirty_files_count);

	let summary_strip = h_flex()
		.w_full()
		.gap_3()
		.child(summary_cell(
			"Branch / Default",
			format!("{} / {}", repo.current_branch, default_branch_name(repo)),
			border_color,
			surface_bg,
			dim_color,
		))
		.child(summary_cell(
			"Worktree",
			if changes_count > 0 {
				format!("{changes_count} modified")
			} else {
				"Clean".to_string()
			},
			border_color,
			surface_bg,
			dim_color,
		))
		.child(summary_cell(
			"Open PRs",
			prs.len().to_string(),
			border_color,
			surface_bg,
			dim_color,
		))
		.child(summary_cell(
			"Authors",
			authors.len().to_string(),
			border_color,
			surface_bg,
			dim_color,
		));

	let mut commits_box = section_box("Recent Commits", "repo IPC · commits", border_color, surface_bg, subtle_bg, dim_color);
	if commits.is_empty() {
		commits_box = commits_box.child(empty_row("No commits available yet.", dim_color));
	} else {
		for commit in commits.iter().take(12) {
			let commit_oid = commit.oid.clone();
			let commit_repo_path = repo.path.clone();
			let commit_key = element_key(&commit.oid);
			commits_box = commits_box.child(
				h_flex()
					.id(("overview-commit-row", commit_key))
					.cursor_pointer()
					.w_full()
					.items_center()
					.justify_between()
					.gap_2()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.hover(move |s| s.bg(subtle_bg))
					.on_click(cx.listener(move |this, _, _, cx| {
						this.open_commit_detail(commit_repo_path.clone(), commit_oid.clone(), cx);
					}))
					.child(
						v_flex()
							.min_w_0()
							.flex_1()
							.child(
								h_flex()
									.gap(px(6.))
									.text_xs()
									.child(div().font_semibold().text_color(accent_color).child(short_sha_8(commit)))
									.child(commit.summary.clone()),
							)
							.child(
								div()
									.text_xs()
									.text_color(dim_color)
									.child(format!("{} · {}", commit.author_name, commit.date_iso)),
							),
					),
			);
		}
	}

	let mut prs_box = section_box("Pull Requests", "gh pr list", border_color, surface_bg, subtle_bg, dim_color);
	if prs.is_empty() {
		let msg = ipc
			.and_then(|res| res.section_errors.get("pull_requests"))
			.cloned()
			.unwrap_or_else(|| "No pull requests loaded.".to_string());
		prs_box = prs_box.child(empty_row(&msg, dim_color));
	} else {
		for pr in prs.iter().take(10) {
			prs_box = prs_box.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.gap_2()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(
						v_flex()
							.min_w_0()
							.flex_1()
							.child(div().text_xs().child(format!("#{} {}", pr.number, pr.title)))
							.child(
								div()
									.text_xs()
									.text_color(dim_color)
									.child(format!("{} → {} · {}", pr.head_branch, pr.base_branch, pr.author)),
							),
					)
					.child(div().text_xs().text_color(dim_color).child(pr.state.clone())),
			);
		}
	}

	let mut authors_box = section_box("Authors", "repo IPC · authors", border_color, surface_bg, subtle_bg, dim_color);
	if authors.is_empty() {
		authors_box = authors_box.child(empty_row("Author stats load with repo IPC.", dim_color));
	} else {
		for author in authors.iter().take(12) {
			authors_box = authors_box.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(
						v_flex()
							.child(div().text_xs().child(author.name.clone()))
							.child(div().text_xs().text_color(dim_color).child(author.email.clone())),
					)
					.child(
						div()
							.text_xs()
							.text_color(cx.theme().muted_foreground)
							.child(format!("{} commits", author.commit_count)),
					),
			);
		}
	}

	v_flex()
		.w_full()
		.gap_3()
		.child(summary_strip)
		.child(
			h_flex()
				.w_full()
				.items_start()
				.gap_3()
				.child(v_flex().flex_1().min_w_0().gap_3().child(commits_box).child(prs_box))
				.child(v_flex().w(px(320.)).gap_3().child(authors_box)),
		)
}

fn format_entry_size(bytes: u64) -> String {
	const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
	let mut val = bytes as f64;
	let mut unit = 0usize;
	while val >= 1024.0 && unit < UNITS.len() - 1 {
		val /= 1024.0;
		unit += 1;
	}
	if unit == 0 {
		format!("{bytes} B")
	} else {
		format!("{val:.1} {}", UNITS[unit])
	}
}

fn entry_type_label(name: &str, is_dir: bool) -> String {
	if is_dir {
		return "Folder".to_string();
	}
	match name.rsplit_once('.') {
		Some((_, ext)) if !ext.is_empty() && ext.len() <= 8 => ext.to_ascii_uppercase(),
		_ => "File".to_string(),
	}
}

#[allow(clippy::too_many_arguments)]
fn render_files_panel(
	view: &MainView,
	repo: &GitRepositoryInfo,
	dark: bool,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	accent_color: Hsla,
	dim_color: Hsla,
	cx: &mut Context<MainView>,
) -> Div {
	let row_hover = cx.theme().muted;
	let row_selected: Hsla = if dark { rgba(0xf06d2f1e).into() } else { rgba(0xd9571d18).into() };

	let repo_path_local = repo.path.clone();
	let repo_path_remote = repo.path.clone();
	let repo_path_up = repo.path.clone();
	let repo_path_root = repo.path.clone();

	// Clickable breadcrumb bar
	let mut breadcrumbs = h_flex()
		.items_center()
		.gap_1()
		.text_xs()
		.child(
			div()
				.id("files-crumb-root")
				.cursor_pointer()
				.font_semibold()
				.text_color(cx.theme().foreground)
				.hover(move |s| s.text_color(accent_color))
				.on_click(cx.listener(move |this, _, _, cx| {
					this.selected_file_paths.clear();
					this.open_file_menu_path = None;
					this.load_repository_files(repo_path_root.clone(), String::new(), this.browser_remote, cx);
				}))
				.child(repo.name.clone()),
		);

	if !view.browser_path.is_empty() {
		let mut accum = String::new();
		for (idx, segment) in view.browser_path.split('/').filter(|s| !s.is_empty()).enumerate() {
			if !accum.is_empty() {
				accum.push('/');
			}
			accum.push_str(segment);
			let target_dir = accum.clone();
			let repo_path_seg = repo.path.clone();
			breadcrumbs = breadcrumbs
				.child(div().text_color(dim_color).child("/"))
				.child(
					div()
						.id(("files-crumb-seg", idx as u64))
						.cursor_pointer()
						.text_color(cx.theme().foreground)
						.hover(move |s| s.text_color(accent_color))
						.on_click(cx.listener(move |this, _, _, cx| {
							this.selected_file_paths.clear();
							this.open_file_menu_path = None;
							this.load_repository_files(repo_path_seg.clone(), target_dir.clone(), this.browser_remote, cx);
						}))
						.child(segment.to_string()),
				);
		}
	}

	let toolbar = h_flex()
		.w_full()
		.items_center()
		.justify_between()
		.gap_2()
		.child(
			h_flex()
				.items_center()
				.gap_2()
				.child(breadcrumbs)
				.when(!view.browser_path.is_empty(), |row| {
					let parent = view
						.browser_path
						.rsplit_once('/')
						.map(|(left, _)| left.to_string())
						.unwrap_or_default();
					row.child(
						Button::new("files-up-dir")
							.label(".. Up")
							.on_click(cx.listener(move |this, _, _, cx| {
								this.selected_file_paths.clear();
								this.open_file_menu_path = None;
								this.load_repository_files(
									repo_path_up.clone(),
									parent.clone(),
									this.browser_remote,
									cx,
								);
							})),
					)
				}),
		)
		.child(
			h_flex()
				.items_center()
				.gap_1()
				.child(
					Button::new("files-source-local")
						.label(if !view.browser_remote { "• Local" } else { "Local" })
						.on_click(cx.listener(move |this, _, _, cx| {
							this.selected_file_paths.clear();
							this.open_file_menu_path = None;
							this.load_repository_files(
								repo_path_local.clone(),
								this.browser_path.clone(),
								false,
								cx,
							);
						})),
				)
				.when(repo.has_remote, |row| {
					row.child(
						Button::new("files-source-remote")
							.label(if view.browser_remote { "• Remote" } else { "Remote" })
							.on_click(cx.listener(move |this, _, _, cx| {
								this.selected_file_paths.clear();
								this.open_file_menu_path = None;
								this.load_repository_files(
									repo_path_remote.clone(),
									this.browser_path.clone(),
									true,
									cx,
								);
							})),
					)
				}),
		);

	let mut wrapper = v_flex().w_full().flex_1().gap_2p5().child(toolbar);

	// Selection action bar when 1+ items are selected
	let selected_count = view.selected_file_paths.len();
	if selected_count > 0 {
		let primary_selected = view
			.browser_entries
			.iter()
			.find(|entry| view.selected_file_paths.contains(&entry.path))
			.cloned();
		let mut sel_bar = h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.px_3()
			.py_1p5()
			.bg(row_selected)
			.border_1()
			.border_color(accent_color)
			.rounded(px(4.))
			.child(
				div()
					.text_xs()
					.font_semibold()
					.child(format!("{selected_count} selected")),
			);

		let mut sel_actions = h_flex().items_center().gap_1p5();
		if let Some(item) = primary_selected {
			let repo_p1 = repo.path.clone();
			let repo_p2 = repo.path.clone();
			let repo_p3 = repo.path.clone();
			let item_path1 = item.path.clone();
			let item_path2 = item.path.clone();
			let item_path3 = item.path.clone();
			if !item.is_dir {
				sel_actions = sel_actions
					.child(
						Button::new("files-sel-view")
							.label("Open in Mini")
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_file_in_mini(repo_p1.clone(), item_path1.clone(), this.browser_remote, false, cx);
							})),
					)
					.when(!view.browser_remote, |el| {
						el.child(
							Button::new("files-sel-edit")
								.label("Edit in Mini")
								.on_click(cx.listener(move |this, _, _, cx| {
									this.open_file_in_mini(repo_p2.clone(), item_path2.clone(), false, true, cx);
								})),
						)
					});
			}
			sel_actions = sel_actions.child(
				Button::new("files-sel-props")
					.label("View Properties")
					.on_click(cx.listener(move |this, _, _, cx| {
						this.open_item_properties(repo_p3.clone(), item_path3.clone(), cx);
					})),
			);
		}
		sel_actions = sel_actions.child(
			Button::new("files-sel-clear")
				.label("Clear")
				.on_click(cx.listener(|this, _, _, cx| {
					this.selected_file_paths.clear();
					cx.notify();
				})),
		);
		sel_bar = sel_bar.child(sel_actions);
		wrapper = wrapper.child(sel_bar);
	}

	// Full-width Explorer table header
	let all_selected = !view.browser_entries.is_empty()
		&& view
			.browser_entries
			.iter()
			.all(|e| view.selected_file_paths.contains(&e.path));
	let all_paths: Vec<String> = view.browser_entries.iter().map(|e| e.path.clone()).collect();

	let table_header = h_flex()
		.w_full()
		.items_center()
		.gap_3()
		.px_2()
		.py_2()
		.border_y_1()
		.border_color(border_color)
		.text_xs()
		.font_semibold()
		.text_color(dim_color)
		.child(
			div()
				.id("files-select-all")
				.cursor_pointer()
				.w(px(15.))
				.h(px(15.))
				.rounded(px(3.))
				.border_1()
				.border_color(if all_selected { accent_color } else { border_color })
				.bg(if all_selected { accent_color } else { transparent_black() })
				.flex()
				.items_center()
				.justify_center()
				.text_color(rgb(0xffffff))
				.on_click(cx.listener(move |this, _, _, cx| {
					if all_selected {
						this.selected_file_paths.clear();
					} else {
						this.selected_file_paths = all_paths.iter().cloned().collect();
					}
					cx.notify();
				}))
				.child(if all_selected { "✓" } else { "" }),
		)
		.child(div().flex_1().min_w_0().child("Name"))
		.child(div().w(px(90.)).child("Type"))
		.child(div().w(px(88.)).text_right().child("Size"))
		.child(div().w(px(28.)));

	let mut rows = v_flex().w_full();

	if view.browser_loading {
		rows = rows.child(
			div()
				.w_full()
				.py_12()
				.flex()
				.items_center()
				.justify_center()
				.child(render_ring_spinner("files-loading-ring", 30.0, dark, Some("Loading directory…"))),
		);
	} else if let Some(error) = &view.browser_error {
		rows = rows.child(empty_row(error, dim_color));
	} else if view.browser_entries.is_empty() {
		rows = rows.child(empty_row("Directory is empty.", dim_color));
	} else {
		for entry in &view.browser_entries {
			let entry_path = entry.path.clone();
			let is_dir = entry.is_dir;
			let is_selected = view.selected_file_paths.contains(&entry.path);
			let menu_open = view.open_file_menu_path.as_deref() == Some(entry.path.as_str());
			let key = element_key(&entry.path);

			let toggle_path = entry_path.clone();
			let open_path = entry_path.clone();
			let open_repo = repo.path.clone();
			let menu_path = entry_path.clone();

			let mut dots_cell = div()
				.relative()
				.child(
					div()
						.id(("file-menu-btn", key))
						.cursor_pointer()
						.w(px(28.))
						.h(px(22.))
						.rounded(px(3.))
						.flex()
						.items_center()
						.justify_center()
						.hover(move |s| s.bg(subtle_bg))
						.on_click(cx.listener(move |this, _, _, cx| {
							this.detail_actions_open = false;
							if this.open_file_menu_path.as_deref() == Some(menu_path.as_str()) {
								this.open_file_menu_path = None;
							} else {
								this.open_file_menu_path = Some(menu_path.clone());
							}
							cx.notify();
						}))
						.child(render_dots_vertical_icon(dark)),
				);

			if menu_open {
				let p_props = entry_path.clone();
				let r_props = repo.path.clone();
				let p_view = entry_path.clone();
				let r_view = repo.path.clone();
				let p_edit = entry_path.clone();
				let r_edit = repo.path.clone();
				let p_dir = entry_path.clone();
				let r_dir = repo.path.clone();

				let mut popover = v_flex()
					.w(px(164.))
					.py_1()
					.bg(surface_bg)
					.border_1()
					.border_color(border_color)
					.rounded(px(6.))
					.shadow_lg();

				if is_dir {
					popover = popover.child(
						div()
							.id(("file-menu-open-dir", key))
							.cursor_pointer()
							.px_3()
							.py(px(6.))
							.text_xs()
							.hover(move |s| s.bg(subtle_bg))
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_file_menu_path = None;
								this.selected_file_paths.clear();
								this.load_repository_files(r_dir.clone(), p_dir.clone(), this.browser_remote, cx);
							}))
							.child("Open Folder"),
					);
				} else {
					popover = popover
						.child(
							div()
								.id(("file-menu-view-mini", key))
								.cursor_pointer()
								.px_3()
								.py(px(6.))
								.text_xs()
								.hover(move |s| s.bg(subtle_bg))
								.on_click(cx.listener(move |this, _, _, cx| {
									this.open_file_menu_path = None;
									this.open_file_in_mini(r_view.clone(), p_view.clone(), this.browser_remote, false, cx);
								}))
								.child("View in Mini"),
						)
						.when(!view.browser_remote, |el| {
							el.child(
								div()
									.id(("file-menu-edit-mini", key))
									.cursor_pointer()
									.px_3()
									.py(px(6.))
									.text_xs()
									.hover(move |s| s.bg(subtle_bg))
									.on_click(cx.listener(move |this, _, _, cx| {
										this.open_file_menu_path = None;
										this.open_file_in_mini(r_edit.clone(), p_edit.clone(), false, true, cx);
									}))
									.child("Edit in Mini"),
							)
						});
				}

				popover = popover
					.child(div().w_full().my_1().border_t_1().border_color(border_color))
					.child(
						div()
							.id(("file-menu-props", key))
							.cursor_pointer()
							.px_3()
							.py(px(6.))
							.text_xs()
							.hover(move |s| s.bg(subtle_bg))
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_file_menu_path = None;
								this.open_item_properties(r_props.clone(), p_props.clone(), cx);
							}))
							.child("View Properties"),
					);

				dots_cell = dots_cell.child(
					deferred(div().absolute().top(px(24.)).right_0().child(popover)).with_priority(45),
				);
			}

			let main_row = h_flex()
				.w_full()
				.items_center()
				.gap_3()
				.px_2()
				.py(px(7.))
				.border_b_1()
				.border_color(border_color)
				.bg(if is_selected { row_selected } else { transparent_black() })
				.hover(move |s| s.bg(if is_selected { row_selected } else { row_hover }))
				.child(
					div()
						.id(("file-select", key))
						.cursor_pointer()
						.w(px(15.))
						.h(px(15.))
						.rounded(px(3.))
						.border_1()
						.border_color(if is_selected { accent_color } else { border_color })
						.bg(if is_selected { accent_color } else { transparent_black() })
						.flex()
						.items_center()
						.justify_center()
						.text_xs()
						.text_color(rgb(0xffffff))
						.on_click(cx.listener(move |this, _, _, cx| {
							if !this.selected_file_paths.remove(&toggle_path) {
								this.selected_file_paths.insert(toggle_path.clone());
							}
							cx.notify();
						}))
						.child(if is_selected { "✓" } else { "" }),
				)
				.child(
					h_flex()
						.id(("file-open", key))
						.cursor_pointer()
						.flex_1()
						.min_w_0()
						.items_center()
						.gap_2()
						.on_click(cx.listener(move |this, _, _, cx| {
							this.open_file_menu_path = None;
							if is_dir {
								this.selected_file_paths.clear();
								this.load_repository_files(
									open_repo.clone(),
									open_path.clone(),
									this.browser_remote,
									cx,
								);
							} else {
								this.open_file_in_mini(
									open_repo.clone(),
									open_path.clone(),
									this.browser_remote,
									false,
									cx,
								);
							}
						}))
						.child(if is_dir {
							render_folder_icon(dark)
						} else {
							render_file_icon(dark)
						})
						.child(
							div()
								.min_w_0()
								.flex_1()
								.text_xs()
								.font_medium()
								.whitespace_nowrap()
								.truncate()
								.child(entry.name.clone()),
						),
				)
				.child(
					div()
						.w(px(90.))
						.text_xs()
						.text_color(dim_color)
						.child(entry_type_label(&entry.name, is_dir)),
				)
				.child(
					div()
						.w(px(88.))
						.text_right()
						.text_xs()
						.text_color(dim_color)
						.child(if is_dir {
							"—".to_string()
						} else {
							format_entry_size(entry.size_bytes)
						}),
				)
				.child(dots_cell);

			rows = rows.child(main_row);
		}
	}

	let table = v_flex()
		.w_full()
		.flex_1()
		.child(table_header)
		.child(rows);

	wrapper.child(table)
}

#[allow(clippy::too_many_arguments)]
fn render_settings_panel(
	view: &MainView,
	repo: &GitRepositoryInfo,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	accent_color: Hsla,
	dim_color: Hsla,
	cx: &mut Context<MainView>,
) -> Div {
	let ipc = view.detail_ipc.as_ref();
	let active_sub = view.repo_settings_tab;

	// Sub-tab bar: GitManager | Local Git | Remote
	let mut sub_tabs = h_flex()
		.w_full()
		.items_center()
		.gap_5()
		.border_b_1()
		.border_color(border_color);

	for (idx, tab) in [
		RepoSettingsTab::GitManager,
		RepoSettingsTab::LocalGit,
		RepoSettingsTab::Remote,
	]
	.into_iter()
	.enumerate()
	{
		let is_active = active_sub == tab;
		let mut el = div()
			.id(("repo-settings-subtab", idx as u64))
			.cursor_pointer()
			.pb_2()
			.text_xs()
			.font_medium()
			.text_color(if is_active {
				cx.theme().foreground
			} else {
				dim_color
			})
			.on_click(cx.listener(move |this, _, _, cx| {
				this.repo_settings_tab = tab;
				cx.notify();
			}))
			.child(tab.label());
		if is_active {
			el = el.border_b_2().border_color(accent_color);
		}
		sub_tabs = sub_tabs.child(el);
	}

	let body = match active_sub {
		RepoSettingsTab::GitManager => {
			let mut prefs_box = section_box(
				"GitManager Repository Preferences",
				".git/info/gitmanager-settings.json",
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);
			let prefs = ipc
				.and_then(|res| res.repo_preferences.clone())
				.unwrap_or_default();
			let repo_path = repo.path.clone();

			let toggle_specs: [(&str, &str, &str, bool, fn(&mut gitmanager_core::RepositoryPreferences, bool)); 5] = [
				(
					"repo-pref-auto-update",
					"Auto Update",
					"Automatically pull fast-forward updates when the remote branch advances.",
					prefs.auto_update,
					|p, v| p.auto_update = v,
				),
				(
					"repo-pref-keep-remote-clean",
					"Keep Remote Clean",
					"Prune stale remote-tracking branches during background remote checks.",
					prefs.keep_remote_clean,
					|p, v| p.keep_remote_clean = v,
				),
				(
					"repo-pref-commit-clean",
					"Commit Clean",
					"Run repository cleaner rules before committing from GitManager.",
					prefs.commit_clean,
					|p, v| p.commit_clean = v,
				),
				(
					"repo-pref-cleaner-deps",
					"Cleaner: Include Dependencies",
					"Allow the cleaner to inspect dependency directories (e.g. node_modules, target).",
					prefs.cleaner_include_dependencies,
					|p, v| p.cleaner_include_dependencies = v,
				),
				(
					"repo-pref-cleaner-venvs",
					"Cleaner: Include Virtualenvs",
					"Allow the cleaner to inspect local Python virtual environments (.venv, venv).",
					prefs.cleaner_include_virtualenvs,
					|p, v| p.cleaner_include_virtualenvs = v,
				),
			];

			for (id_str, title, desc, checked, setter) in toggle_specs {
				let current_prefs = prefs.clone();
				let save_path = repo_path.clone();
				prefs_box = prefs_box.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_4()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(
							v_flex()
								.min_w_0()
								.flex_1()
								.gap_0p5()
								.child(div().text_xs().font_semibold().child(title))
								.child(div().text_xs().text_color(dim_color).child(desc)),
						)
						.child(
							Switch::new(id_str)
								.checked(checked)
								.on_click(cx.listener(move |this, next: &bool, _, cx| {
									let mut updated = current_prefs.clone();
									setter(&mut updated, *next);
									this.save_repo_preferences(save_path.clone(), updated, cx);
								})),
						),
				);
			}

			// Cleaner exclude patterns section
			let mut exclude_box = section_box(
				"Cleaner Exclude Patterns",
				"relative paths preserved during cleanup",
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);
			let add_prefs = prefs.clone();
			let add_path = repo_path.clone();
			exclude_box = exclude_box.child(
				h_flex()
					.w_full()
					.items_center()
					.gap_2()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(
						div()
							.flex_1()
							.child(Input::new(&view.repo_exclude_pattern_input)),
					)
					.child(
						Button::new("repo-pref-add-exclude")
							.label("Add Pattern")
							.on_click(cx.listener(move |this, _, window, cx| {
								let raw = this
									.repo_exclude_pattern_input
									.read(cx)
									.value()
									.trim()
									.replace('\\', "/");
								if raw.is_empty() {
									return;
								}
								let mut updated = add_prefs.clone();
								if !updated.cleaner_exclude_patterns.iter().any(|p| p == &raw) {
									updated.cleaner_exclude_patterns.push(raw);
									this.save_repo_preferences(add_path.clone(), updated, cx);
								}
								this.repo_exclude_pattern_input.update(cx, |input, cx| {
									input.set_value("", window, cx);
								});
							})),
					),
			);

			if prefs.cleaner_exclude_patterns.is_empty() {
				exclude_box = exclude_box.child(empty_row(
					"No cleaner exclude patterns configured for this repository.",
					dim_color,
				));
			} else {
				for (idx, pattern) in prefs.cleaner_exclude_patterns.iter().enumerate() {
					let rm_prefs = prefs.clone();
					let rm_path = repo_path.clone();
					let pat_str = pattern.clone();
					exclude_box = exclude_box.child(
						h_flex()
							.w_full()
							.items_center()
							.justify_between()
							.gap_2()
							.px_3()
							.py_1p5()
							.border_t_1()
							.border_color(border_color)
							.child(div().text_xs().child(pattern.clone()))
							.child(
								Button::new(("repo-pref-rm-exclude", idx as u64))
									.label("Remove")
									.on_click(cx.listener(move |this, _, _, cx| {
										let mut updated = rm_prefs.clone();
										updated.cleaner_exclude_patterns.retain(|p| p != &pat_str);
										this.save_repo_preferences(rm_path.clone(), updated, cx);
									})),
							),
					);
				}
			}

			v_flex().w_full().gap_3().child(prefs_box).child(exclude_box)
		}
		RepoSettingsTab::LocalGit => {
			let mut git_box = section_box(
				"Local Git Settings",
				"git config --local",
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);
			if let Some(git_settings) = ipc.and_then(|res| res.git_settings.as_ref()) {
				if git_settings.entries.is_empty() {
					git_box = git_box.child(empty_row("No local git config entries found.", dim_color));
				} else {
					for entry in &git_settings.entries {
						git_box = git_box.child(kv_row(&entry.key, &entry.value, border_color, dim_color));
					}
				}
			} else {
				git_box = git_box.child(empty_row("Loading local Git config via repo IPC…", dim_color));
			}
			git_box
		}
		RepoSettingsTab::Remote => {
			let mut gh_box = section_box(
				"Remote Repository Settings",
				"gh api repos/owner/repo",
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);
			if !repo.has_remote {
				gh_box = gh_box.child(empty_row(
					"Local-only repository (no remote host linked).",
					dim_color,
				));
			} else if let Some(gh) = ipc.and_then(|res| res.github_settings.as_ref()) {
				gh_box = gh_box
					.child(kv_row("full_name", &gh.full_name, border_color, dim_color))
					.child(kv_row("visibility", &gh.visibility, border_color, dim_color))
					.child(kv_row("default_branch", &gh.default_branch, border_color, dim_color))
					.child(kv_row(
						"allow_squash_merge",
						&gh.allow_squash_merge.to_string(),
						border_color,
						dim_color,
					))
					.child(kv_row(
						"delete_branch_on_merge",
						&gh.delete_branch_on_merge.to_string(),
						border_color,
						dim_color,
					));
			} else {
				let msg = ipc
					.and_then(|res| res.section_errors.get("github_settings"))
					.cloned()
					.unwrap_or_else(|| {
						"Remote settings unavailable (check gh authentication).".to_string()
					});
				gh_box = gh_box.child(empty_row(&msg, dim_color));
			}
			gh_box
		}
	};

	v_flex().w_full().gap_3().child(sub_tabs).child(body)
}
fn summary_cell(
	label: &str,
	value: String,
	border_color: Hsla,
	surface_bg: Hsla,
	dim_color: Hsla,
) -> Div {
	v_flex()
		.flex_1()
		.min_w_0()
		.p_3()
		.bg(surface_bg)
		.border_1()
		.border_color(border_color)
		.rounded(px(4.))
		.gap_1()
		.child(div().text_xs().text_color(dim_color).child(label.to_string()))
		.child(div().text_sm().font_semibold().child(value))
}

fn section_box(
	title: &str,
	subtitle: &str,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	dim_color: Hsla,
) -> Div {
	v_flex()
		.w_full()
		.bg(surface_bg)
		.border_1()
		.border_color(border_color)
		.rounded(px(5.))
		.child(
			h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.px_3()
				.py_2()
				.bg(subtle_bg)
				.child(div().text_xs().font_semibold().child(title.to_string()))
				.child(div().text_xs().text_color(dim_color).child(subtitle.to_string())),
		)
}

fn kv_row(key: &str, value: &str, border_color: Hsla, dim_color: Hsla) -> Div {
	h_flex()
		.w_full()
		.items_center()
		.justify_between()
		.gap_3()
		.px_3()
		.py_2()
		.border_t_1()
		.border_color(border_color)
		.text_xs()
		.child(div().font_semibold().child(key.to_string()))
		.child(div().text_color(dim_color).child(value.to_string()))
}

fn empty_row(message: &str, dim_color: Hsla) -> Div {
	div()
		.px_3()
		.py_2()
		.text_xs()
		.text_color(dim_color)
		.child(message.to_string())
}
