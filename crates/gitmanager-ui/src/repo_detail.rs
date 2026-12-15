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
	button::Button, h_flex, input::Input, switch::Switch, v_flex, ActiveTheme as _, Disableable as _, StyledExt as _,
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
	Actions,
	Analytics,
	Settings,
}

/// Sub-tab inside the Repository Settings panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoSettingsTab {
	GitManager,
	Branches,
	LocalGit,
}

impl RepoSettingsTab {
	fn label(self) -> &'static str {
		match self {
			Self::GitManager => "GitManager",
			Self::Branches => "Branches",
			Self::LocalGit => "Local Git",
		}
	}
}

/// Renders the full Repository Detailed View for the selected repository.
pub fn render_repository_detail_view(
	view: &mut MainView,
	repo: &GitRepositoryInfo,
	store: &WorkspaceStore,
	window: &mut Window,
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

	let repo_path_buf = std::path::PathBuf::from(&repo.path);
	let has_gitignore = gitmanager_core::git_files::repo_has_gitignore(&repo_path_buf);
	let has_gitmodules = gitmanager_core::git_files::repo_has_gitmodules(&repo_path_buf);
	let archive_root_str = view
		.workspace
		.read(cx)
		.snapshot
		.as_ref()
		.map(|ws| ws.preferences.archive_root.clone());
	let archive_root_opt = archive_root_str.as_deref();
	let has_archive = gitmanager_core::git_files::repo_has_archive_setup(&repo_path_buf, archive_root_opt);

	let fg_color = cx.theme().foreground;
	let menu_item = |id: &'static str, label: String, on_click: Box<dyn Fn(&mut MainView, &ClickEvent, &mut Window, &mut Context<MainView>)>| {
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

	// Split Sync | ▾ control for Git SCM actions
	let sync_name = repo.name.clone();
	let sync_path = repo.path.clone();
	let sync_branch = repo.current_branch.clone();
	let sync_has_remote = repo.has_remote;
	let sync_label = if repo.dirty_files_count > 0 {
		format!("Sync ({})", repo.dirty_files_count)
	} else {
		"Sync".to_string()
	};

	let sync_bg: Hsla = if dark { rgb(0x16a34a).into() } else { rgb(0x0284c7).into() };
	let sync_hover: Hsla = if dark { rgb(0x15803d).into() } else { rgb(0x0369a1).into() };
	let sync_divider: Hsla = if dark { rgb(0x15803d).into() } else { rgb(0x0369a1).into() };
	let sync_fg: Hsla = rgb(0xffffff).into();

	let mut sync_split = div().relative().child(
		h_flex()
			.items_center()
			.rounded(px(6.))
			.overflow_hidden()
			.bg(sync_bg)
			.child(
				div()
					.id("detail-sync-primary")
					.cursor_pointer()
					.px_3()
					.py(px(6.))
					.text_xs()
					.font_semibold()
					.text_color(sync_fg)
					.hover(move |s| s.bg(sync_hover))
					.on_click(cx.listener(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.detail_more_open = false;
						if sync_has_remote {
							this.enqueue_repo_task(
								sync_name.clone(),
								sync_path.clone(),
								"pull",
								format!("Sync {sync_name}"),
								cx,
							);
						} else {
							this.open_commit_mini(
								sync_name.clone(),
								sync_path.clone(),
								sync_branch.clone(),
								cx,
							);
						}
					}))
					.child(sync_label),
			)
			.child(div().h(px(16.)).w(px(1.)).bg(sync_divider))
			.child(
				div()
					.id("detail-sync-dropdown-toggle")
					.cursor_pointer()
					.px_2()
					.py(px(6.))
					.text_xs()
					.text_color(sync_fg)
					.hover(move |s| s.bg(sync_hover))
					.on_click(cx.listener(|this, _, _, cx| {
						this.detail_actions_open = !this.detail_actions_open;
						this.detail_more_open = false;
						this.open_file_menu_path = None;
						cx.notify();
					}))
					.child("▾"),
			),
	);

	if view.detail_actions_open {
		let repo_name = repo.name.clone();
		let repo_path = repo.path.clone();
		let mut scm_menu = v_flex()
			.w(px(210.))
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
			scm_menu = scm_menu
				.child(menu_item(
					"scm-fetch",
					"Fetch Remote".to_string(),
					Box::new(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.enqueue_repo_task(fetch_name.clone(), fetch_path.clone(), "fetch", format!("Fetch {fetch_name}"), cx);
					}),
				))
				.child(menu_item(
					"scm-pull",
					"Pull Upstream".to_string(),
					Box::new(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.enqueue_repo_task(pull_name.clone(), pull_path.clone(), "pull", format!("Pull {pull_name}"), cx);
					}),
				))
				.child(menu_item(
					"scm-push",
					"Push Branch".to_string(),
					Box::new(move |this, _, _, cx| {
						this.detail_actions_open = false;
						this.enqueue_repo_task(push_name.clone(), push_path.clone(), "push", format!("Push {push_name}"), cx);
					}),
				))
				.child(div().w_full().my_1().border_t_1().border_color(border_color));
		}

		let commit_name = repo_name.clone();
		let commit_path = repo_path.clone();
		let commit_branch = repo.current_branch.clone();
		let commit_label = if repo.dirty_files_count > 0 {
			format!("Commit Changes ({})", repo.dirty_files_count)
		} else {
			"Commit Changes".to_string()
		};
		let stash_push_name = repo_name.clone();
		let stash_push_path = repo_path.clone();
		let stash_pop_name = repo_name.clone();
		let stash_pop_path = repo_path.clone();

		scm_menu = scm_menu
			.child(menu_item(
				"scm-commit",
				commit_label,
				Box::new(move |this, _, _, cx| {
					this.detail_actions_open = false;
					this.open_commit_mini(commit_name.clone(), commit_path.clone(), commit_branch.clone(), cx);
				}),
			))
			.child(menu_item(
				"scm-stash-push",
				"Stash Changes".to_string(),
				Box::new(move |this, _, _, cx| {
					this.detail_actions_open = false;
					this.enqueue_repo_task(
						stash_push_name.clone(),
						stash_push_path.clone(),
						"stash_push",
						format!("Stash {stash_push_name}"),
						cx,
					);
				}),
			))
			.child(menu_item(
				"scm-stash-pop",
				"Pop Stash".to_string(),
				Box::new(move |this, _, _, cx| {
					this.detail_actions_open = false;
					this.enqueue_repo_task(
						stash_pop_name.clone(),
						stash_pop_path.clone(),
						"stash_pop",
						format!("Pop Stash {stash_pop_name}"),
						cx,
					);
				}),
			));

		sync_split = sync_split.child(
			deferred(div().absolute().top(px(34.)).right_0().child(scm_menu)).with_priority(40),
		);
	}

	// ⋯ More menu for non-SCM utility actions
	let mut more_trigger = div().relative().child(
		Button::new("detail-more-toggle")
			.label("⋯")
			.on_click(cx.listener(|this, _, _, cx| {
				this.detail_more_open = !this.detail_more_open;
				this.detail_actions_open = false;
				this.open_file_menu_path = None;
				cx.notify();
			})),
	);

	if view.detail_more_open {
		let refresh_path = repo.path.clone();
		let props_path = repo.path.clone();
		let gi_path = repo.path.clone();
		let sm_path = repo.path.clone();
		let arch_name = repo.name.clone();
		let arch_path = repo.path.clone();

		let more_menu = v_flex()
			.w(px(210.))
			.py_1()
			.bg(surface_bg)
			.border_1()
			.border_color(border_color)
			.rounded(px(6.))
			.shadow_lg()
			.child(menu_item(
				"more-refresh",
				if view.detail_loading {
					"Refreshing…".to_string()
				} else {
					"Refresh".to_string()
				},
				Box::new(move |this, _, _, cx| {
					this.detail_more_open = false;
					this.load_repository_detail_ipc(refresh_path.clone(), cx);
					this.load_repository_actions(refresh_path.clone(), cx);
				}),
			))
			.child(menu_item(
				"more-reindex",
				"Re-index Workspace".to_string(),
				Box::new(|this, _, _, cx| {
					this.detail_more_open = false;
					this.request_scan(cx);
				}),
			))
			.child(div().w_full().my_1().border_t_1().border_color(border_color))
			.child(menu_item(
				"more-properties",
				"Properties".to_string(),
				Box::new(move |this, _, _, cx| {
					this.detail_more_open = false;
					this.open_mini_for_repository(props_path.clone(), cx);
				}),
			))
			.child(menu_item(
				"more-gitignore",
				if has_gitignore {
					"Edit .gitignore".to_string()
				} else {
					"Create .gitignore".to_string()
				},
				Box::new(move |this, _, _, cx| {
					this.detail_more_open = false;
					this.open_gitignore_mini(gi_path.clone(), cx);
				}),
			))
			.child(menu_item(
				"more-submodules",
				if has_gitmodules {
					"Manage Submodules".to_string()
				} else {
					"Add Submodule".to_string()
				},
				Box::new(move |this, _, _, cx| {
					this.detail_more_open = false;
					this.open_submodules_mini(sm_path.clone(), cx);
				}),
			))
			.child(menu_item(
				"more-archive",
				if has_archive {
					"Capture Archive".to_string()
				} else {
					"Setup Archive".to_string()
				},
				Box::new(move |this, _, _, cx| {
					this.detail_more_open = false;
					this.capture_repo_archive(arch_name.clone(), arch_path.clone(), cx);
				}),
			));

		more_trigger = more_trigger.child(
			deferred(div().absolute().top(px(34.)).right_0().child(more_menu)).with_priority(40),
		);
	}

	let right_controls = h_flex()
		.items_center()
		.gap_1p5()
		.child(sync_split)
		.child(more_trigger)
		.child(view.render_alerts_button(store, cx));

	let header = v_flex()
		.w_full()
		.gap_2p5()
		.pt_1()
		.pb_4()
		.border_b_1()
		.border_color(border_color)
		.child(
			h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.child(
					div()
						.id("detail-back")
						.cursor_pointer()
						.text_xs()
						.font_medium()
						.text_color(dim_color)
						.hover(move |s| s.text_color(fg_color))
						.on_click(cx.listener(|this, _, _, cx| {
							this.close_repository_detail(cx);
						}))
						.child("← Repositories"),
				)
				.child(right_controls),
		)
		.child(
			v_flex()
				.min_w_0()
				.w_full()
				.gap_1()
				.child(
					h_flex()
						.items_center()
						.gap_2p5()
						.child(render_repo_icon(dark))
						.child(
							h_flex()
								.items_baseline()
								.gap(px(5.))
								.text_xl()
								.font_bold()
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
		);

	let mut root = v_flex().w_full().gap_3().child(header);

	let show_actions_tab = repo.has_remote
		|| gitmanager_core::repo_actions::has_local_workflows(&repo.path)
		|| view
			.repo_actions
			.as_ref()
			.map(|a| !a.workflows.is_empty() || !a.runs.is_empty())
			.unwrap_or(false);

	// Clean underline tabs (NO pills)
	let mut tabs = h_flex()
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
		));
	if show_actions_tab {
		tabs = tabs.child(render_tab_button(
			"tab-actions",
			"Actions",
			DetailTab::Actions,
			view.detail_tab,
			accent_color,
			cx,
		));
	}
	tabs = tabs
		.child(render_tab_button(
			"tab-analytics",
			"Analytics",
			DetailTab::Analytics,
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
		DetailTab::Actions => render_actions_panel(view, repo, dark, border_color, surface_bg, subtle_bg, accent_color, dim_color, cx),
		DetailTab::Analytics => render_analytics_panel(view, repo, dark, border_color, surface_bg, subtle_bg, accent_color, dim_color, cx),
		DetailTab::Settings => render_settings_panel(view, repo, border_color, surface_bg, subtle_bg, accent_color, dim_color, window, cx),
	};

	let transition_gen = view.detail_transition_gen;
	div().w_full().child(
		root.child(tab_content).with_animation(
			("repo-detail-enter", transition_gen),
			Animation::new(std::time::Duration::from_millis(210)).with_easing(ease_out_quint()),
			|el, delta| el.opacity(0.35 + 0.65 * delta).mt(px((1.0 - delta) * 10.0)),
		),
	)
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

	if view.detail_loading && ipc.is_none() {
		let skel_bar = |w_px: f32, h_px: f32| {
			div()
				.w(px(w_px))
				.h(px(h_px))
				.rounded(px(4.))
				.bg(subtle_bg)
		};
		let mut kpi_skel = h_flex().w_full().gap_3();
		for _ in 0..4 {
			kpi_skel = kpi_skel.child(
				v_flex()
					.flex_1()
					.p_3()
					.gap_2()
					.rounded(px(6.))
					.bg(surface_bg)
					.border_1()
					.border_color(border_color)
					.child(skel_bar(72.0, 10.0))
					.child(skel_bar(108.0, 18.0)),
			);
		}
		let mut commits_skel = v_flex()
			.flex_1()
			.rounded(px(6.))
			.bg(surface_bg)
			.border_1()
			.border_color(border_color)
			.child(
				h_flex()
					.justify_between()
					.px_3()
					.py_2()
					.bg(subtle_bg)
					.child(div().text_xs().font_semibold().child("Recent Commits"))
					.child(div().text_xs().text_color(dim_color).child("Loading repository data…")),
			);
		for i in 0..5 {
			commits_skel = commits_skel.child(
				v_flex()
					.px_3()
					.py_2p5()
					.gap_1p5()
					.border_t_1()
					.border_color(border_color)
					.child(skel_bar(280.0 - (i as f32 * 22.0), 12.0))
					.child(skel_bar(140.0, 10.0)),
			);
		}
		let mut authors_skel = v_flex()
			.w(px(280.))
			.rounded(px(6.))
			.bg(surface_bg)
			.border_1()
			.border_color(border_color)
			.child(
				h_flex()
					.justify_between()
					.px_3()
					.py_2()
					.bg(subtle_bg)
					.child(div().text_xs().font_semibold().child("Authors")),
			);
		for _ in 0..3 {
			authors_skel = authors_skel.child(
				h_flex()
					.justify_between()
					.px_3()
					.py_2p5()
					.border_t_1()
					.border_color(border_color)
					.child(skel_bar(120.0, 12.0))
					.child(skel_bar(52.0, 12.0)),
			);
		}
		return v_flex()
			.w_full()
			.gap_3()
			.child(kpi_skel)
			.child(h_flex().w_full().items_start().gap_3().child(commits_skel).child(authors_skel));
	}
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
	view: &mut MainView,
	repo: &GitRepositoryInfo,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	accent_color: Hsla,
	dim_color: Hsla,
	window: &mut Window,
	cx: &mut Context<MainView>,
) -> Div {
	let ipc_owned = view.detail_ipc.clone();
	let ipc = ipc_owned.as_ref();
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
		RepoSettingsTab::Branches,
		RepoSettingsTab::LocalGit,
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
			let repo_path_buf = std::path::PathBuf::from(&repo.path);
			let has_gitignore = gitmanager_core::git_files::repo_has_gitignore(&repo_path_buf);
			let has_gitmodules = gitmanager_core::git_files::repo_has_gitmodules(&repo_path_buf);
			let archive_root_str = view
				.workspace
				.read(cx)
				.snapshot
				.as_ref()
				.map(|ws| ws.preferences.archive_root.clone());
			let archive_root_opt = archive_root_str.as_deref();
			let has_archive = gitmanager_core::git_files::repo_has_archive_setup(&repo_path_buf, archive_root_opt);

			let local_branches: Vec<&gitmanager_core::models::BranchInfo> =
				repo.branches.iter().filter(|b| !b.is_remote).collect();

			let mut branch_picker = div().relative().child(
				Button::new("local-repo-branch-toggle")
					.label(format!("{} ▾", repo.current_branch))
					.on_click(cx.listener(|this, _, _, cx| {
						this.detail_branch_picker_open = !this.detail_branch_picker_open;
						cx.notify();
					})),
			);

			if view.detail_branch_picker_open {
				let mut b_menu = v_flex()
					.w(px(230.))
					.py_1()
					.bg(surface_bg)
					.border_1()
					.border_color(border_color)
					.rounded(px(6.))
					.shadow_lg();

				if local_branches.is_empty() {
					b_menu = b_menu.child(
						div()
							.px_3()
							.py_2()
							.text_xs()
							.text_color(dim_color)
							.child("No local branches found."),
					);
				} else {
					for (idx, br) in local_branches.iter().enumerate() {
						let is_cur = br.name == repo.current_branch;
						let target_branch = br.name.clone();
						let sw_name = repo.name.clone();
						let sw_path = repo.path.clone();
						b_menu = b_menu.child(
							h_flex()
								.id(("local-repo-br-opt", idx as u64))
								.cursor_pointer()
								.w_full()
								.items_center()
								.justify_between()
								.px_3()
								.py(px(6.))
								.text_xs()
								.text_color(if is_cur { accent_color } else { cx.theme().foreground })
								.hover(move |s| s.bg(subtle_bg))
								.on_click(cx.listener(move |this, _, _, cx| {
									this.detail_branch_picker_open = false;
									if !is_cur {
										this.switch_repo_branch(
											sw_name.clone(),
											sw_path.clone(),
											target_branch.clone(),
											cx,
										);
									} else {
										cx.notify();
									}
								}))
								.child(br.name.clone())
								.when(is_cur, |r| r.child(div().text_xs().text_color(accent_color).child("Active"))),
						);
					}
				}

				branch_picker = branch_picker.child(
					deferred(div().absolute().top(px(34.)).right_0().child(b_menu)).with_priority(40),
				);
			}

			let gi_btn_path = repo.path.clone();
			let sm_btn_path = repo.path.clone();
			let local_repo_box = section_box(
				"Local Repository",
				"Working branch & .git files",
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			)
			.child(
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
							.child(div().text_xs().font_semibold().child("Switch Working Branch"))
							.child(div().text_xs().text_color(dim_color).child("Check out a different local branch for this working tree.")),
					)
					.child(branch_picker),
			)
			.child(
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
							.child(div().text_xs().font_semibold().child(".gitignore Rules"))
							.child(div().text_xs().text_color(dim_color).child(if has_gitignore {
								"Edit ignore patterns in the Mini .gitignore editor."
							} else {
								"No .gitignore file found in this repository yet."
							})),
					)
					.child(
						Button::new("local-repo-gitignore-btn")
							.label(if has_gitignore { "Edit .gitignore" } else { "Create .gitignore" })
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_gitignore_mini(gi_btn_path.clone(), cx);
							})),
					),
			)
			.child(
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
							.child(div().text_xs().font_semibold().child("Git Submodules (.gitmodules)"))
							.child(div().text_xs().text_color(dim_color).child(if has_gitmodules {
								"Inspect, sync, update, or remove submodules in Mini."
							} else {
								"No .gitmodules file configured for this repository."
							})),
					)
					.child(
						Button::new("local-repo-submodules-btn")
							.label(if has_gitmodules { "Manage Submodules" } else { "Add Submodule" })
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_submodules_mini(sm_btn_path.clone(), cx);
							})),
					),
			);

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

			// Repository maintenance actions (local archive snapshot + reset repo defaults)
			let archive_name = repo.name.clone();
			let archive_path = repo_path.clone();
			let reset_path = repo_path.clone();
			let maint_box = section_box(
				"Repository Actions & Defaults",
				"Per-repository snapshot and reset",
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			)
			.child(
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
							.child(div().text_xs().font_semibold().child("Capture Local Archive Snapshot"))
							.child(div().text_xs().text_color(dim_color).child("Create an on-demand local archive snapshot through gitmanager.server.")),
					)
					.child(
						Button::new("repo-pref-capture-archive")
							.label(if has_archive { "Capture Archive" } else { "Setup Archive" })
							.on_click(cx.listener(move |this, _, _, cx| {
								this.capture_repo_archive(archive_name.clone(), archive_path.clone(), cx);
							})),
					),
			)
			.child(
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
							.child(div().text_xs().font_semibold().child("Reset Repository Preferences"))
							.child(div().text_xs().text_color(dim_color).child("Restore all per-repository switches and cleaner exclude patterns to defaults.")),
					)
					.child(
						Button::new("repo-pref-reset-defaults")
							.label("Reset Defaults")
							.on_click(cx.listener(move |this, _, _, cx| {
								this.save_repo_preferences(
									reset_path.clone(),
									gitmanager_core::RepositoryPreferences::default(),
									cx,
								);
							})),
					),
			);

			let mut wrapper = v_flex()
				.w_full()
				.gap_3()
				.child(local_repo_box)
				.child(prefs_box)
				.child(exclude_box)
				.child(maint_box);
			if let Some(provider_section) = render_provider_repo_settings_section(
				view,
				repo,
				ipc,
				border_color,
				surface_bg,
				subtle_bg,
				accent_color,
				dim_color,
				window,
				cx,
			) {
				wrapper = wrapper.child(provider_section);
			}
			wrapper
		}
		RepoSettingsTab::Branches => {
			let local_branches: Vec<&gitmanager_core::models::BranchInfo> =
				repo.branches.iter().filter(|b| !b.is_remote).collect();
			let remote_branches: Vec<&gitmanager_core::models::BranchInfo> =
				repo.branches.iter().filter(|b| b.is_remote).collect();

			let mut local_box = section_box(
				"Local Branches",
				&format!("{} local · current: {}", local_branches.len(), repo.current_branch),
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);

			if local_branches.is_empty() {
				local_box = local_box.child(empty_row(
					"No local branches indexed yet. Try refreshing the repository.",
					dim_color,
				));
			} else {
				for (idx, branch) in local_branches.into_iter().enumerate() {
					let is_current = branch.name == repo.current_branch;
					let branch_name = branch.name.clone();
					let sw_repo_name = repo.name.clone();
					let sw_repo_path = repo.path.clone();
					let mut meta = Vec::new();
					if is_current {
						meta.push("HEAD".to_string());
					}
					if branch.is_default {
						meta.push("default".to_string());
					}
					let meta_text = meta.join(" · ");

					let right_el = if is_current {
						div()
							.px_2()
							.py_0p5()
							.text_xs()
							.font_semibold()
							.text_color(accent_color)
							.child("Active")
							.into_any_element()
					} else {
						Button::new(("repo-switch-branch", idx as u64))
							.label("Switch")
							.on_click(cx.listener(move |this, _, _, cx| {
								this.switch_repo_branch(
									sw_repo_name.clone(),
									sw_repo_path.clone(),
									branch_name.clone(),
									cx,
								);
							}))
							.into_any_element()
					};

					local_box = local_box.child(
						h_flex()
							.w_full()
							.items_center()
							.justify_between()
							.gap_3()
							.px_3()
							.py_2()
							.border_t_1()
							.border_color(border_color)
							.child(
								h_flex()
									.items_center()
									.gap_2()
									.child(
										div()
											.text_xs()
											.font_semibold()
											.text_color(if is_current { accent_color } else { cx.theme().foreground })
											.child(branch.name.clone()),
									)
									.when(!meta_text.is_empty(), |row| {
										row.child(div().text_xs().text_color(dim_color).child(meta_text))
									}),
							)
							.child(right_el),
					);
				}
			}

			let mut wrapper = v_flex().w_full().gap_3().child(local_box);
			if !remote_branches.is_empty() {
				let mut remote_box = section_box(
					"Remote-Tracking Branches",
					&format!("{} remote", remote_branches.len()),
					border_color,
					surface_bg,
					subtle_bg,
					dim_color,
				);
				for branch in remote_branches {
					remote_box = remote_box.child(kv_row(
						&branch.name,
						if branch.is_default { "default" } else { "remote" },
						border_color,
						dim_color,
					));
				}
				wrapper = wrapper.child(remote_box);
			}
			wrapper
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
	};

	v_flex().w_full().gap_3().child(sub_tabs).child(body)
}
/// Detected remote hosting provider for a repository so only its own settings are shown.
enum DetectedRepoProvider {
	GitHub { slug: Option<String> },
	GitLab { host: String, project_path: String },
	GitBucket { host: String, full_name: String },
}

