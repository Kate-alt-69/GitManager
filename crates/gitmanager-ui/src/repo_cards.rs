//! Pill-free, dynamic-height Repository Cards and search/filter toolbar for GPUI.
//!
//! Layout matches the approved HTML prototype:
//! - Header: Default repo icon + highlighted `<user> / <repo-name>` + clickable `CI <bubble>`.
//! - State: Active branch name directly (click to toggle Default vs Local when they differ)
//!   plus modified count and active TaskManager task (matched by exact `disk_path`).
//! - Path: Monospace local path.
//! - Footer: 8-char commit SHA + commit summary + date, bottom-right multi-provider icon
//!   (GitHub, GitLab, Bitbucket, Generic Remote, or Local Computer), and hover-revealed
//!   quick actions (`View Local Commits`, `Open`, `Pull`, `Mini`).

use crate::icons::{
	ci_results_url, display_path, open_external_url, render_ci_bubble, render_provider_icon,
	render_repo_icon, render_ring_spinner, CiState, RepoProvider,
};
use crate::main_view::{element_key, MainView};
use crate::server::WorkspaceStore;
use crash_helper::TaskManagerSnapshot;
use gitmanager_core::models::{CommitNode, GitRepositoryInfo};
use gpui_kit::component::{
	button::Button, h_flex, input::Input, v_flex, ActiveTheme as _, StyledExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
	ease_out_quint, Animation, AnimationExt as _, InteractiveElement as _, ParentElement as _,
	SharedString, StatefulInteractiveElement as _, Styled as _, *,
};
use std::collections::HashSet;
use std::time::Duration;

/// Filter for repository remote/local linkage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceFilter {
	All,
	Remote,
	Local,
}

impl SourceFilter {
	pub fn label(self) -> &'static str {
		match self {
			Self::All => "All Sources",
			Self::Remote => "Remote",
			Self::Local => "Local Only",
		}
	}

	pub fn next(self) -> Self {
		match self {
			Self::All => Self::Remote,
			Self::Remote => Self::Local,
			Self::Local => Self::All,
		}
	}
}

/// Filter for hosting provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderFilter {
	All,
	GitHub,
	GitLab,
	Bitbucket,
	Local,
}

impl ProviderFilter {
	pub fn label(self) -> &'static str {
		match self {
			Self::All => "All Providers",
			Self::GitHub => "GitHub",
			Self::GitLab => "GitLab",
			Self::Bitbucket => "Bitbucket",
			Self::Local => "Local",
		}
	}

	pub fn next(self) -> Self {
		match self {
			Self::All => Self::GitHub,
			Self::GitHub => Self::GitLab,
			Self::GitLab => Self::Bitbucket,
			Self::Bitbucket => Self::Local,
			Self::Local => Self::All,
		}
	}

	pub fn matches(self, provider: RepoProvider) -> bool {
		match self {
			Self::All => true,
			Self::GitHub => provider == RepoProvider::GitHub,
			Self::GitLab => provider == RepoProvider::GitLab,
			Self::Bitbucket => provider == RepoProvider::Bitbucket,
			Self::Local => provider == RepoProvider::Local,
		}
	}
}

/// Grid (2-column dynamic natural-height packing) vs List layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardLayout {
	Grid,
	List,
}

/// Sort order for the Repositories view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoSortMode {
	NameAsc,
	LatestCommitted,
	ModifiedFirst,
}

impl RepoSortMode {
	pub fn label(self) -> &'static str {
		match self {
			Self::NameAsc => "A–Z",
			Self::LatestCommitted => "Latest Committed",
			Self::ModifiedFirst => "Modified First",
		}
	}
}

/// Lightweight, panic-free pattern matcher supporting glob/regex syntax:
/// `|` alternation, `^` start anchor, `$` end anchor, `.` any char, `*` / `.*` wildcard, `?` single char.
fn matches_pattern(pattern: &str, haystack: &str) -> bool {
	let pat = pattern.trim().to_ascii_lowercase();
	if pat.is_empty() {
		return true;
	}
	let text = haystack.to_ascii_lowercase();
	pat.split('|').any(|branch| {
		if branch.is_empty() {
			return false;
		}
		let anchored_start = branch.starts_with('^');
		let anchored_end = branch.ends_with('$');
		let core = branch
			.trim_start_matches('^')
			.trim_end_matches('$');
		let normalized = core.replace(".*", "*");
		let wildcard = match (anchored_start, anchored_end) {
			(true, true) => normalized,
			(true, false) => format!("{normalized}*"),
			(false, true) => format!("*{normalized}"),
			(false, false) => format!("*{normalized}*"),
		};
		wildcard_match(wildcard.as_bytes(), text.as_bytes())
	})
}