fn detect_repo_remote_provider(repo: &GitRepositoryInfo) -> Option<DetectedRepoProvider> {
	if !repo.has_remote {
		return None;
	}
	let primary = repo
		.remotes
		.iter()
		.find(|r| r.name == "origin")
		.or_else(|| repo.remotes.first())?;
	let host_lower = primary.host.to_ascii_lowercase();
	let url_lower = primary.url.to_ascii_lowercase();
	let owner_repo = extract_owner_repo_from_remote(&primary.url)
		.unwrap_or_else(|| format!("{}/{}", display_owner(repo), repo.name));

	if host_lower.contains("github") || url_lower.contains("github.com") {
		Some(DetectedRepoProvider::GitHub {
			slug: Some(owner_repo),
		})
	} else if host_lower.contains("gitlab") || url_lower.contains("gitlab") {
		Some(DetectedRepoProvider::GitLab {
			host: if primary.host.is_empty() {
				"gitlab.com".to_string()
			} else {
				primary.host.clone()
			},
			project_path: owner_repo,
		})
	} else if host_lower.contains("gitbucket") || url_lower.contains("gitbucket") {
		Some(DetectedRepoProvider::GitBucket {
			host: primary.host.clone(),
			full_name: owner_repo,
		})
	} else {
		None
	}
}