fn wildcard_match(pat: &[u8], text: &[u8]) -> bool {
	let (mut pi, mut ti) = (0usize, 0usize);
	let mut star_idx: Option<usize> = None;
	let mut match_idx = 0usize;
	while ti < text.len() {
		if pi < pat.len() && (pat[pi] == b'?' || pat[pi] == b'.' || pat[pi] == text[ti]) {
			pi += 1;
			ti += 1;
		} else if pi < pat.len() && pat[pi] == b'*' {
			star_idx = Some(pi);
			match_idx = ti;
			pi += 1;
		} else if let Some(star) = star_idx {
			pi = star + 1;
			match_idx += 1;
			ti = match_idx;
		} else {
			return false;
		}
	}
	while pi < pat.len() && pat[pi] == b'*' {
		pi += 1;
	}
	pi == pat.len()
}

/// Evaluates structured search tokens (`owner:`, `commit:`, `pattern:`, `branch:`,
/// `provider:`, `is:dirty`, `is:clean`, `has:remote`, `has:local`) plus free text.
fn matches_smart_query(repo: &GitRepositoryInfo, query: &str) -> bool {
	if query.is_empty() {
		return true;
	}
	let owner = display_owner(repo).to_ascii_lowercase();
	let name = repo.name.to_ascii_lowercase();
	let branch = repo.current_branch.to_ascii_lowercase();
	let default_br = default_branch_name(repo).to_ascii_lowercase();
	let path = repo.path.to_ascii_lowercase();
	let provider = RepoProvider::from_repo(repo).label().to_ascii_lowercase();
	let latest_sha = repo
		.commits
		.first()
		.map(short_sha_8)
		.unwrap_or_default()
		.to_ascii_lowercase();
	let latest_full_sha = repo
		.commits
		.first()
		.map(|c| c.oid.to_ascii_lowercase())
		.unwrap_or_default();
	let latest_msg = repo
		.commits
		.first()
		.map(|c| c.summary.to_ascii_lowercase())
		.unwrap_or_default();

	for raw_token in query.split_whitespace() {
		let token = raw_token.trim();
		if token.is_empty() {
			continue;
		}
		if let Some(val) = token.strip_prefix("owner:") {
			if !val.is_empty() && !owner.contains(val) {
				return false;
			}
		} else if let Some(val) = token.strip_prefix("commit:") {
			if !val.is_empty()
				&& !latest_sha.contains(val)
				&& !latest_full_sha.contains(val)
				&& !latest_msg.contains(val)
			{
				return false;
			}
		} else if let Some(val) = token.strip_prefix("pattern:") {
			if !val.is_empty() {
				let combined = format!("{owner}/{name} {branch} {path} {latest_sha} {latest_msg}");
				if !matches_pattern(val, &combined)
					&& !matches_pattern(val, &name)
					&& !matches_pattern(val, &format!("{owner}/{name}"))
				{
					return false;
				}
			}
		} else if let Some(val) = token.strip_prefix("branch:") {
			if !val.is_empty() && !branch.contains(val) && !default_br.contains(val) {
				return false;
			}
		} else if let Some(val) = token.strip_prefix("provider:") {
			if !val.is_empty() && !provider.contains(val) {
				return false;
			}
		} else if let Some(val) = token.strip_prefix("is:") {
			match val {
				"dirty" | "modified" => {
					if repo.dirty_files_count == 0 {
						return false;
					}
				}
				"clean" => {
					if repo.dirty_files_count > 0 {
						return false;
					}
				}
				"local" => {
					if repo.has_remote {
						return false;
					}
				}
				"remote" => {
					if !repo.has_remote {
						return false;
					}
				}
				_ => {}
			}
		} else {
			let matched = name.contains(token)
				|| owner.contains(token)
				|| branch.contains(token)
				|| path.contains(token)
				|| latest_sha.contains(token)
				|| latest_msg.contains(token);
			if !matched {
				return false;
			}
		}
	}
	true
}