fn extract_owner_repo_from_remote(url: &str) -> Option<String> {
	let cleaned = url.trim().trim_end_matches(".git").trim_end_matches('/');
	let path_part = if let Some((_, rest)) = cleaned.split_once("://") {
		rest.split_once('/').map(|(_, p)| p)?
	} else if let Some((_, rest)) = cleaned.split_once(':') {
		rest
	} else {
		return None;
	};
	let trimmed = path_part.trim_matches('/');
	if trimmed.contains('/') {
		Some(trimmed.to_string())
	} else {
		None
	}
}

/// Renders ONLY the remote settings section matching this repository's host
/// (`GitHub`, `GitLab`, or `GitBucket`). Never loads or shows other providers.
/// Grays out and disables controls when the provider CLI/account is not ready.
#[allow(clippy::too_many_arguments)]
fn render_provider_repo_settings_section(
	view: &mut MainView,
	repo: &GitRepositoryInfo,
	ipc: Option<&gitmanager_core::repo_ipc::RepoIpcResponse>,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	_accent_color: Hsla,
	dim_color: Hsla,
	window: &mut Window,
	cx: &mut Context<MainView>,
) -> Option<Div> {
	let provider = detect_repo_remote_provider(repo)?;
	let warn_color: Hsla = if view.theme_dark {
		rgb(0xd29922).into()
	} else {
		rgb(0x9a6700).into()
	};

	match provider {
		DetectedRepoProvider::GitHub { slug } => {
			let gh_cli = view.accounts_env.github_cli.clone();
			let unlocked = gh_cli.installed && gh_cli.authenticated;
			let subtitle = if unlocked {
				match &gh_cli.account_login {
					Some(user) => format!("Connected as {user} via gh CLI"),
					None => "Connected via gh CLI".to_string(),
				}
			} else if !gh_cli.installed {
				"Locked · GitHub CLI (gh) not installed".to_string()
			} else {
				"Locked · Not signed in via Settings → Accounts".to_string()
			};

			let mut gh_box = section_box(
				"GitHub",
				&subtitle,
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);

			let live_gh = ipc.and_then(|res| res.github_settings.as_ref()).cloned();
			if let Some(gh) = &live_gh {
				if view.remote_settings_hydrated_for.as_deref() != Some(gh.full_name.as_str()) {
					view.sync_remote_settings_inputs(gh, window, cx);
				}
			} else {
				let fallback_key = format!("gh:{}", repo.path);
				if view.remote_settings_hydrated_for.as_deref() != Some(fallback_key.as_str()) {
					let def_branch = repo.current_branch.clone();
					view.remote_branch_input.update(cx, |st, cx| st.set_value(def_branch, window, cx));
					view.remote_settings_hydrated_for = Some(fallback_key);
				}
			}

			if !unlocked {
				gh_box = gh_box.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.border_t_1()
						.border_color(warn_color)
						.child(
							div()
								.text_xs()
								.text_color(warn_color)
								.child(if !gh_cli.installed {
									"Install GitHub CLI (gh) and sign in via Settings → Accounts to edit GitHub settings."
								} else {
									"Sign in to GitHub via Settings → Accounts to unlock GitHub repository settings."
								}),
						)
						.child(
							Button::new("gh-settings-open-accounts")
								.label("Settings → Accounts")
								.on_click(cx.listener(|this, _, _, cx| {
									this.open_settings_accounts(cx);
								})),
						),
				);
			}

			let full_name = live_gh
				.as_ref()
				.map(|g| g.full_name.clone())
				.or(slug)
				.unwrap_or_else(|| format!("{}/{}", display_owner(repo), repo.name));
			let open_url = live_gh
				.as_ref()
				.map(|g| g.html_url.clone())
				.unwrap_or_else(|| format!("https://github.com/{full_name}"));
			let is_private = view.remote_visibility == "private";
			let save_path = repo.path.clone();
			let save_full_name = full_name.clone();
			let reset_gh = live_gh.clone();
			let disabled = !unlocked || view.remote_settings_saving;

			let toggle_row = |id: &'static str,
			                  title: &'static str,
			                  subtitle: &'static str,
			                  checked: bool,
			                  on_toggle: Box<dyn Fn(&mut MainView, bool)>| {
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.gap_3()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(
						v_flex()
							.gap_0p5()
							.child(div().text_xs().font_semibold().child(title))
							.child(div().text_xs().text_color(dim_color).child(subtitle)),
					)
					.child(
						Switch::new(id)
							.checked(checked)
							.disabled(disabled)
							.on_click(cx.listener(move |this, next: &bool, _, cx| {
								if !disabled {
									on_toggle(this, *next);
									cx.notify();
								}
							})),
					)
			};

			let mut controls = v_flex()
				.w_full()
				.when(!unlocked, |d| d.opacity(0.45))
				.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.border_t_1()
						.border_color(border_color)
						.child(
							v_flex()
								.gap_0p5()
								.child(div().text_xs().font_semibold().child(full_name))
								.child(div().text_xs().text_color(dim_color).child(
									if let Some(g) = &live_gh {
										format!("{} stars · {} forks · {} open issues", g.stargazers_count, g.forks_count, g.open_issues_count)
									} else {
										"github.com repository settings".to_string()
									}
								)),
						)
						.child(
							Button::new("remote-open-gh")
								.label("Open on GitHub")
								.on_click(cx.listener(move |this, _, _, cx| {
									if let Err(err) = open_external_url(&open_url) {
										this.repo_operation_status = Some(err);
										cx.notify();
									}
								})),
						),
				)
				.child(
					v_flex()
						.w_full()
						.gap_1p5()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(div().text_xs().font_semibold().child("Description"))
						.child(Input::new(&view.remote_desc_input).disabled(disabled)),
				)
				.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(
							v_flex()
								.flex_1()
								.gap_1()
								.child(div().text_xs().font_semibold().child("Default Branch"))
								.child(Input::new(&view.remote_branch_input).disabled(disabled)),
						)
						.child(
							v_flex()
								.gap_1()
								.child(div().text_xs().font_semibold().child("Visibility"))
								.child(
									h_flex()
										.gap_1p5()
										.child(
											Button::new("remote-vis-public")
												.label(if !is_private { "● Public" } else { "Public" })
												.disabled(disabled)
												.on_click(cx.listener(|this, _, _, cx| {
													this.remote_visibility = "public".to_string();
													cx.notify();
												})),
										)
										.child(
											Button::new("remote-vis-private")
												.label(if is_private { "● Private" } else { "Private" })
												.disabled(disabled)
												.on_click(cx.listener(|this, _, _, cx| {
													this.remote_visibility = "private".to_string();
													cx.notify();
												})),
										),
								),
						),
				)
				.child(toggle_row(
					"remote-allow-squash",
					"Allow squash merging",
					"Combine pull request commits into a single commit on merge.",
					view.remote_allow_squash,
					Box::new(|this, v| this.remote_allow_squash = v),
				))
				.child(toggle_row(
					"remote-allow-merge",
					"Allow merge commits",
					"Add all commits from the head branch to the base branch with a merge commit.",
					view.remote_allow_merge,
					Box::new(|this, v| this.remote_allow_merge = v),
				))
				.child(toggle_row(
					"remote-allow-rebase",
					"Allow rebase merging",
					"Add all commits from the head branch onto the base branch individually.",
					view.remote_allow_rebase,
					Box::new(|this, v| this.remote_allow_rebase = v),
				))
				.child(toggle_row(
					"remote-del-branch",
					"Automatically delete head branches",
					"Remove merged pull request branches automatically.",
					view.remote_delete_branch_on_merge,
					Box::new(|this, v| this.remote_delete_branch_on_merge = v),
				))
				.child(toggle_row(
					"remote-has-issues",
					"Issues",
					"Enable the GitHub Issues tracker for this repository.",
					view.remote_has_issues,
					Box::new(|this, v| this.remote_has_issues = v),
				))
				.child(toggle_row(
					"remote-has-wiki",
					"Wiki",
					"Enable the GitHub Wiki pages for this repository.",
					view.remote_has_wiki,
					Box::new(|this, v| this.remote_has_wiki = v),
				));

			let mut footer_btns = h_flex().items_center().gap_2();
			if let Some(gh_orig) = reset_gh {
				footer_btns = footer_btns.child(
					Button::new("remote-settings-reset")
						.label("Reset")
						.disabled(disabled)
						.on_click(cx.listener(move |this, _, window, cx| {
							this.sync_remote_settings_inputs(&gh_orig, window, cx);
							cx.notify();
						})),
				);
			}
			footer_btns = footer_btns.child(
				Button::new("remote-settings-save")
					.label(if view.remote_settings_saving {
						"Saving…"
					} else {
						"Save GitHub Settings"
					})
					.disabled(disabled)
					.on_click(cx.listener(move |this, _, _, cx| {
						this.save_remote_repository_settings(
							save_path.clone(),
							save_full_name.clone(),
							cx,
						);
					})),
			);

			controls = controls.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.gap_3()
					.px_3()
					.py_2p5()
					.border_t_1()
					.border_color(border_color)
					.child(
						div()
							.text_xs()
							.text_color(dim_color)
							.child("Synced via gh CLI · Access governed by Settings → Accounts."),
					)
					.child(footer_btns),
			);

			Some(gh_box.child(controls))
		}
		DetectedRepoProvider::GitLab { host, project_path } => {
			let glab = view.accounts_env.gitlab_cli.clone();
			let has_token = view
				.accounts_env
				.policies
				.iter()
				.any(|p| p.provider.eq_ignore_ascii_case("gitlab") && p.has_stored_token);
			let unlocked = (glab.installed && glab.authenticated) || has_token;
			let subtitle = if glab.installed && glab.authenticated {
				format!("Connected via glab CLI ({host})")
			} else if has_token {
				format!("Connected via OS-encrypted token ({host})")
			} else {
				"Locked · Sign in with glab or token in Settings → Accounts".to_string()
			};

			let fallback_key = format!("gl:{}", repo.path);
			if view.remote_settings_hydrated_for.as_deref() != Some(fallback_key.as_str()) {
				let def_branch = repo.current_branch.clone();
				view.remote_branch_input.update(cx, |st, cx| st.set_value(def_branch, window, cx));
				view.remote_settings_hydrated_for = Some(fallback_key);
			}

			let mut gl_box = section_box(
				"GitLab",
				&subtitle,
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);

			if !unlocked {
				gl_box = gl_box.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.border_t_1()
						.border_color(warn_color)
						.child(
							div()
								.text_xs()
								.text_color(warn_color)
								.child("Install glab CLI or add a GitLab token in Settings → Accounts to unlock GitLab project settings."),
						)
						.child(
							Button::new("gl-settings-open-accounts")
								.label("Settings → Accounts")
								.on_click(cx.listener(|this, _, _, cx| {
									this.open_settings_accounts(cx);
								})),
						),
				);
			}

			let disabled = !unlocked || view.remote_settings_saving;
			let vis = view.remote_visibility.clone();
			let save_path = repo.path.clone();
			let save_proj = project_path.clone();

			let gl_toggle = |id: &'static str, title: &'static str, checked: bool, on_toggle: Box<dyn Fn(&mut MainView, bool)>| {
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(div().text_xs().font_semibold().child(title))
					.child(
						Switch::new(id)
							.checked(checked)
							.disabled(disabled)
							.on_click(cx.listener(move |this, next: &bool, _, cx| {
								if !disabled {
									on_toggle(this, *next);
									cx.notify();
								}
							})),
					)
			};

			let controls = v_flex()
				.w_full()
				.when(!unlocked, |d| d.opacity(0.45))
				.child(kv_row("Project", &project_path, border_color, dim_color))
				.child(
					v_flex()
						.w_full()
						.gap_1p5()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(div().text_xs().font_semibold().child("Description"))
						.child(Input::new(&view.remote_desc_input).disabled(disabled)),
				)
				.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(
							v_flex()
								.flex_1()
								.gap_1()
								.child(div().text_xs().font_semibold().child("Default Branch"))
								.child(Input::new(&view.remote_branch_input).disabled(disabled)),
						)
						.child(
							v_flex()
								.gap_1()
								.child(div().text_xs().font_semibold().child("Visibility"))
								.child(
									h_flex()
										.gap_1()
										.child(
											Button::new("gl-vis-private")
												.label(if vis == "private" { "● Private" } else { "Private" })
												.disabled(disabled)
												.on_click(cx.listener(|this, _, _, cx| {
													this.remote_visibility = "private".to_string();
													cx.notify();
												})),
										)
										.child(
											Button::new("gl-vis-internal")
												.label(if vis == "internal" { "● Internal" } else { "Internal" })
												.disabled(disabled)
												.on_click(cx.listener(|this, _, _, cx| {
													this.remote_visibility = "internal".to_string();
													cx.notify();
												})),
										)
										.child(
											Button::new("gl-vis-public")
												.label(if vis == "public" { "● Public" } else { "Public" })
												.disabled(disabled)
												.on_click(cx.listener(|this, _, _, cx| {
													this.remote_visibility = "public".to_string();
													cx.notify();
												})),
										),
								),
						),
				)
				.child(gl_toggle("gl-issues", "Issues", view.remote_has_issues, Box::new(|this, v| this.remote_has_issues = v)))
				.child(gl_toggle("gl-mrs", "Merge Requests", view.remote_has_merge_requests, Box::new(|this, v| this.remote_has_merge_requests = v)))
				.child(gl_toggle("gl-wiki", "Wiki", view.remote_has_wiki, Box::new(|this, v| this.remote_has_wiki = v)))
				.child(gl_toggle("gl-squash", "Squash commits on merge by default", view.remote_allow_squash, Box::new(|this, v| this.remote_allow_squash = v)))
				.child(gl_toggle("gl-del-branch", "Remove source branch after merge", view.remote_delete_branch_on_merge, Box::new(|this, v| this.remote_delete_branch_on_merge = v)))
				.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(div().text_xs().text_color(dim_color).child("Synced via glab CLI · Access governed by Settings → Accounts."))
						.child(
							Button::new("gl-settings-save")
								.label(if view.remote_settings_saving { "Saving…" } else { "Save GitLab Settings" })
								.disabled(disabled)
								.on_click(cx.listener(move |this, _, _, cx| {
									this.save_gitlab_repository_settings(save_path.clone(), save_proj.clone(), cx);
								})),
						),
				);

			Some(gl_box.child(controls))
		}
		DetectedRepoProvider::GitBucket { host, full_name } => {
			let unlocked = view
				.accounts_env
				.policies
				.iter()
				.any(|p| p.provider.eq_ignore_ascii_case("gitbucket") && p.has_stored_token);
			let subtitle = if unlocked {
				format!("Connected via OS-encrypted token ({host})")
			} else {
				"Locked · Add a GitBucket access token in Settings → Accounts".to_string()
			};

			let fallback_key = format!("gb:{}", repo.path);
			if view.remote_settings_hydrated_for.as_deref() != Some(fallback_key.as_str()) {
				let def_branch = repo.current_branch.clone();
				view.remote_branch_input.update(cx, |st, cx| st.set_value(def_branch, window, cx));
				view.remote_settings_hydrated_for = Some(fallback_key);
			}

			let mut gb_box = section_box(
				"GitBucket",
				&subtitle,
				border_color,
				surface_bg,
				subtle_bg,
				dim_color,
			);

			if !unlocked {
				let token_host = host.clone();
				gb_box = gb_box.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.border_t_1()
						.border_color(warn_color)
						.child(
							div()
								.text_xs()
								.text_color(warn_color)
								.child("Connect a GitBucket access token via Mini or Settings → Accounts to unlock GitBucket settings."),
						)
						.child(
							Button::new("gb-settings-connect-token")
								.label("Connect Token")
								.on_click(cx.listener(move |_, _, _, cx| {
									crate::account_token_mini::open_account_token_mini_window(
										"gitbucket".to_string(),
										token_host.clone(),
										String::new(),
										cx,
									);
								})),
						),
				);
			}

			let disabled = !unlocked || view.remote_settings_saving;
			let is_private = view.remote_visibility == "private";
			let save_path = repo.path.clone();
			let save_host = host.clone();
			let save_name = full_name.clone();

			let gb_toggle = |id: &'static str, title: &'static str, checked: bool, on_toggle: Box<dyn Fn(&mut MainView, bool)>| {
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(div().text_xs().font_semibold().child(title))
					.child(
						Switch::new(id)
							.checked(checked)
							.disabled(disabled)
							.on_click(cx.listener(move |this, next: &bool, _, cx| {
								if !disabled {
									on_toggle(this, *next);
									cx.notify();
								}
							})),
					)
			};

			let controls = v_flex()
				.w_full()
				.when(!unlocked, |d| d.opacity(0.45))
				.child(kv_row("Repository", &full_name, border_color, dim_color))
				.child(
					v_flex()
						.w_full()
						.gap_1p5()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(div().text_xs().font_semibold().child("Description"))
						.child(Input::new(&view.remote_desc_input).disabled(disabled)),
				)
				.child(
					v_flex()
						.w_full()
						.gap_1p5()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(div().text_xs().font_semibold().child("Default Branch"))
						.child(Input::new(&view.remote_branch_input).disabled(disabled)),
				)
				.child(gb_toggle("gb-private", "Private repository", is_private, Box::new(|this, v| {
					this.remote_visibility = if v { "private".to_string() } else { "public".to_string() };
				})))
				.child(gb_toggle("gb-issues", "Issues", view.remote_has_issues, Box::new(|this, v| this.remote_has_issues = v)))
				.child(gb_toggle("gb-wiki", "Wiki", view.remote_has_wiki, Box::new(|this, v| this.remote_has_wiki = v)))
				.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.px_3()
						.py_2p5()
						.border_t_1()
						.border_color(border_color)
						.child(div().text_xs().text_color(dim_color).child("Uses OS-encrypted GitBucket access token."))
						.child(
							Button::new("gb-settings-save")
								.label(if view.remote_settings_saving { "Saving…" } else { "Save GitBucket Settings" })
								.disabled(disabled)
								.on_click(cx.listener(move |this, _, _, cx| {
									this.save_gitbucket_repository_settings(save_path.clone(), save_host.clone(), save_name.clone(), cx);
								})),
						),
				);

			Some(gb_box.child(controls))
		}
	}
}