/// Resolves the display owner for `<user> / <repo-name>`.
pub fn display_owner(repo: &GitRepositoryInfo) -> String {
	if let Some(remote_owner) = repo
		.remotes
		.iter()
		.find_map(|remote| remote.owner.as_deref().map(str::trim).filter(|s| !s.is_empty()))
	{
		return remote_owner.to_string();
	}
	let owner = repo.owner_name.trim();
	if !owner.is_empty() && !owner.eq_ignore_ascii_case("unknown") {
		return owner.to_string();
	}
	if repo.has_remote {
		RepoProvider::from_repo(repo).label().to_lowercase()
	} else {
		"local".to_string()
	}
}

/// Resolves the default branch name from indexed branches, falling back to `current_branch`.
pub fn default_branch_name(repo: &GitRepositoryInfo) -> &str {
	repo.branches
		.iter()
		.find(|branch| branch.is_default)
		.map(|branch| branch.name.as_str())
		.or_else(|| {
			repo.branches
				.iter()
				.find(|branch| branch.name == "main" || branch.name == "master")
				.map(|branch| branch.name.as_str())
		})
		.unwrap_or_else(|| {
			if repo.current_branch.is_empty() {
				"main"
			} else {
				repo.current_branch.as_str()
			}
		})
}

/// Returns an 8-character short SHA for a commit.
pub fn short_sha_8(commit: &CommitNode) -> String {
	let source = if commit.oid.len() >= 8 {
		&commit.oid
	} else {
		&commit.short_oid
	};
	source.chars().take(8).collect()
}

/// Matches active/queued TaskManager work strictly by normalized `disk_path`.
fn active_task_for_repo(
	tasks: &TaskManagerSnapshot,
	repo_path: &str,
) -> Option<String> {
	let target = repo_path.replace('\\', "/").to_ascii_lowercase();
	tasks
		.groups
		.iter()
		.find(|group| group.disk_path.replace('\\', "/").to_ascii_lowercase() == target)
		.and_then(|group| {
			group
				.tasks
				.iter()
				.find(|task| task.status == "running" || task.status == "queued")
		})
		.map(|task| {
			if task.progress > 0 {
				format!("{} · {}%", task.title, task.progress)
			} else {
				task.title.clone()
			}
		})
}

/// Derives the card's CI indicator state from active tasks and repo status.
pub fn derive_ci_state(
	repo: &GitRepositoryInfo,
	tasks: Option<&TaskManagerSnapshot>,
) -> CiState {
	if let Some(tasks) = tasks {
		if active_task_for_repo(tasks, &repo.path).is_some() {
			return CiState::Pending;
		}
		let target = repo.path.replace('\\', "/").to_ascii_lowercase();
		if tasks.groups.iter().any(|group| {
			group.disk_path.replace('\\', "/").to_ascii_lowercase() == target
				&& group.tasks.iter().any(|task| task.status == "failed")
		}) {
			return CiState::Failed;
		}
	}
	CiState::Done
}

/// Renders the repository search/filter bar and dynamic-height card collection.
pub fn render_repository_cards_view(
	view: &mut MainView,
	store: &WorkspaceStore,
	cx: &mut Context<MainView>,
) -> Div {
	let dark = view.theme_dark;
	let border_color = cx.theme().border;

	let search_query = view.repository_filter.read(cx).value().trim().to_ascii_lowercase();
	let source_filter = view.source_filter;
	let provider_filter = view.provider_filter;
	let layout = view.card_layout;
	let sort_mode = view.repo_sort;
	let presets_open = view.search_presets_open;
	let anim_gen = view.search_presets_anim_gen;
	let surface_bg = cx.theme().colors.group_box;
	let subtle_bg = cx.theme().secondary;
	let dim_color = cx.theme().muted_foreground;
	let accent_color: Hsla = if dark { rgb(0xf06d2f).into() } else { rgb(0xd9571d).into() };

	let mut search_anchor = div()
		.relative()
		.w(px(360.))
		.child(Input::new(&view.repository_filter));

	// Floating animated sliding Search Presets dropdown (overlays cards cleanly without pushing layout)
	if presets_open {
		let mut live_owners: Vec<String> = Vec::new();
		let mut live_branches: Vec<String> = Vec::new();
		if let Some(snap) = &store.snapshot {
			for repo in &snap.repositories.repositories {
				let owner = display_owner(repo);
				if !owner.is_empty() && !live_owners.iter().any(|o| o.eq_ignore_ascii_case(&owner)) && live_owners.len() < 4 {
					live_owners.push(owner);
				}
				let br = repo.current_branch.trim().to_string();
				if !br.is_empty() && !live_branches.iter().any(|b| b == &br) && live_branches.len() < 4 {
					live_branches.push(br);
				}
			}
		}

		let operator_presets: [(&str, &str, &str); 6] = [
			("owner:", "owner:<name>", "Filter by repository owner"),
			("commit:", "commit:<8sha|msg>", "Match commit SHA or message"),
			("pattern:", "pattern:<regex>", "Glob / regex path or name"),
			("branch:", "branch:<name>", "Match active or default branch"),
			("is:dirty", "is:dirty", "Only repos with uncommitted edits"),
			("is:clean", "is:clean", "Only clean working trees"),
		];

		let header = h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.px_3()
			.py_1p5()
			.border_b_1()
			.border_color(border_color)
			.bg(subtle_bg)
			.child(
				div()
					.text_xs()
					.font_semibold()
					.text_color(dim_color)
					.child("Search Presets & Operators"),
			)
			.child(
				div()
					.id("search-preset-close-x")
					.cursor_pointer()
					.px_1p5()
					.rounded(px(3.))
					.text_xs()
					.text_color(dim_color)
					.hover(move |s| s.bg(surface_bg).text_color(accent_color))
					.on_click(cx.listener(|this, _, _, cx| {
						this.search_presets_open = false;
						cx.notify();
					}))
					.child("×"),
			);

		let mut panel = v_flex()
			.w(px(460.))
			.bg(surface_bg)
			.border_1()
			.border_color(border_color)
			.rounded(px(6.))
			.shadow_lg()
			.occlude()
			.child(header);

		// Live indexed quick-fill row (real owners & branches from workspace)
		if !live_owners.is_empty() || !live_branches.is_empty() {
			let mut quick_row = h_flex()
				.w_full()
				.flex_wrap()
				.items_center()
				.gap_1()
				.px_3()
				.py_2()
				.border_b_1()
				.border_color(border_color);
			for (idx, owner) in live_owners.into_iter().enumerate() {
				let token = format!("owner:{owner}");
				let label = token.clone();
				quick_row = quick_row.child(
					div()
						.id(("search-live-owner", idx as u64))
						.cursor_pointer()
						.px_1p5()
						.py_0p5()
						.rounded(px(3.))
						.border_1()
						.border_color(border_color)
						.bg(subtle_bg)
						.text_xs()
						.text_color(cx.theme().foreground)
						.hover(move |s| s.border_color(accent_color))
						.on_click(cx.listener(move |this, _, window, cx| {
							this.insert_search_token(&token, window, cx);
						}))
						.child(label),
				);
			}
			for (idx, br) in live_branches.into_iter().enumerate() {
				let token = format!("branch:{br}");
				let label = token.clone();
				quick_row = quick_row.child(
					div()
						.id(("search-live-branch", idx as u64))
						.cursor_pointer()
						.px_1p5()
						.py_0p5()
						.rounded(px(3.))
						.border_1()
						.border_color(border_color)
						.bg(subtle_bg)
						.text_xs()
						.text_color(dim_color)
						.hover(move |s| s.border_color(accent_color))
						.on_click(cx.listener(move |this, _, window, cx| {
							this.insert_search_token(&token, window, cx);
						}))
						.child(label),
				);
			}
			panel = panel.child(quick_row);
		}

		// Structured vertical operator rows
		let mut ops_list = v_flex().w_full().py_1();
		for (idx, (token, label, hint)) in operator_presets.into_iter().enumerate() {
			let tok = token.to_string();
			ops_list = ops_list.child(
				h_flex()
					.id(("search-op-preset", idx as u64))
					.cursor_pointer()
					.w_full()
					.items_center()
					.justify_between()
					.gap_3()
					.px_3()
					.py_1()
					.hover(move |s| s.bg(subtle_bg))
					.on_click(cx.listener(move |this, _, window, cx| {
						this.insert_search_token(&tok, window, cx);
					}))
					.child(
						div()
							.text_xs()
							.font_semibold()
							.text_color(accent_color)
							.child(label),
					)
					.child(
						div()
							.text_xs()
							.text_color(dim_color)
							.child(hint),
					),
			);
		}
		panel = panel.child(ops_list);

		// Footer with quick sort views + clear
		let sort_presets: [(RepoSortMode, &str); 3] = [
			(RepoSortMode::LatestCommitted, "Latest"),
			(RepoSortMode::ModifiedFirst, "Modified"),
			(RepoSortMode::NameAsc, "A–Z"),
		];
		let footer = h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.gap_2()
			.px_3()
			.py_2()
			.border_t_1()
			.border_color(border_color)
			.bg(subtle_bg)
			.child(
				h_flex()
					.items_center()
					.gap_1()
					.child(div().text_xs().text_color(dim_color).mr_1().child("Sort:"))
					.children(sort_presets.into_iter().enumerate().map(|(idx, (mode, label))| {
						let active = sort_mode == mode;
						div()
							.id(("search-sort-preset", idx as u64))
							.cursor_pointer()
							.px_2()
							.py_0p5()
							.rounded(px(3.))
							.border_1()
							.border_color(if active { accent_color } else { border_color })
							.bg(if active { surface_bg } else { transparent_black() })
							.text_xs()
							.font_medium()
							.text_color(if active { accent_color } else { cx.theme().foreground })
							.on_click(cx.listener(move |this, _, _, cx| {
								this.repo_sort = mode;
								cx.notify();
							}))
							.child(label)
					})),
			)
			.child(
				Button::new("search-preset-clear")
					.label("Clear")
					.on_click(cx.listener(|this, _, window, cx| {
						this.repository_filter.update(cx, |input, cx| {
							input.set_value("", window, cx);
						});
						this.source_filter = SourceFilter::All;
						this.provider_filter = ProviderFilter::All;
						this.repo_sort = RepoSortMode::NameAsc;
						cx.notify();
					})),
			);

		let animated_panel = panel.child(footer).with_animation(
			("search-presets-slide", anim_gen),
			Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
			|el, delta| {
				el.max_h(px(delta * 380.0))
					.overflow_hidden()
					.opacity(delta)
			},
		);

		search_anchor = search_anchor.child(
			div()
				.absolute()
				.top(px(36.))
				.left(px(0.))
				.child(deferred(animated_panel).with_priority(40)),
		);
	}

	let toolbar = h_flex()
		.w_full()
		.flex_wrap()
		.items_center()
		.justify_between()
		.gap_2()
		.pb_2p5()
		.border_b_1()
		.border_color(border_color)
		.child(
			h_flex()
				.flex_1()
				.min_w(px(260.))
				.items_center()
				.gap_2()
				.child(search_anchor)
				.child(
					Button::new("repo-filter-source")
						.label(source_filter.label())
						.on_click(cx.listener(|this, _, _, cx| {
							this.source_filter = this.source_filter.next();
							cx.notify();
						})),
				)
				.child(
					Button::new("repo-filter-provider")
						.label(provider_filter.label())
						.on_click(cx.listener(|this, _, _, cx| {
							this.provider_filter = this.provider_filter.next();
							cx.notify();
						})),
				),
		)
		.child(
			h_flex()
				.items_center()
				.gap_2()
				.child(
					Button::new("repo-layout-toggle")
						.label(if layout == CardLayout::Grid {
							"Grid"
						} else {
							"List"
						})
						.on_click(cx.listener(|this, _, _, cx| {
							this.card_layout = if this.card_layout == CardLayout::Grid {
								CardLayout::List
							} else {
								CardLayout::Grid
							};
							cx.notify();
						})),
				)
				.child(
					Button::new("repo-rescan-index")
						.label("Rescan")
						.on_click(cx.listener(|this, _, _, cx| {
							this.request_scan(cx);
						})),
				)
				.child(view.render_alerts_button(store, cx)),
		);

	let mut root = v_flex().w_full().gap_2p5().child(toolbar);

	let Some(snapshot) = &store.snapshot else {
		if store.loading {
			let loading_box = h_flex()
				.w_full()
				.items_center()
				.justify_center()
				.py_8()
				.border_1()
				.border_color(border_color)
				.rounded(px(5.))
				.child(render_ring_spinner("repo-list-loading-ring", 28.0, dark, Some("Loading repositories…")));
			return root.child(loading_box);
		}
		return root.child(
			div()
				.text_sm()
				.text_color(cx.theme().muted_foreground)
				.child(
					store
						.error
						.clone()
						.unwrap_or_else(|| "Waiting for gitmanager.server workspace snapshot…".to_string()),
				),
		);
	};

	let show_deps = snapshot.preferences.show_dependency_repositories;
	let dep_ids: HashSet<&str> = snapshot
		.repositories
		.dependency_repo_ids
		.iter()
		.map(String::as_str)
		.collect();

	let mut filtered: Vec<&GitRepositoryInfo> = snapshot
		.repositories
		.repositories
		.iter()
		.filter(|repo| {
			if !show_deps && dep_ids.contains(repo.id.as_str()) {
				return false;
			}
			match source_filter {
				SourceFilter::All => {}
				SourceFilter::Remote if !repo.has_remote => return false,
				SourceFilter::Local if repo.has_remote => return false,
				_ => {}
			}
			let provider = RepoProvider::from_repo(repo);
			if !provider_filter.matches(provider) {
				return false;
			}
			matches_smart_query(repo, &search_query)
		})
		.collect();

	match sort_mode {
		RepoSortMode::NameAsc => {
			filtered.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
		}
		RepoSortMode::LatestCommitted => {
			filtered.sort_by(|a, b| {
				let ta = a.commits.first().map(|c| c.timestamp).unwrap_or(0);
				let tb = b.commits.first().map(|c| c.timestamp).unwrap_or(0);
				tb.cmp(&ta)
					.then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
			});
		}
		RepoSortMode::ModifiedFirst => {
			filtered.sort_by(|a, b| {
				b.dirty_files_count
					.cmp(&a.dirty_files_count)
					.then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
			});
		}
	}

	let count_line = h_flex()
		.items_center()
		.justify_between()
		.text_xs()
		.text_color(cx.theme().muted_foreground)
		.child(format!(
			"{} shown · {} indexed ({} remote, {} local) · Sort: {}",
			filtered.len(),
			snapshot.repositories.repositories.len(),
			snapshot.repositories.remote_count,
			snapshot.repositories.local_only_count,
			sort_mode.label()
		));
	root = root.child(count_line);

	if filtered.is_empty() {
		return root.child(
			div()
				.p_4()
				.border_1()
				.border_color(border_color)
				.rounded(px(5.))
				.text_sm()
				.text_color(cx.theme().muted_foreground)
				.child("No repositories match the current filter."),
		);
	}

	if layout == CardLayout::List {
		let mut col = v_flex().w_full().gap_2();
		for repo in filtered {
			col = col.child(render_single_repo_card(
				view,
				repo,
				&snapshot.tasks,
				dark,
				cx,
			));
		}
		return root.child(col);
	}

	// Dynamic natural-height 2-column masonry packing: shorter cards (e.g. clean repos)
	// never stretch to match taller neighbors in the other column.
	let mut left_col = v_flex().flex_1().min_w_0().gap_3();
	let mut right_col = v_flex().flex_1().min_w_0().gap_3();
	for (index, repo) in filtered.into_iter().enumerate() {
		let card = render_single_repo_card(view, repo, &snapshot.tasks, dark, cx);
		if index % 2 == 0 {
			left_col = left_col.child(card);
		} else {
			right_col = right_col.child(card);
		}
	}

	root.child(
		h_flex()
			.w_full()
			.items_start()
			.gap_3()
			.child(left_col)
			.child(right_col),
	)
}