/// Renders the Repository Actions tab listing all discovered workflows,
/// their trigger events, workflow_dispatch argument schemas, recent workflow runs,
/// re-run controls, and centered Mini Action Runner launchers.
fn render_actions_panel(
	view: &mut MainView,
	repo: &GitRepositoryInfo,
	dark: bool,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
	accent_color: Hsla,
	dim_color: Hsla,
	cx: &mut Context<MainView>,
) -> Div {
	let ok_color: Hsla = if dark { rgb(0x3fb950).into() } else { rgb(0x1a7f37).into() };
	let warn_color: Hsla = if dark { rgb(0xd29922).into() } else { rgb(0x9a6700).into() };
	let err_color: Hsla = if dark { rgb(0xf85149).into() } else { rgb(0xcf222e).into() };

	let refresh_path = repo.path.clone();
	let snapshot = view.repo_actions.clone();
	let wf_count = snapshot.as_ref().map(|a| a.workflows.len()).unwrap_or(0);
	let run_count = snapshot.as_ref().map(|a| a.runs.len()).unwrap_or(0);

	let mut root = v_flex().w_full().gap_3().child(
		h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.gap_3()
			.child(
				v_flex()
					.gap_0p5()
					.child(div().text_sm().font_semibold().child("Repository Actions & Workflows"))
					.child(div().text_xs().text_color(dim_color).child(format!(
						"{wf_count} workflow(s) · {run_count} recent run(s) · Run workflows with arguments in centered Mini UI"
					))),
			)
			.child(
				Button::new("actions-tab-refresh")
					.label(if view.repo_actions_loading { "Refreshing…" } else { "Refresh Actions" })
					.disabled(view.repo_actions_loading)
					.on_click(cx.listener(move |this, _, _, cx| {
						this.load_repository_actions(refresh_path.clone(), cx);
					})),
			),
	);

	if let Some(err) = snapshot.as_ref().and_then(|a| a.error.as_ref()) {
		root = root.child(
			div()
				.w_full()
				.px_3()
				.py_2()
				.bg(surface_bg)
				.border_1()
				.border_color(warn_color)
				.rounded(px(5.))
				.text_xs()
				.text_color(warn_color)
				.child(err.clone()),
		);
	}

	// Section 1: Workflows + full argument definitions
	let mut wf_box = section_box(
		"Workflows & Input Arguments",
		".github/workflows + gh workflow list",
		border_color,
		surface_bg,
		subtle_bg,
		dim_color,
	);

	if view.repo_actions_loading && snapshot.is_none() {
		wf_box = wf_box.child(empty_row("Loading workflows and runs…", dim_color));
	} else if let Some(snap) = &snapshot {
		if snap.workflows.is_empty() {
			wf_box = wf_box.child(empty_row(
				"No workflows found in .github/workflows/ or via gh workflow list.",
				dim_color,
			));
		} else {
			for (idx, wf) in snap.workflows.iter().enumerate() {
				let run_repo_path = repo.path.clone();
				let run_wf_file = wf.file_name.clone();
				let run_branch = repo.current_branch.clone();
				let triggers_text = if wf.triggers.is_empty() {
					wf.state.clone()
				} else {
					format!("{} · on: {}", wf.state, wf.triggers.join(", "))
				};

				let mut wf_btns = h_flex().items_center().gap_1p5();
				if wf.supports_dispatch || snap.gh_available {
					wf_btns = wf_btns.child(
						Button::new(("wf-run-mini", idx as u64))
							.label(if wf.inputs.is_empty() {
								"Run Workflow…"
							} else {
								"Run with Args…"
							})
							.on_click(cx.listener(move |this, _, _, cx| {
								this.open_action_run_mini(
									run_repo_path.clone(),
									run_wf_file.clone(),
									run_branch.clone(),
									cx,
								);
							})),
					);
				}
				if let Some(url) = wf.html_url.clone() {
					wf_btns = wf_btns.child(
						Button::new(("wf-open-url", idx as u64))
							.label("Open")
							.on_click(cx.listener(move |this, _, _, cx| {
								if let Err(err) = open_external_url(&url) {
									this.repo_operation_status = Some(err);
									cx.notify();
								}
							})),
					);
				}

				let mut wf_row = v_flex()
					.w_full()
					.px_3()
					.py_2p5()
					.gap_1p5()
					.border_t_1()
					.border_color(border_color)
					.child(
						h_flex()
							.w_full()
							.items_center()
							.justify_between()
							.gap_3()
							.child(
								v_flex()
									.min_w_0()
									.flex_1()
									.gap_0p5()
									.child(
										h_flex()
											.items_center()
											.gap_2()
											.child(div().text_xs().font_semibold().child(wf.name.clone()))
											.child(div().text_xs().text_color(dim_color).child(wf.path.clone())),
									)
									.child(div().text_xs().text_color(dim_color).child(triggers_text)),
							)
							.child(wf_btns),
					);

				if !wf.inputs.is_empty() {
					let mut args_list = v_flex()
						.w_full()
						.pl_3()
						.pt_1()
						.gap_1()
						.border_l_2()
						.border_color(accent_color);
					for inp in &wf.inputs {
						let mut parts = vec![inp.input_type.clone()];
						if inp.required {
							parts.push("required".to_string());
						}
						if let Some(def) = &inp.default {
							parts.push(format!("default={def}"));
						}
						if !inp.options.is_empty() {
							parts.push(format!("options=[{}]", inp.options.join(", ")));
						}
						let mut line = h_flex()
							.flex_wrap()
							.items_center()
							.gap_2()
							.text_xs()
							.child(div().font_semibold().child(inp.name.clone()))
							.child(div().text_color(dim_color).child(parts.join(" · ")));
						if let Some(desc) = &inp.description {
							line = line.child(div().text_color(dim_color).child(format!("— {desc}")));
						}
						args_list = args_list.child(line);
					}
					wf_row = wf_row.child(args_list);
				}

				wf_box = wf_box.child(wf_row);
			}
		}
	}

	// Section 2: Recent Workflow Runs
	let mut runs_box = section_box(
		"Recent Workflow Runs",
		"gh run list --limit 20",
		border_color,
		surface_bg,
		subtle_bg,
		dim_color,
	);

	if let Some(snap) = &snapshot {
		if snap.runs.is_empty() {
			runs_box = runs_box.child(empty_row(
				"No recent workflow runs returned.",
				dim_color,
			));
		} else {
			for (idx, run) in snap.runs.iter().enumerate() {
				let conclusion = run.conclusion.as_deref().unwrap_or(run.status.as_str());
				let state_color = match conclusion {
					"success" => ok_color,
					"failure" | "timed_out" | "action_required" => err_color,
					"in_progress" | "queued" | "pending" | "waiting" => warn_color,
					_ => dim_color,
				};
				let run_num = run
					.run_number
					.map(|n| format!("#{n}"))
					.unwrap_or_else(|| format!("#{}", run.database_id));
				let meta = format!(
					"{} · {} · {} · {} · {}",
					run.workflow_name, run_num, run.head_branch, run.event, run.created_at
				);

				let rerun_path = repo.path.clone();
				let run_id = run.database_id;
				let open_url = run.url.clone();

				let mut run_btns = h_flex().items_center().gap_1p5();
				if conclusion == "failure" {
					let rf_path = repo.path.clone();
					run_btns = run_btns.child(
						Button::new(("run-rerun-failed", idx as u64))
							.label("Re-run Failed")
							.disabled(view.repo_actions_busy)
							.on_click(cx.listener(move |this, _, _, cx| {
								this.rerun_repository_workflow(rf_path.clone(), run_id, true, cx);
							})),
					);
				}
				run_btns = run_btns
					.child(
						Button::new(("run-rerun", idx as u64))
							.label("Re-run")
							.disabled(view.repo_actions_busy)
							.on_click(cx.listener(move |this, _, _, cx| {
								this.rerun_repository_workflow(rerun_path.clone(), run_id, false, cx);
							})),
					)
					.when(!open_url.is_empty(), |row| {
						row.child(
							Button::new(("run-open", idx as u64))
								.label("Open")
								.on_click(cx.listener(move |this, _, _, cx| {
									if let Err(err) = open_external_url(&open_url) {
										this.repo_operation_status = Some(err);
										cx.notify();
									}
								})),
						)
					});

				runs_box = runs_box.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.border_t_1()
						.border_color(border_color)
						.child(
							v_flex()
								.min_w_0()
								.flex_1()
								.gap_0p5()
								.child(
									h_flex()
										.items_center()
										.gap_2()
										.child(
											div()
												.w(px(7.))
												.h(px(7.))
												.rounded_full()
												.bg(state_color),
										)
										.child(div().text_xs().font_semibold().child(run.display_title.clone()))
										.child(div().text_xs().font_semibold().text_color(state_color).child(conclusion.to_string())),
								)
								.child(div().text_xs().text_color(dim_color).child(meta)),
						)
						.child(run_btns),
				);
			}
		}
	} else {
		runs_box = runs_box.child(empty_row("Loading recent runs…", dim_color));
	}

	root.child(wf_box).child(runs_box)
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