fn render_single_repo_card(
	view: &MainView,
	repo: &GitRepositoryInfo,
	tasks: &TaskManagerSnapshot,
	dark: bool,
	cx: &mut Context<MainView>,
) -> Stateful<Div> {
	let surface_bg = cx.theme().colors.group_box;
	let surface_hover = cx.theme().muted;
	let border_color = cx.theme().border;
	let border_hover = cx.theme().muted_foreground;
	let accent_color: Hsla = if dark {
		rgb(0xf06d2f).into()
	} else {
		rgb(0xd9571d).into()
	};
	let dirty_color: Hsla = if dark {
		rgb(0xd29922).into()
	} else {
		rgb(0x9a6700).into()
	};
	let dim_color = cx.theme().muted_foreground;

	let repo_key = element_key(&repo.id);
	let group_name: SharedString = format!("repo-card-{repo_key}").into();
	let owner = display_owner(repo);
	let provider = RepoProvider::from_repo(repo);
	let default_branch = default_branch_name(repo).to_string();
	let local_branch = if repo.current_branch.is_empty() {
		default_branch.clone()
	} else {
		repo.current_branch.clone()
	};
	let showing_local = view.card_view_local.contains(&repo.id);
	let active_branch = if showing_local {
		local_branch.clone()
	} else {
		default_branch.clone()
	};
	let has_different_branch = local_branch != default_branch;

	let ci_state = derive_ci_state(repo, Some(tasks));
	let ci_url = ci_results_url(repo);
	let ci_repo_id = repo.id.clone();

	let ci_button = div()
		.id(("repo-ci", repo_key))
		.cursor_pointer()
		.px(px(4.))
		.py(px(2.))
		.rounded(px(3.))
		.hover(move |s| s.bg(surface_hover))
		.on_click(cx.listener(move |this, _, _, cx| {
			if let Some(url) = &ci_url {
				if let Err(error) = open_external_url(url) {
					this.repo_operation_status = Some(error);
				} else {
					this.repo_operation_status = Some(format!("Opened CI results: {url}"));
				}
				cx.notify();
			} else {
				this.open_repository_detail(ci_repo_id.clone(), cx);
			}
		}))
		.child(render_ci_bubble(ci_state, dark));

	// Row 1: Repo icon + highlighted <owner> / <repo-name> + clickable CI <bubble>
	let header_row = h_flex()
		.w_full()
		.items_center()
		.justify_between()
		.gap_2()
		.child(
			h_flex()
				.min_w_0()
				.flex_1()
				.items_center()
				.gap(px(7.))
				.child(render_repo_icon(dark))
				.child(
					h_flex()
						.min_w_0()
						.items_baseline()
						.gap(px(4.))
						.text_sm()
						.font_semibold()
						.text_color(cx.theme().foreground)
						.child(owner)
						.child(div().text_color(dim_color).font_normal().child("/"))
						.child(repo.name.clone()),
				),
		)
		.child(ci_button);

	// Row 2: Active branch name directly (click to flip Default <-> Local when different) + modified/task state
	let toggle_repo_id = repo.id.clone();
	let branch_element = if has_different_branch {
		div()
			.id(("repo-branch-toggle", repo_key))
			.cursor_pointer()
			.text_xs()
			.font_semibold()
			.text_color(if showing_local {
				accent_color
			} else {
				cx.theme().foreground
			})
			.hover(move |s| s.text_color(accent_color))
			.on_click(cx.listener(move |this, _, _, cx| {
				if !this.card_view_local.remove(&toggle_repo_id) {
					this.card_view_local.insert(toggle_repo_id.clone());
				}
				cx.notify();
			}))
			.child(active_branch)
			.into_any_element()
	} else {
		div()
			.text_xs()
			.font_semibold()
			.text_color(cx.theme().foreground)
			.child(active_branch)
			.into_any_element()
	};

	let mut state_cluster = h_flex().items_center().gap_2().text_xs();
	if repo.dirty_files_count > 0 {
		state_cluster = state_cluster.child(
			div()
				.font_medium()
				.text_color(dirty_color)
				.child(format!("{} modified", repo.dirty_files_count)),
		);
	}
	if let Some(task_label) = active_task_for_repo(tasks, &repo.path) {
		state_cluster = state_cluster.child(
			div()
				.text_color(cx.theme().muted_foreground)
				.child(task_label),
		);
	}

	let state_row = h_flex()
		.w_full()
		.items_center()
		.justify_between()
		.gap_2()
		.child(branch_element)
		.child(state_cluster);

	// Row 3: Local filesystem path (stripped of Windows \\?\ UNC prefix)
	let path_row = div()
		.w_full()
		.min_w_0()
		.text_xs()
		.text_color(dim_color)
		.whitespace_nowrap()
		.truncate()
		.child(display_path(&repo.path));

	// Row 4: Single-line 8-char SHA + truncated commit summary + short date + bottom-right provider icon
	let latest_commit = repo.commits.first();
	let commit_row_left = if let Some(commit) = latest_commit {
		let sha = short_sha_8(commit);
		let short_date = commit.date_iso.split_whitespace().next().unwrap_or(&commit.date_iso).to_string();
		h_flex()
			.flex_1()
			.min_w_0()
			.items_center()
			.gap(px(7.))
			.text_xs()
			.overflow_hidden()
			.child(div().flex_shrink_0().whitespace_nowrap().font_semibold().text_color(accent_color).child(sha))
			.child(
				div()
					.min_w_0()
					.flex_1()
					.whitespace_nowrap()
					.truncate()
					.text_color(cx.theme().muted_foreground)
					.child(commit.summary.clone()),
			)
			.child(div().flex_shrink_0().whitespace_nowrap().text_color(dim_color).child(short_date))
	} else {
		h_flex()
			.flex_1()
			.min_w_0()
			.text_xs()
			.text_color(dim_color)
			.child("No commits loaded yet")
	};

	let open_id = repo.id.clone();
	let local_commits_id = repo.id.clone();
	let pull_repo_name = repo.name.clone();
	let pull_repo_path = repo.path.clone();
	let mini_repo_path = repo.path.clone();

	let mut quick_actions = h_flex()
		.absolute()
		.right(px(24.))
		.top(px(3.))
		.bottom_0()
		.items_center()
		.gap_1()
		.pl_3()
		.bg(surface_hover)
		.invisible()
		.group_hover(group_name.clone(), |style| style.visible());

	if repo.has_remote && repo.dirty_files_count > 0 || has_different_branch {
		quick_actions = quick_actions.child(
			Button::new(("qa-local-commits", repo_key))
				.label("Local Commits")
				.on_click(cx.listener(move |this, _, _, cx| {
					this.open_repository_detail(local_commits_id.clone(), cx);
				})),
		);
	}

	quick_actions = quick_actions.child(
		Button::new(("qa-open", repo_key))
			.label("Open")
			.on_click(cx.listener(move |this, _, _, cx| {
				this.open_repository_detail(open_id.clone(), cx);
			})),
	);

	if repo.has_remote {
		quick_actions = quick_actions.child(
			Button::new(("qa-pull", repo_key))
				.label("Pull")
				.on_click(cx.listener(move |this, _, _, cx| {
					this.enqueue_repo_task(
						pull_repo_name.clone(),
						pull_repo_path.clone(),
						"pull",
						format!("Pull {pull_repo_name}"),
						cx,
					);
				})),
		);
	}

	if repo.dirty_files_count > 0 {
		let commit_repo_name = repo.name.clone();
		let commit_repo_path = repo.path.clone();
		let commit_branch = local_branch.clone();
		quick_actions = quick_actions.child(
			Button::new(("qa-commit", repo_key))
				.label("Commit")
				.on_click(cx.listener(move |this, _, _, cx| {
					this.open_commit_mini(
						commit_repo_name.clone(),
						commit_repo_path.clone(),
						commit_branch.clone(),
						cx,
					);
				})),
		);
	}

	quick_actions = quick_actions.child(
		Button::new(("qa-mini", repo_key))
			.label("Mini")
			.on_click(cx.listener(move |this, _, _, cx| {
				this.open_mini_for_repository(mini_repo_path.clone(), cx);
			})),
	);

	let footer_row = h_flex()
		.relative()
		.w_full()
		.items_center()
		.justify_between()
		.gap_2()
		.pt(px(7.))
		.border_t_1()
		.border_color(border_color)
		.child(commit_row_left)
		.child(quick_actions)
		.child(div().flex_shrink_0().child(render_provider_icon(provider, dark)));

	let card_open_id = repo.id.clone();
	let kb_focused_card = view.keyboard_nav_active
		&& view.keyboard_focus_index >= 4
		&& view
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.and_then(|s| s.repositories.repositories.get(view.keyboard_focus_index - 4))
			.map(|r| r.id == repo.id)
			.unwrap_or(false);
	let kb_focus_ring: Hsla = if dark { rgb(0x60a5fa).into() } else { rgb(0x0284c7).into() };
	let card_border_col = if kb_focused_card {
		kb_focus_ring
	} else if repo.dirty_files_count > 0 {
		dirty_color
	} else {
		border_color
	};
	div()
		.id(("repo-card-item", repo_key))
		.group(group_name)
		.v_flex()
		.w_full()
		.gap(px(6.))
		.px(px(13.))
		.py(px(11.))
		.bg(if kb_focused_card { surface_hover } else { surface_bg })
		.when(kb_focused_card, |el| el.border_2())
		.when(!kb_focused_card, |el| el.border_1())
		.border_color(card_border_col)
		.rounded(px(5.))
		.cursor_pointer()
		.hover(move |style| style.bg(surface_hover).border_color(border_hover))
		.on_click(cx.listener(move |this, _, _, cx| {
			this.open_repository_detail(card_open_id.clone(), cx);
		}))
		.child(header_row)
		.child(state_row)
		.child(path_row)
		.child(footer_row)
}