#[allow(clippy::too_many_arguments)]
fn render_analytics_panel(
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
	let ipc = view.detail_ipc.as_ref();
	let commits = ipc
		.and_then(|res| res.commits.as_ref().map(|page| page.commits.as_slice()))
		.unwrap_or(repo.commits.as_slice());

	// 1. Commit Activity Graph grouped by date (YYYY-MM-DD)
	let mut day_counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
	for c in commits {
		let day = chrono::DateTime::<chrono::Utc>::from_timestamp(c.timestamp, 0).map(|dt| dt.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "unknown".to_string());
		*day_counts.entry(day).or_insert(0) += 1;
	}

	let recent_days: Vec<(String, usize)> = day_counts
		.into_iter()
		.rev()
		.take(14)
		.collect::<Vec<_>>()
		.into_iter()
		.rev()
		.collect();
	let max_day_commits = recent_days.iter().map(|(_, c)| *c).max().unwrap_or(1).max(1);
	let bar_color: Hsla = if dark { rgb(0x3fb950).into() } else { rgb(0x0284c7).into() };

	let mut graph_bars = h_flex().w_full().h(px(136.)).items_end().gap_2().px_3().pt_4().pb_2();
	if recent_days.is_empty() {
		graph_bars = graph_bars.child(
			div()
				.text_xs()
				.text_color(dim_color)
				.child("Commit history is still loading or empty."),
		);
	} else {
		for (day, count) in &recent_days {
			let ratio = (*count as f32 / max_day_commits as f32).clamp(0.08, 1.0);
			let bar_h = (ratio * 84.0).max(8.0);
			let short_day = day.get(5..10).unwrap_or(day.as_str()).to_string();
			graph_bars = graph_bars.child(
				v_flex()
					.flex_1()
					.items_center()
					.justify_end()
					.gap_1()
					.child(div().text_xs().text_color(dim_color).child(count.to_string()))
					.child(div().w_full().max_w(px(28.)).h(px(bar_h)).rounded_t(px(4.)).bg(bar_color))
					.child(div().text_xs().text_color(dim_color).child(short_day)),
			);
		}
	}

	let graph_box = section_box(
		"Commit Activity",
		"Recent active days",
		border_color,
		surface_bg,
		subtle_bg,
		dim_color,
	)
	.child(div().border_t_1().border_color(border_color).child(graph_bars));

	// 2. Top Contributors with share bars
	let mut contrib_box = section_box(
		"Top Contributors",
		"Ranked by commit count",
		border_color,
		surface_bg,
		subtle_bg,
		dim_color,
	);
	let authors = ipc
		.and_then(|res| res.authors.as_deref())
		.unwrap_or(&[]);
	if authors.is_empty() {
		contrib_box = contrib_box.child(empty_row("Contributor metrics load with repository history.", dim_color));
	} else {
		let total_commits: usize = authors.iter().map(|a| a.commit_count).sum::<usize>().max(1);
		for author in authors.iter().take(8) {
			let pct = (author.commit_count as f32 / total_commits as f32 * 100.0).round() as usize;
			let bar_w = (author.commit_count as f32 / total_commits as f32 * 160.0).clamp(8.0, 160.0);
			contrib_box = contrib_box.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.gap_3()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(
						v_flex()
							.min_w_0()
							.flex_1()
							.gap_0p5()
							.child(div().text_xs().font_semibold().child(author.name.clone()))
							.child(div().text_xs().text_color(dim_color).child(author.email.clone())),
					)
					.child(
						h_flex()
							.items_center()
							.gap_2p5()
							.child(
								div()
									.w(px(160.))
									.h(px(6.))
									.rounded_full()
									.bg(subtle_bg)
									.child(div().w(px(bar_w)).h_full().rounded_full().bg(accent_color)),
							)
							.child(
								div()
									.w(px(92.))
									.text_xs()
									.text_color(dim_color)
									.child(format!("{} ({}%)", author.commit_count, pct)),
							),
					),
			);
		}
	}

	// 3. Deployments & Releases (cross-provider runs)
	let mut deploy_box = section_box(
		"Deployments & Releases",
		"Cross-provider runs & releases",
		border_color,
		surface_bg,
		subtle_bg,
		dim_color,
	);
	let deploy_runs: Vec<_> = view
		.repo_actions
		.as_ref()
		.map(|a| {
			a.runs
				.iter()
				.filter(|r| {
					let lower = format!("{} {}", r.workflow_name, r.display_title).to_ascii_lowercase();
					lower.contains("deploy") || lower.contains("release") || lower.contains("publish") || lower.contains("build")
				})
				.take(6)
				.collect::<Vec<_>>()
		})
		.unwrap_or_default();

	if deploy_runs.is_empty() {
		deploy_box = deploy_box.child(empty_row(
			"No provider deployment/release runs cached yet. Open the Actions tab or Refresh to sync.",
			dim_color,
		));
	} else {
		for run in deploy_runs {
			let status_label = run
				.conclusion
				.clone()
				.filter(|c| !c.is_empty())
				.unwrap_or_else(|| run.status.clone());
			let status_col: Hsla = match status_label.to_ascii_lowercase().as_str() {
				"success" => if dark { rgb(0x3fb950).into() } else { rgb(0x1a7f37).into() },
				"failure" => if dark { rgb(0xf85149).into() } else { rgb(0xcf222e).into() },
				_ => dim_color,
			};
			deploy_box = deploy_box.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.gap_3()
					.px_3()
					.py_2()
					.border_t_1()
					.border_color(border_color)
					.child(
						v_flex()
							.min_w_0()
							.flex_1()
							.gap_0p5()
							.child(div().text_xs().font_semibold().truncate().child(run.workflow_name.clone()))
							.child(div().text_xs().text_color(dim_color).truncate().child(format!(
								"{} · {}",
								run.head_branch, run.display_title
							))),
					)
					.child(div().text_xs().font_semibold().text_color(status_col).child(status_label)),
			);
		}
	}

	let _ = cx;
	v_flex()
		.w_full()
		.gap_3()
		.child(graph_box)
		.child(
			h_flex()
				.w_full()
				.items_start()
				.gap_3()
				.child(div().flex_1().child(contrib_box))
				.child(div().flex_1().child(deploy_box)),
		)
}
