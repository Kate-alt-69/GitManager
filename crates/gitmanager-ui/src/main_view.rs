use crate::repo_cards::RepoSortMode;
use crate::repo_detail::RepoSettingsTab;
use crate::activity_detail::{render_activity_detail, ActivityTab};
use crate::icons::{render_nav_icon, NavIcon};
use crate::mini::MiniSurface;
use crate::setting_accounts_detail::render_setting_accounts_detail;
use crate::setting_troubleshoot_detail::{render_setting_troubleshoot_detail, SettingsTab};
use crate::mini_config::{MiniLaunchConfig, MiniSize, MiniSpawnLocation, MiniTarget, MiniTargetType};
use crate::repo_cards::{CardLayout, ProviderFilter, SourceFilter};
use crate::repo_detail::DetailTab;
use crash_helper::EnqueueTaskRequest;
use gitmanager_core::models::{CommitDetails, RepositoryFileEntry};
use gitmanager_core::repo_ipc::{RepoIpcQuery, RepoIpcResponse};
use crate::server::{GitManagerServer, WorkspaceHandle, WorkspaceStore};
use std::collections::HashSet;
use std::time::Duration;
use gpui_component::scroll::ScrollableElement;
use gpui_component::Disableable;
use gpui_kit::component::{
    h_flex, v_flex, StyledExt as _,
    ActiveTheme as _,
    Theme, ThemeMode,
    button::Button,
    switch::Switch,
    input::{InputEvent, InputState, TextareaState},
    Root,
};
use gpui_kit::prelude::FluentBuilder as _;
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

pub(crate) fn element_key(value: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Repositories,
    Activity,
    Settings,
    About,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Repositories => "Repositories",
            Self::Activity => "Activity",
            Self::Settings => "Settings",
            Self::About => "About GitManager",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Repositories => "Your local repositories and working trees.",
            Self::Activity => "Git operations, notifications, and reversible history.",
            Self::Settings => "Appearance and application behavior.",
            Self::About => "Build, framework, license, and project information.",
        }
    }
}

/// Tracks the currently open Main GitManager window so Mini surfaces can focus
/// and navigate inside the existing window instead of spawning duplicates.
#[derive(Clone, Default)]
pub struct ActiveMainWindow(pub Option<(AnyWindowHandle, WeakEntity<MainView>)>);
impl Global for ActiveMainWindow {}

/// Focuses the already-open Main window and navigates it to `commit-viewer-detail`,
/// or opens a new Main window if none is open.
pub fn focus_or_open_main_for_commit(repo_path: String, oid: String, cx: &mut App) {
	if let Some((handle, weak_main)) = cx
		.try_global::<ActiveMainWindow>()
		.and_then(|g| g.0.clone())
	{
		let reused = handle
			.update(cx, |_, window, cx| {
				if let Some(main) = weak_main.upgrade() {
					main.update(cx, |view, cx| {
						view.open_commit_detail(repo_path.clone(), oid.clone(), cx);
					});
					window.activate_window();
					true
				} else {
					false
				}
			})
			.unwrap_or(false);
		if reused {
			return;
		}
	}
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
		window_min_size: Some(size(px(960.), px(620.))),
		titlebar: Some(gpui_kit::TitlebarOptions {
			title: Some("GitManager".into()),
			..Default::default()
		}),
		app_id: Some("gitmanager-main".into()),
		..Default::default()
	};
	cx.open_window(options, |window, cx| {
		let view = cx.new(|cx| MainView::new_for_commit(window, repo_path, oid, cx));
		cx.new(|cx| Root::new(view, window, cx))
	})
	.detach_and_log_err(cx);
}

/// Focuses the already-open Main window if one exists, otherwise opens a new one.
pub fn focus_or_open_main(cx: &mut App) {
	if let Some((handle, weak_main)) = cx
		.try_global::<ActiveMainWindow>()
		.and_then(|g| g.0.clone())
	{
		let reused = handle
			.update(cx, |_, window, _| {
				if weak_main.upgrade().is_some() {
					window.activate_window();
					true
				} else {
					false
				}
			})
			.unwrap_or(false);
		if reused {
			return;
		}
	}
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
		window_min_size: Some(size(px(960.), px(620.))),
		titlebar: Some(gpui_kit::TitlebarOptions {
			title: Some("GitManager".into()),
			..Default::default()
		}),
		app_id: Some("gitmanager-main".into()),
		..Default::default()
	};
	cx.open_window(options, |window, cx| {
		let view = cx.new(|cx| MainView::new(window, cx));
		cx.new(|cx| Root::new(view, window, cx))
	})
	.detach_and_log_err(cx);
}

pub struct MainView {
    pub(crate) workspace: Entity<WorkspaceStore>,
    page: Page,
    notifications_open: bool,
    pub(crate) theme_dark: bool,
    setup_root: Option<PathBuf>,
    setup_step: u8,
    setup_handoff_triggered: bool,
    setup_error: Option<String>,
    setup_include_hidden: bool,
    setup_index_dependencies: bool,
    setup_show_dependencies: bool,
    setup_register_service: bool,
    selected_repo_id: Option<String>,
    pub(crate) repository_filter: Entity<InputState>,
    pub(crate) search_presets_open: bool,
    pub(crate) search_presets_anim_gen: u64,
    pub(crate) repo_sort: RepoSortMode,
    pub(crate) source_filter: SourceFilter,
    pub(crate) provider_filter: ProviderFilter,
    pub(crate) card_layout: CardLayout,
    pub(crate) card_view_local: HashSet<String>,
    pub(crate) detail_tab: DetailTab,
    pub(crate) repo_settings_tab: RepoSettingsTab,
    pub(crate) repo_exclude_pattern_input: Entity<InputState>,
    pub(crate) selected_activity_id: Option<String>,
    pub(crate) detail_actions_open: bool,
    pub(crate) detail_more_open: bool,
    pub(crate) detail_branch_picker_open: bool,
    hovered_nav_page: Option<Page>,
    pub(crate) nav_hover_gen: u64,
    pub(crate) nav_active_gen: u64,
    pub(crate) keyboard_nav_active: bool,
    pub(crate) keyboard_focus_index: usize,
    pub(crate) detail_transition_gen: u64,
    pub(crate) detail_ipc: Option<RepoIpcResponse>,
    pub(crate) detail_loading: bool,
    pub(crate) repo_actions: Option<gitmanager_core::repo_actions::RepoActionsSnapshot>,
    pub(crate) repo_actions_loading: bool,
    pub(crate) repo_actions_busy: bool,
    pub(crate) remote_desc_input: Entity<InputState>,
    pub(crate) remote_branch_input: Entity<InputState>,
    pub(crate) remote_visibility: String,
    pub(crate) remote_allow_squash: bool,
    pub(crate) remote_allow_merge: bool,
    pub(crate) remote_allow_rebase: bool,
    pub(crate) remote_delete_branch_on_merge: bool,
    pub(crate) remote_has_issues: bool,
    pub(crate) remote_has_wiki: bool,
    pub(crate) remote_has_merge_requests: bool,
    pub(crate) remote_settings_hydrated_for: Option<String>,
    pub(crate) remote_settings_saving: bool,
    loaded_repo_path: Option<String>,
    pub(crate) browser_path: String,
    pub(crate) browser_entries: Vec<RepositoryFileEntry>,
    pub(crate) browser_loading: bool,
    pub(crate) browser_error: Option<String>,
    pub(crate) browser_remote: bool,
    pub(crate) selected_file_paths: HashSet<String>,
    pub(crate) open_file_menu_path: Option<String>,
    pub(crate) activity_tab: ActivityTab,
    pub(crate) settings_tab: SettingsTab,
    pub(crate) troubleshoot_confirm_reset: bool,
    pub(crate) accounts_env: gitmanager_core::provider_access::AccountsEnvironmentSnapshot,
    pub(crate) accounts_busy: bool,
    pub(crate) accounts_status: Option<String>,
    pub(crate) accounts_dismissed_gh_prompt: bool,
    pub(crate) accounts_probed: bool,
    pub(crate) accounts_loaded: bool,
    pub(crate) repo_operation_status: Option<String>,
    pub(crate) selected_commit_details: Option<CommitDetails>,
    pub(crate) commit_detail_repo_path: Option<String>,
    pub(crate) commit_detail_oid: Option<String>,
    pub(crate) commit_detail_loading: bool,
    pub(crate) commit_detail_text_mode: bool,
    pub(crate) commit_detail_text_state: Entity<TextareaState>,
    last_index_generation: Option<String>,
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
            cx.notify();
        });
        cx.set_global(ActiveMainWindow(Some((window.window_handle(), cx.entity().downgrade()))));
        let commit_detail_text_state = cx.new(|cx| TextareaState::new(window, cx));
        let repository_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search or use owner:, commit:, pattern:, is:dirty…"));
        let repo_exclude_pattern_input = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. build/cache or src/generated"));
        let remote_desc_input = cx.new(|cx| InputState::new(window, cx).placeholder("Repository description"));
        let remote_branch_input = cx.new(|cx| InputState::new(window, cx).placeholder("Default branch (e.g. main)"));
        let filter_subscription = cx.subscribe_in(&repository_filter, window, |this, _, event: &InputEvent, _, cx| {
            match event {
                InputEvent::Focus => {
                    if !this.search_presets_open {
                        this.search_presets_open = true;
                        this.search_presets_anim_gen = this.search_presets_anim_gen.wrapping_add(1);
                        cx.notify();
                    }
                }
                InputEvent::Change => {
                    cx.notify();
                }
                _ => {}
            }
        });
        let mut view = Self {
            workspace: workspace.clone(),
            page: Page::Repositories,
            notifications_open: false,
            theme_dark: workspace.read(cx).snapshot.as_ref().map(|snapshot| snapshot.preferences.theme_mode == "dark").unwrap_or(false),
            setup_root: None,
            setup_step: 0,
            setup_handoff_triggered: false,
            setup_error: None,
            setup_include_hidden: false,
            setup_index_dependencies: true,
            setup_show_dependencies: true,
            setup_register_service: true,
            selected_repo_id: None,
            repository_filter,
            search_presets_open: false,
            search_presets_anim_gen: 0,
            repo_sort: RepoSortMode::NameAsc,
            source_filter: SourceFilter::All,
            provider_filter: ProviderFilter::All,
            card_layout: CardLayout::Grid,
            card_view_local: HashSet::new(),
            detail_tab: DetailTab::Overview,
            repo_settings_tab: RepoSettingsTab::GitManager,
            repo_exclude_pattern_input,
            selected_activity_id: None,
            detail_actions_open: false,
            detail_more_open: false,
            detail_branch_picker_open: false,
            hovered_nav_page: None,
            nav_hover_gen: 0,
            nav_active_gen: 0,
            keyboard_nav_active: false,
            keyboard_focus_index: 0,
            detail_transition_gen: 0,
            detail_ipc: None,
            detail_loading: false,
            repo_actions: None,
            repo_actions_loading: false,
            repo_actions_busy: false,
            remote_desc_input,
            remote_branch_input,
            remote_visibility: "private".to_string(),
            remote_allow_squash: true,
            remote_allow_merge: true,
            remote_allow_rebase: true,
            remote_delete_branch_on_merge: false,
            remote_has_issues: true,
            remote_has_wiki: true,
            remote_has_merge_requests: true,
            remote_settings_hydrated_for: None,
            remote_settings_saving: false,
            loaded_repo_path: None,
            browser_path: String::new(),
            browser_entries: Vec::new(),
            browser_loading: false,
            browser_error: None,
            browser_remote: false,
            selected_file_paths: HashSet::new(),
            open_file_menu_path: None,
            activity_tab: ActivityTab::Feed,
            settings_tab: SettingsTab::General,
            troubleshoot_confirm_reset: false,
            accounts_env: gitmanager_core::provider_access::AccountsEnvironmentSnapshot::default(),
            accounts_busy: false,
            accounts_status: None,
            accounts_dismissed_gh_prompt: false,
            accounts_probed: false,
            accounts_loaded: false,
            repo_operation_status: None,
            selected_commit_details: None,
            commit_detail_repo_path: None,
            commit_detail_oid: None,
            commit_detail_loading: false,
            commit_detail_text_mode: false,
            commit_detail_text_state,
            last_index_generation: None,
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
        }
        // Poll server repository index generation so scans & first-run indexing update live.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let generation = cx
                    .background_spawn(async move { GitManagerServer::repository_index_generation() })
                    .await;
                let Ok(generation) = generation else {
                    continue;
                };
                let updated = this.update(cx, |this, cx| {
                    let changed = this.last_index_generation.as_deref() != Some(generation.as_str());
                    if changed {
                        let had_prev = this.last_index_generation.is_some();
                        this.last_index_generation = Some(generation);
                        if had_prev {
                            this.refresh(cx);
                        }
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        view.refresh_accounts_environment(cx);
        view
    }

	pub fn new_for_commit(
		window: &mut Window,
		repo_path: String,
		oid: String,
		cx: &mut Context<Self>,
	) -> Self {
		let mut view = Self::new(window, cx);
		view.open_commit_detail(repo_path, oid, cx);
		view
	}

	/// Navigates the Main window to `commit-viewer-detail` for the given repository and commit SHA.
	pub(crate) fn open_commit_detail(&mut self, repo_path: String, oid: String, cx: &mut Context<Self>) {
		self.page = Page::Repositories;
		self.notifications_open = false;
		self.detail_actions_open = false;
		self.detail_more_open = false;
		self.detail_branch_picker_open = false;
		self.open_file_menu_path = None;
		let selected_repo_id = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.and_then(|snapshot| {
				snapshot
					.repositories
					.repositories
					.iter()
					.find(|repository| repository.path == repo_path)
			})
			.map(|repository| repository.id.clone());
		if selected_repo_id.is_some() {
			self.selected_repo_id = selected_repo_id;
		}
		self.loaded_repo_path = Some(repo_path.clone());
		self.commit_detail_repo_path = Some(repo_path.clone());
		self.commit_detail_oid = Some(oid.clone());
		self.commit_detail_loading = true;
		self.commit_detail_text_mode = false;
		self.selected_commit_details = None;
		self.load_commit_details(repo_path, oid, cx);
	}

	pub(crate) fn close_commit_detail(&mut self, cx: &mut Context<Self>) {
		self.commit_detail_oid = None;
		self.commit_detail_repo_path = None;
		self.commit_detail_loading = false;
		self.commit_detail_text_mode = false;
		self.selected_commit_details = None;
		cx.notify();
	}

	pub(crate) fn sync_commit_detail_text_buffer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if let (Some(repo_path), Some(details)) = (
			self.commit_detail_repo_path.as_deref(),
			self.selected_commit_details.as_ref(),
		) {
			let formatted = crate::commit_viewer_detail::format_commit_details_text(repo_path, details);
			self.commit_detail_text_state.update(cx, |state, cx| {
				state.set_value(formatted, window, cx);
			});
		}
	}

	pub(crate) fn open_commit_viewer_mini(&self, repo_path: String, oid: String, cx: &mut Context<Self>) {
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

	fn load_commit_details(&mut self, repo_path: String, oid: String, cx: &mut Context<Self>) {
		self.commit_detail_loading = true;
		self.repo_operation_status = Some("Loading commit details…".to_string());
		cx.notify();
		let expected_oid = oid.clone();
		cx.spawn(async move |this, cx| {
			let result = cx.background_spawn(async move {
				GitManagerServer::commit_details(repo_path, oid)
			}).await;
			let _ = this.update(cx, |this, cx| {
				if this.commit_detail_oid.as_deref() != Some(expected_oid.as_str()) {
					return;
				}
				this.commit_detail_loading = false;
				match result {
					Ok(details) => {
						this.selected_commit_details = Some(details);
						this.repo_operation_status = None;
					}
					Err(error) => {
						this.repo_operation_status = Some(format!("Commit details unavailable: {error}"));
					}
				}
				cx.notify();
			});
		}).detach();
	}

    fn nav_button(
        &self,
        id: &'static str,
        label: &'static str,
        icon: NavIcon,
        page: Page,
        badge: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.page == page;
        let hovered = self.hovered_nav_page == Some(page);
        let dark = self.theme_dark;
        let accent: Hsla = if dark { rgb(0xf06d2f).into() } else { rgb(0xd9571d).into() };
        let gray_bar: Hsla = if dark { rgb(0x6e7681).into() } else { rgb(0x8c959f).into() };
        let active_bg = cx.theme().muted;
        let hover_bg = cx.theme().muted;
        let dim = cx.theme().muted_foreground;
        let focus_ring: Hsla = if dark { rgb(0x60a5fa).into() } else { rgb(0x0284c7).into() };
        let nav_idx = match page {
            Page::Repositories => 0usize,
            Page::Activity => 1usize,
            Page::Settings => 2usize,
            Page::About => 3usize,
        };
        let is_kb_focused = self.keyboard_nav_active && self.keyboard_focus_index == nav_idx;

        let mut indicator_slot = div()
            .relative()
            .w(px(3.))
            .h(px(18.))
            .rounded_full()
            .overflow_hidden()
            .flex_shrink_0();

        if hovered && !selected {
            // Individual gray indicator bar smoothly sliding in left-to-right on hover
            indicator_slot = indicator_slot.child(
                div()
                    .w(px(3.))
                    .h_full()
                    .rounded_full()
                    .bg(gray_bar)
                    .with_animation(
                        ("nav-hover-bar", self.nav_hover_gen.wrapping_add(nav_idx as u64 * 17)),
                        Animation::new(Duration::from_millis(140)).with_easing(linear),
                        |el, delta| {
                            el.ml(px(-3.0 + 3.0 * delta)).opacity(0.25 + 0.75 * delta)
                        },
                    ),
            );
        } else if selected {
            // Gray base rail + linear color-shifting accent overlay sliding from left to right
            let (r0, g0, b0) = if dark { (110.0_f32, 118.0_f32, 129.0_f32) } else { (140.0_f32, 149.0_f32, 159.0_f32) };
            let (r1, g1, b1) = if dark { (240.0_f32, 109.0_f32, 47.0_f32) } else { (217.0_f32, 87.0_f32, 29.0_f32) };
            indicator_slot = indicator_slot
                .child(div().absolute().inset_0().rounded_full().bg(gray_bar))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .with_animation(
                            ("nav-active-overlay", self.nav_active_gen.wrapping_add(nav_idx as u64 * 31)),
                            Animation::new(Duration::from_millis(190)).with_easing(linear),
                            move |el, delta| {
                                let r = (r0 + (r1 - r0) * delta).round() as u32;
                                let g = (g0 + (g1 - g0) * delta).round() as u32;
                                let b = (b0 + (b1 - b0) * delta).round() as u32;
                                let hex = (r << 16) | (g << 8) | b;
                                el.bg(rgb(hex)).ml(px(-3.0 + 3.0 * delta))
                            },
                        ),
                );
        }

        let _ = accent;
        let mut row = h_flex()
            .id(id)
            .cursor_pointer()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .pl_1p5()
            .pr_2p5()
            .py(px(7.))
            .rounded(px(5.))
            .border_1()
            .border_color(if is_kb_focused { focus_ring } else { transparent_black() })
            .bg(if selected { active_bg } else { transparent_black() })
            .hover(move |s| s.bg(if selected { active_bg } else { hover_bg }))
            .on_hover(cx.listener(move |this, is_hovered: &bool, _, cx| {
                if *is_hovered {
                    if this.hovered_nav_page != Some(page) {
                        this.hovered_nav_page = Some(page);
                        this.nav_hover_gen = this.nav_hover_gen.wrapping_add(1);
                        cx.notify();
                    }
                } else if this.hovered_nav_page == Some(page) {
                    this.hovered_nav_page = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.keyboard_nav_active = false;
                if this.page != page {
                    this.nav_active_gen = this.nav_active_gen.wrapping_add(1);
                }
                this.page = page;
                this.selected_repo_id = None;
                this.commit_detail_oid = None;
                this.commit_detail_repo_path = None;
                this.notifications_open = false;
                cx.notify();
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(indicator_slot)
                    .child(render_nav_icon(icon, selected, dark))
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(if selected {
                                cx.theme().foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(label),
                    ),
            );

        if let Some(text_badge) = badge {
            row = row.child(div().text_xs().text_color(dim).child(text_badge));
        }
        row
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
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

    /// Inserts or appends a search operator token into the repository filter and focuses it.
    pub(crate) fn insert_search_token(&mut self, token: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.repository_filter.read(cx).value().to_string();
        let trimmed = current.trim_end();
        let next = if trimmed.is_empty() {
            token.to_string()
        } else if trimmed.split_whitespace().any(|part| part.eq_ignore_ascii_case(token)) {
            current
        } else {
            format!("{trimmed} {token}")
        };
        self.repository_filter.update(cx, |input, cx| {
            input.set_value(next, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Saves per-repository GitManager settings via the server and updates the active detail state.
    pub(crate) fn save_repo_preferences(
        &mut self,
        repo_path: String,
        settings: gitmanager_core::RepositoryPreferences,
        cx: &mut Context<Self>,
    ) {
        if let Some(ipc) = self.detail_ipc.as_mut() {
            ipc.repo_preferences = Some(settings.clone());
        }
        self.repo_operation_status = Some("Saving repository preferences…".to_string());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    GitManagerServer::save_repository_preferences(repo_path, settings)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(saved) => {
                        if let Some(ipc) = this.detail_ipc.as_mut() {
                            ipc.repo_preferences = Some(saved);
                        }
                        this.repo_operation_status = Some("Repository preferences saved.".to_string());
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.repo_operation_status = Some(format!("Could not save preferences: {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Switches the active local branch of a repository via gitmanager.server and refreshes state.
    pub(crate) fn switch_repo_branch(
        &mut self,
        repo_name: String,
        repo_path: String,
        branch_name: String,
        cx: &mut Context<Self>,
    ) {
        self.repo_operation_status = Some(format!("Switching {repo_name} to {branch_name}…"));
        cx.notify();

        let path_for_bg = repo_path.clone();
        let branch_for_bg = branch_name.clone();
        let name_for_bg = repo_name.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let res = GitManagerServer::switch_branch(path_for_bg.clone(), branch_for_bg.clone());
                    match &res {
                        Ok(_) => {
                            let _ = gitmanager_core::activity_log::record_activity(
                                "branch",
                                "completed",
                                name_for_bg.clone(),
                                Some(path_for_bg.clone()),
                                format!("Switched branch to {branch_for_bg}"),
                                format!("Checked out local branch {branch_for_bg} in {name_for_bg}"),
                                None,
                                None,
                            );
                        }
                        Err(err) => {
                            let _ = gitmanager_core::activity_log::record_activity(
                                "branch",
                                "failed",
                                name_for_bg.clone(),
                                Some(path_for_bg.clone()),
                                format!("Branch switch failed ({branch_for_bg})"),
                                err.clone(),
                                None,
                                None,
                            );
                        }
                    }
                    res
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.repo_operation_status = Some(format!("Switched {repo_name} to {branch_name}."));
                        this.load_repository_detail_ipc(repo_path.clone(), cx);
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.repo_operation_status = Some(format!("Could not switch branch: {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Captures a local archive snapshot for the repository via gitmanager.server.
    pub(crate) fn capture_repo_archive(
        &mut self,
        repo_name: String,
        repo_path: String,
        cx: &mut Context<Self>,
    ) {
        self.repo_operation_status = Some(format!("Capturing local archive for {repo_name}…"));
        cx.notify();

        let path_for_bg = repo_path.clone();
        let name_for_bg = repo_name.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let res = crash_helper::service_capture_repository_archive(
                        path_for_bg.clone(),
                        "local".to_string(),
                        None,
                    );
                    match &res {
                        Ok(_) => {
                            let _ = gitmanager_core::activity_log::record_activity(
                                "archive",
                                "completed",
                                name_for_bg.clone(),
                                Some(path_for_bg.clone()),
                                format!("Captured local archive for {name_for_bg}"),
                                "Saved local repository archive snapshot.".to_string(),
                                None,
                                None,
                            );
                        }
                        Err(err) => {
                            let _ = gitmanager_core::activity_log::record_activity(
                                "archive",
                                "failed",
                                name_for_bg.clone(),
                                Some(path_for_bg.clone()),
                                format!("Archive capture failed for {name_for_bg}"),
                                err.clone(),
                                None,
                                None,
                            );
                        }
                    }
                    res
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.repo_operation_status = Some(format!("Captured local archive for {repo_name}."));
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.repo_operation_status = Some(format!("Archive capture failed: {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the dedicated VS Code-style Mini Commit Tool window for a repository.
    pub(crate) fn open_commit_mini(
        &mut self,
        repo_name: String,
        repo_path: String,
        branch: String,
        cx: &mut Context<Self>,
    ) {
        crate::commit_mini::open_commit_mini_window(repo_name, repo_path, branch, cx);
    }

    /// Probes Git identity, gh/glab CLIs, OS credential store, and saved access policies off the UI thread.
    pub(crate) fn refresh_accounts_environment(&mut self, cx: &mut Context<Self>) {
        self.accounts_probed = true;
        self.accounts_busy = true;
        cx.notify();

        let indexed_hosts: Vec<String> = self
            .workspace
            .read(cx)
            .snapshot
            .as_ref()
            .map(|snap| {
                snap.repositories
                    .repositories
                    .iter()
                    .flat_map(|r| r.remotes.iter().map(|rem| rem.host.clone()))
                    .filter(|h| !h.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default();

        cx.spawn(async move |this, cx| {
            let env_snap = cx
                .background_spawn(async move {
                    gitmanager_core::provider_access::probe_accounts_environment(&indexed_hosts)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.accounts_env = env_snap;
                this.accounts_busy = false;
                this.accounts_loaded = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Installs an official provider CLI (gh / glab) via the OS package manager.
    pub(crate) fn install_provider_cli(&mut self, tool: String, cx: &mut Context<Self>) {
        self.accounts_busy = true;
        self.accounts_status = Some(format!("Installing {tool} CLI via OS package manager…"));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    gitmanager_core::provider_access::install_provider_cli(&tool)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.accounts_busy = false;
                match result {
                    Ok(msg) => {
                        this.accounts_status = Some(msg);
                        this.refresh_accounts_environment(cx);
                    }
                    Err(err) => {
                        this.accounts_status = Some(format!("CLI installation failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the provider CLI's own interactive login flow (gh auth login / glab auth login).
    pub(crate) fn launch_cli_login(&mut self, tool: String, cx: &mut Context<Self>) {
        match gitmanager_core::provider_access::launch_cli_auth_login(&tool) {
            Ok(msg) => self.accounts_status = Some(msg),
            Err(err) => self.accounts_status = Some(err),
        }
        cx.notify();
    }

    /// Installs Freedesktop Secret Service (gnome-keyring + libsecret) on Linux when missing.
    pub(crate) fn install_linux_keyring(&mut self, cx: &mut Context<Self>) {
        self.accounts_busy = true;
        self.accounts_status = Some("Installing Linux Secret Service (gnome-keyring + libsecret)…".to_string());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    gitmanager_core::provider_access::install_linux_secret_service()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.accounts_busy = false;
                match result {
                    Ok(msg) => {
                        this.accounts_status = Some(msg);
                        this.refresh_accounts_environment(cx);
                    }
                    Err(err) => {
                        this.accounts_status = Some(format!("Secret Service install failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Persists updated per-provider Access permission switches.
    pub(crate) fn save_provider_access_policy(
        &mut self,
        policy: gitmanager_core::provider_access::ProviderAccessPolicy,
        cx: &mut Context<Self>,
    ) {
        match gitmanager_core::provider_access::upsert_access_policy(policy) {
            Ok(updated) => {
                self.accounts_env.policies = updated;
                self.accounts_status = Some("Saved provider access permissions.".to_string());
            }
            Err(err) => {
                self.accounts_status = Some(format!("Could not save access policy: {err}"));
            }
        }
        cx.notify();
    }

    /// Disconnects a token-based provider account and removes its encrypted token from the OS store.
    pub(crate) fn disconnect_provider_account(
        &mut self,
        provider: String,
        host: String,
        cx: &mut Context<Self>,
    ) {
        match gitmanager_core::provider_access::remove_access_policy(&provider, &host) {
            Ok(updated) => {
                self.accounts_env.policies = updated;
                self.accounts_status = Some(format!("Disconnected {provider} ({host}) and removed encrypted token."));
            }
            Err(err) => {
                self.accounts_status = Some(format!("Could not disconnect account: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn request_scan(&mut self, cx: &mut Context<Self>) {
        self.run_action("Refreshing repository index…", || {
            GitManagerServer::request_scan().map(|_| "Repository scan requested".to_string())
        }, cx);
    }

    pub(crate) fn cancel_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action(&format!("Canceling task {task_id}…"), move || {
            GitManagerServer::cancel_task(task_id).map(|_| format!("Task {task_id} canceled"))
        }, cx);
    }

    pub(crate) fn undo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state before Undo…", move || {
            GitManagerServer::undo(task_id)
        }, cx);
    }

    pub(crate) fn redo_task(&mut self, task_id: u64, cx: &mut Context<Self>) {
        self.run_action("Checking the recorded repository state before Redo…", move || {
            GitManagerServer::redo(task_id)
        }, cx);
    }

    pub(crate) fn mark_notification_read(&mut self, id: String, cx: &mut Context<Self>) {
        self.run_action("Marking notification as read…", move || {
            GitManagerServer::mark_notification_read(id).map(|_| "Notification marked as read".to_string())
        }, cx);
    }

    pub(crate) fn dismiss_notification(&mut self, id: String, cx: &mut Context<Self>) {
        self.run_action("Dismissing notification…", move || {
            GitManagerServer::dismiss_notification(id).map(|_| "Notification dismissed".to_string())
        }, cx);
    }

    pub(crate) fn set_queue_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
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

    pub(crate) fn open_item_properties(&mut self, repo_path: String, relative_path: String, cx: &mut Context<Self>) {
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
                        let (_, window_title) = crate::mini::format_properties_title(&properties);
                        let options = WindowOptions {
                            window_bounds: Some(WindowBounds::centered(None, size(px(420.), px(540.)), cx)),
                            window_min_size: Some(size(px(420.), px(540.))),
                            titlebar: Some(gpui_kit::TitlebarOptions {
                                title: Some(window_title.into()),
                                ..Default::default()
                            }),
                            is_resizable: false,
                            app_id: Some("gitmanager-properties".into()),
                            ..Default::default()
                        };
                        cx.open_window(options, move |window, cx| {
                            crate::icons::apply_native_window_icon();
            let view = cx.new(|cx| MiniSurface::new_properties(properties, properties_repo_path, window, cx));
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

    pub(crate) fn open_mini(&self, cx: &mut Context<Self>) {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(420.), px(460.)), cx)),
            window_min_size: Some(size(px(380.), px(320.))),
            app_id: Some("gitmanager-mini".into()),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            crate::icons::apply_native_window_icon();
            let view = cx.new(|cx| MiniSurface::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    }

	/// Opens the `--mini` Properties surface for a repository path in its own Mini window.
	pub(crate) fn open_gitignore_mini(&self, repo_path: String, cx: &mut Context<Self>) {
		crate::git_files_mini::launch_gitignore_mini(repo_path, cx);
	}

	pub(crate) fn open_submodules_mini(&self, repo_path: String, cx: &mut Context<Self>) {
		crate::git_files_mini::launch_submodules_mini(repo_path, cx);
	}

	pub(crate) fn open_mini_for_repository(&self, repo_path: String, cx: &mut Context<Self>) {
		let config = MiniLaunchConfig {
			panel: "properties".to_string(),
			info: Some("properties.open".to_string()),
			target: MiniTarget::Path(PathBuf::from(repo_path)),
			target_type: Some(MiniTargetType::Folder),
			size: MiniSize::Resizable {
				width: 520,
				height: 360,
			},
			able_to_maximise: true,
			spawn_location: MiniSpawnLocation::MiddleOfMain,
		};
		let options = WindowOptions {
			window_bounds: Some(WindowBounds::centered(None, size(px(520.), px(360.)), cx)),
			titlebar: Some(TitlebarOptions {
				title: Some("GitManager Mini".into()),
				..Default::default()
			}),
			window_min_size: Some(size(px(380.), px(240.))),
			app_id: Some("gitmanager-mini".into()),
			..Default::default()
		};
		cx.open_window(options, move |window, cx| {
			let view = cx.new(|cx| MiniSurface::new_configured(config, window, cx));
			cx.new(|cx| Root::new(view, window, cx))
		})
		.detach_and_log_err(cx);
	}

	/// Enters the Repository Detailed View and loads all `repo` IPC sections + file tree.
	pub(crate) fn open_repository_detail(&mut self, repo_id: String, cx: &mut Context<Self>) {
		let repo_path = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.and_then(|snapshot| {
				snapshot
					.repositories
					.repositories
					.iter()
					.find(|repo| repo.id == repo_id)
					.map(|repo| repo.path.clone())
			});
		self.selected_repo_id = Some(repo_id);
		self.detail_transition_gen = self.detail_transition_gen.wrapping_add(1);
		self.detail_tab = DetailTab::Overview;
		self.detail_actions_open = false;
		self.detail_more_open = false;
		self.detail_branch_picker_open = false;
		self.detail_ipc = None;
		self.repo_actions = None;
		self.repo_actions_loading = false;
		self.repo_actions_busy = false;
		self.remote_settings_hydrated_for = None;
		self.remote_settings_saving = false;
		self.browser_path.clear();
		self.browser_entries.clear();
		self.selected_file_paths.clear();
		self.open_file_menu_path = None;
		self.browser_remote = false;
		self.repo_operation_status = None;
		cx.notify();

		if let Some(path) = repo_path {
			self.loaded_repo_path = Some(path.clone());
			self.load_repository_detail_ipc(path.clone(), cx);
			self.load_repository_actions(path.clone(), cx);
			self.load_repository_files(path, String::new(), false, cx);
		}
	}

	/// Returns from Repository Detailed View back to the Repository Cards grid/list.
	pub(crate) fn close_repository_detail(&mut self, cx: &mut Context<Self>) {
		self.selected_repo_id = None;
		self.detail_actions_open = false;
		self.detail_more_open = false;
		self.detail_branch_picker_open = false;
		self.detail_ipc = None;
		self.repo_actions = None;
		self.remote_settings_hydrated_for = None;
		self.repo_operation_status = None;
		cx.notify();
	}

	/// Fetches comprehensive repository metadata over the unified `repo` JSON IPC lane.
	pub(crate) fn load_repository_detail_ipc(&mut self, repo_path: String, cx: &mut Context<Self>) {
		self.detail_loading = true;
		cx.notify();
		let expected = repo_path.clone();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					GitManagerServer::query_repo(RepoIpcQuery::for_local_path_all(repo_path))
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				if this.loaded_repo_path.as_deref() != Some(expected.as_str()) {
					return;
				}
				this.detail_loading = false;
				match result {
					Ok(response) => {
						this.detail_ipc = Some(response);
					}
					Err(error) => {
						this.repo_operation_status = Some(format!("Repo IPC query failed: {error}"));
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	/// Loads repository workflows (local YAML + `gh workflow list`) and recent runs (`gh run list`).
	pub(crate) fn load_repository_actions(&mut self, repo_path: String, cx: &mut Context<Self>) {
		self.repo_actions_loading = true;
		cx.notify();
		let expected = repo_path.clone();
		cx.spawn(async move |this, cx| {
			let snapshot = cx
				.background_spawn(async move {
					gitmanager_core::repo_actions::load_repo_actions(&repo_path)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				if this.loaded_repo_path.as_deref() != Some(expected.as_str()) {
					return;
				}
				this.repo_actions_loading = false;
				this.repo_actions = Some(snapshot);
				cx.notify();
			});
		})
		.detach();
	}

	/// Opens the centered Mini Action Runner window using full Mini CLI flags.
	pub(crate) fn open_action_run_mini(
		&mut self,
		repo_path: String,
		workflow_file: String,
		default_branch: String,
		cx: &mut Context<Self>,
	) {
		crate::action_run_mini::launch_action_run_mini(repo_path, workflow_file, default_branch, cx);
	}

	/// Re-runs an existing workflow run via `gh run rerun`.
	pub(crate) fn rerun_repository_workflow(
		&mut self,
		repo_path: String,
		run_id: u64,
		failed_only: bool,
		cx: &mut Context<Self>,
	) {
		if self.repo_actions_busy {
			return;
		}
		self.repo_actions_busy = true;
		self.repo_operation_status = Some(format!("Requesting re-run for workflow #{run_id}…"));
		cx.notify();
		let refresh_path = repo_path.clone();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					gitmanager_core::repo_actions::rerun_workflow_run(&repo_path, run_id, failed_only)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.repo_actions_busy = false;
				match result {
					Ok(msg) => {
						this.repo_operation_status = Some(msg);
						this.load_repository_actions(refresh_path, cx);
					}
					Err(err) => {
						this.repo_operation_status = Some(format!("Re-run failed: {err}"));
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	/// Hydrates the editable Remote Repository Settings controls from live `GitHubRepoSettings`.
	pub(crate) fn sync_remote_settings_inputs(
		&mut self,
		gh: &gitmanager_core::repo_ipc::GitHubRepoSettings,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let desc = gh.description.clone().unwrap_or_default();
		let branch = gh.default_branch.clone();
		self.remote_desc_input.update(cx, |state, cx| {
			state.set_value(desc, window, cx);
		});
		self.remote_branch_input.update(cx, |state, cx| {
			state.set_value(branch, window, cx);
		});
		self.remote_visibility = if gh.private || gh.visibility.eq_ignore_ascii_case("private") {
			"private".to_string()
		} else {
			"public".to_string()
		};
		self.remote_allow_squash = gh.allow_squash_merge;
		self.remote_allow_merge = gh.allow_merge_commit;
		self.remote_allow_rebase = gh.allow_rebase_merge;
		self.remote_delete_branch_on_merge = gh.delete_branch_on_merge;
		self.remote_has_issues = gh.has_issues;
		self.remote_has_wiki = gh.has_wiki;
		self.remote_settings_hydrated_for = Some(gh.full_name.clone());
	}

	/// Saves edited remote GitHub repository settings via `gh api -X PATCH`.
	pub(crate) fn save_remote_repository_settings(
		&mut self,
		repo_path: String,
		full_name: String,
		cx: &mut Context<Self>,
	) {
		if self.remote_settings_saving {
			return;
		}
		let patch = gitmanager_core::repo_actions::RemoteRepoSettingsPatch {
			description: Some(self.remote_desc_input.read(cx).value().to_string()),
			default_branch: Some(self.remote_branch_input.read(cx).value().trim().to_string()),
			visibility: Some(self.remote_visibility.clone()),
			allow_squash_merge: Some(self.remote_allow_squash),
			allow_merge_commit: Some(self.remote_allow_merge),
			allow_rebase_merge: Some(self.remote_allow_rebase),
			delete_branch_on_merge: Some(self.remote_delete_branch_on_merge),
			has_issues: Some(self.remote_has_issues),
			has_wiki: Some(self.remote_has_wiki),
		};
		self.remote_settings_saving = true;
		self.repo_operation_status = Some(format!("Saving remote settings for {full_name} via gh CLI…"));
		cx.notify();

		let refresh_path = repo_path.clone();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					gitmanager_core::repo_actions::update_github_repo_settings(&repo_path, &full_name, &patch)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.remote_settings_saving = false;
				match result {
					Ok(msg) => {
						this.repo_operation_status = Some(msg);
						this.remote_settings_hydrated_for = None;
						this.load_repository_detail_ipc(refresh_path, cx);
						this.workspace.update(cx, |store, cx| store.refresh(cx));
					}
					Err(err) => {
						this.repo_operation_status = Some(format!("Remote settings update failed: {err}"));
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	/// Navigates directly to Settings → Accounts and refreshes provider detection if needed.
	pub(crate) fn open_settings_accounts(&mut self, cx: &mut Context<Self>) {
		self.selected_repo_id = None;
		self.page = Page::Settings;
		self.settings_tab = SettingsTab::Accounts;
		if !self.accounts_probed {
			self.refresh_accounts_environment(cx);
		}
		cx.notify();
	}

	/// Saves edited remote GitLab repository settings via `glab api -X PUT`.
	pub(crate) fn save_gitlab_repository_settings(
		&mut self,
		repo_path: String,
		project_path: String,
		cx: &mut Context<Self>,
	) {
		if self.remote_settings_saving {
			return;
		}
		let patch = gitmanager_core::repo_actions::GitLabRepoSettingsPatch {
			description: Some(self.remote_desc_input.read(cx).value().to_string()),
			default_branch: Some(self.remote_branch_input.read(cx).value().trim().to_string()),
			visibility: Some(self.remote_visibility.clone()),
			issues_enabled: Some(self.remote_has_issues),
			merge_requests_enabled: Some(self.remote_has_merge_requests),
			wiki_enabled: Some(self.remote_has_wiki),
			remove_source_branch_after_merge: Some(self.remote_delete_branch_on_merge),
			squash_option: Some(if self.remote_allow_squash {
				"default_on".to_string()
			} else {
				"default_off".to_string()
			}),
		};
		self.remote_settings_saving = true;
		self.repo_operation_status = Some(format!("Saving GitLab settings for {project_path}…"));
		cx.notify();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					gitmanager_core::repo_actions::update_gitlab_repo_settings(&repo_path, &project_path, &patch)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.remote_settings_saving = false;
				match result {
					Ok(msg) => {
						this.repo_operation_status = Some(msg);
						this.workspace.update(cx, |store, cx| store.refresh(cx));
					}
					Err(err) => {
						this.repo_operation_status = Some(format!("GitLab settings update failed: {err}"));
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	/// Saves edited remote GitBucket repository settings using the encrypted OS token.
	pub(crate) fn save_gitbucket_repository_settings(
		&mut self,
		repo_path: String,
		host: String,
		full_name: String,
		cx: &mut Context<Self>,
	) {
		if self.remote_settings_saving {
			return;
		}
		let patch = gitmanager_core::repo_actions::GitBucketRepoSettingsPatch {
			description: Some(self.remote_desc_input.read(cx).value().to_string()),
			default_branch: Some(self.remote_branch_input.read(cx).value().trim().to_string()),
			private: Some(self.remote_visibility == "private"),
			has_issues: Some(self.remote_has_issues),
			has_wiki: Some(self.remote_has_wiki),
		};
		self.remote_settings_saving = true;
		self.repo_operation_status = Some(format!("Saving GitBucket settings for {full_name}…"));
		cx.notify();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					gitmanager_core::repo_actions::update_gitbucket_repo_settings(&repo_path, &host, &full_name, &patch)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.remote_settings_saving = false;
				match result {
					Ok(msg) => {
						this.repo_operation_status = Some(msg);
						this.workspace.update(cx, |store, cx| store.refresh(cx));
					}
					Err(err) => {
						this.repo_operation_status = Some(format!("GitBucket settings update failed: {err}"));
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	/// Loads a local or remote directory listing for the Files & Viewer tab.
	pub(crate) fn load_repository_files(
		&mut self,
		repo_path: String,
		relative_path: String,
		remote: bool,
		cx: &mut Context<Self>,
	) {
		self.loaded_repo_path = Some(repo_path.clone());
		self.browser_path = relative_path.clone();
		self.browser_remote = remote;
		self.browser_loading = true;
		self.browser_error = None;
		cx.notify();

		let expected_repo = repo_path.clone();
		let expected_path = relative_path.clone();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					GitManagerServer::repository_files_from(repo_path, relative_path, if remote { "remote" } else { "local" }.to_string(), None)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				if this.loaded_repo_path.as_deref() != Some(expected_repo.as_str())
					|| this.browser_path != expected_path
					|| this.browser_remote != remote
				{
					return;
				}
				this.browser_loading = false;
				match result {
					Ok(entries) => {
						this.browser_entries = entries;
						this.browser_error = None;
					}
					Err(error) => {
						this.browser_entries.clear();
						this.browser_error = Some(error);
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	/// Loads bounded UTF-8 file contents for the File Viewer pane.
	/// Opens a repository file in a dedicated resizable Mini File Viewer / Editor window.
	pub(crate) fn open_file_in_mini(
		&self,
		repo_path: String,
		relative_path: String,
		remote: bool,
		start_editing: bool,
		cx: &mut Context<Self>,
	) {
		let source = if remote { "remote" } else { "local" }.to_string();
		let filename = relative_path
			.rsplit('/')
			.next()
			.unwrap_or(&relative_path)
			.to_string();
		let options = WindowOptions {
			window_bounds: Some(WindowBounds::centered(None, size(px(780.), px(580.)), cx)),
			window_min_size: Some(size(px(560.), px(400.))),
			titlebar: Some(gpui_kit::TitlebarOptions {
				title: Some(format!("GitManager Mini · {filename}").into()),
				..Default::default()
			}),
			app_id: Some("gitmanager-mini-file".into()),
			..Default::default()
		};
		cx.open_window(options, move |window, cx| {
			let view = cx.new(|cx| {
				MiniSurface::new_file_editor(
					repo_path,
					relative_path,
					source,
					None,
					start_editing,
					window,
					cx,
				)
			});
			cx.new(|cx| Root::new(view, window, cx))
		})
		.detach_and_log_err(cx);
	}

	/// Restarts `gitmanager.server` from Settings -> Troubleshoot and refreshes workspace state.
	pub(crate) fn troubleshoot_restart_server(&mut self, cx: &mut Context<Self>) {
		self.run_action(
			"Restarting background server…",
			GitManagerServer::restart_background_server,
			cx,
		);
	}

	/// Re-registers user-level startup service for `gitmanager.server`.
	pub(crate) fn troubleshoot_register_startup(&mut self, cx: &mut Context<Self>) {
		self.run_action(
			"Repairing background server startup…",
			|| {
				install_background_server_startup()
					.map(|_| "Background server startup registration repaired.".to_string())
			},
			cx,
		);
	}

	/// Resets all app preferences AND clears every repo-specific setting override.
	pub(crate) fn troubleshoot_reset_all_settings(&mut self, cx: &mut Context<Self>) {
		let existing_roots = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.map(|s| s.preferences.scan_roots.clone())
			.unwrap_or_default();
		let mut reset = gitmanager_core::app_preferences::AppPreferences::default();
		reset.first_run_complete = true;
		reset.scan_roots = existing_roots;
		reset.repository_settings.clear();
		self.theme_dark = reset.theme_mode == "dark";
		Theme::change(
			if self.theme_dark { ThemeMode::Dark } else { ThemeMode::Light },
			None,
			cx,
		);
		self.run_action(
			"Resetting all settings and repo overrides…",
			move || {
				GitManagerServer::save_preferences(reset)
					.map(|_| "All settings and repo-specific overrides reset to defaults.".to_string())
			},
			cx,
		);
	}

	pub(crate) fn enqueue_repo_task(
		&mut self,
		repo_name: String,
		disk_path: String,
		kind: &'static str,
		title: String,
		cx: &mut Context<Self>,
	) {
		let request = EnqueueTaskRequest {
			repo_name,
			disk_path,
			kind: kind.to_string(),
			title: Some(title.clone()),
			clone_url: None,
			commit_message: None,
			branch: None,
			paths: None,
		};
		self.run_action(
			"Queuing repository task…",
			move || {
				GitManagerServer::enqueue_task(request)
					.map(|task_id| format!("Queued {title} (task #{task_id})"))
			},
			cx,
		);
	}



	/// Compact Notification Bell icon button that toggles the floating Notifications popover.
	pub(crate) fn render_alerts_button(
		&self,
		store: &WorkspaceStore,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		let unread_count = store
			.snapshot
			.as_ref()
			.map(|snapshot| snapshot.notifications.iter().filter(|item| !item.read).count())
			.unwrap_or(0);
		let dark = self.theme_dark;
		let border_color = cx.theme().border;
		let hover_bg = cx.theme().muted;
		let accent: Hsla = if dark { rgb(0xf06d2f).into() } else { rgb(0xd9571d).into() };
		let mut btn = h_flex()
			.id("main-notifications")
			.cursor_pointer()
			.items_center()
			.justify_center()
			.gap_1p5()
			.h(px(30.))
			.px_2p5()
			.rounded(px(5.))
			.border_1()
			.border_color(if self.notifications_open { accent } else { border_color })
			.bg(if self.notifications_open { hover_bg } else { cx.theme().secondary })
			.hover(move |s| s.bg(hover_bg))
			.on_click(cx.listener(|this, _, _, cx| {
				this.notifications_open = !this.notifications_open;
				this.detail_actions_open = false;
				this.detail_more_open = false;
				this.detail_branch_picker_open = false;
				this.open_file_menu_path = None;
				cx.notify();
			}))
			.child(crate::icons::render_bell_icon(dark));
		if unread_count > 0 {
			btn = btn.child(
				h_flex()
					.items_center()
					.gap_1()
					.child(div().w(px(6.)).h(px(6.)).rounded_full().bg(accent))
					.child(div().text_xs().font_semibold().text_color(accent).child(unread_count.to_string())),
			);
		}
		btn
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

    fn render_repositories(&mut self, store: &WorkspaceStore, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.commit_detail_oid.is_some() {
            return crate::commit_viewer_detail::render_commit_viewer_detail(self, store, cx);
        }
        if let Some(selected_id) = self.selected_repo_id.clone() {
            if let Some(repo) = store
                .snapshot
                .as_ref()
                .and_then(|snapshot| {
                    snapshot
                        .repositories
                        .repositories
                        .iter()
                        .find(|repo| repo.id == selected_id)
                        .cloned()
                })
            {
                return crate::repo_detail::render_repository_detail_view(self, &repo, store, window, cx);
            }
        }
        crate::repo_cards::render_repository_cards_view(self, store, cx)
    }

    fn render_activity(&mut self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        render_activity_detail(self, store, cx)
    }

    #[allow(dead_code)]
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


    #[allow(dead_code)]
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

    #[allow(dead_code)]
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

    #[allow(dead_code)]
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

        if let Some(error) = self.setup_error.as_ref().or(store.error.as_ref()) {
            panel = panel.child(div().text_sm().text_color(cx.theme().colors.danger_foreground).child(error.clone()));
        }
        if let Some(status) = &store.action_status {
            panel = panel.child(div().text_sm().text_color(cx.theme().muted_foreground).child(status.clone()));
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
        let dark = self.theme_dark;
        let border_color = cx.theme().border;
        let accent: Hsla = if dark { rgb(0xf06d2f).into() } else { rgb(0xd9571d).into() };
        let active_tab = self.settings_tab;

        let mut tabs = h_flex()
            .w_full()
            .items_center()
            .gap_5()
            .border_b_1()
            .border_color(border_color);

        for (idx, (tab, label)) in [
            (SettingsTab::General, "General"),
            (SettingsTab::Accounts, "Accounts"),
            (SettingsTab::Troubleshoot, "Troubleshoot"),
        ]
        .into_iter()
        .enumerate()
        {
            let is_active = active_tab == tab;
            let mut item = div()
                .id(("settings-tab", idx as u64))
                .cursor_pointer()
                .pb_2()
                .text_xs()
                .font_medium()
                .text_color(if is_active {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_tab = tab;
                    this.troubleshoot_confirm_reset = false;
                    if tab == SettingsTab::Accounts && !this.accounts_probed {
                        this.refresh_accounts_environment(cx);
                    }
                    cx.notify();
                }))
                .child(label);
            if is_active {
                item = item.border_b_2().border_color(accent);
            }
            tabs = tabs.child(item);
        }

        let body = match active_tab {
            SettingsTab::General => self.render_settings_general(store, cx),
            SettingsTab::Accounts => render_setting_accounts_detail(self, store, cx),
            SettingsTab::Troubleshoot => render_setting_troubleshoot_detail(self, store, cx),
        };

        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(div().text_base().font_semibold().child("Settings"))
                    .child(self.render_alerts_button(store, cx)),
            )
            .child(tabs)
            .child(body)
    }

        fn render_settings_general(&mut self, store: &WorkspaceStore, cx: &mut Context<Self>) -> Div {
        let preferences = store.snapshot.as_ref()
            .map(|snapshot| snapshot.preferences.clone())
            .unwrap_or_default();
        let connected = store.snapshot.is_some();
        let theme_dark = self.theme_dark;
        let theme_label = if theme_dark { "Dark" } else { "Light" };
        div()
            .v_flex()
            .gap_4()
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.workspace.read(cx).clone();
        if store.snapshot.as_ref().is_some_and(|snapshot| !snapshot.preferences.first_run_complete) {
            if !self.setup_handoff_triggered {
                self.setup_handoff_triggered = true;
                cx.defer_in(window, |_this, window, cx| {
                    crate::setup_mini::open_setup_mini_window(cx);
                    window.remove_window();
                });
            }
            return h_flex().id("gitmanager-root-handoff").size_full().bg(cx.theme().background);
        }
        let rail_bg = cx.theme().colors.group_box;
        let canvas_bg = cx.theme().background;
        let status_bg = cx.theme().colors.group_box;
        let chrome_border = cx.theme().border;

        let repo_count = store.snapshot.as_ref().map(|s| s.repositories.repositories.len());
        let active_tasks = store.snapshot.as_ref().map(|s| s.tasks.total_running + s.tasks.total_queued).unwrap_or(0);
        let unread_count = store.snapshot.as_ref()
            .map(|snapshot| snapshot.notifications.iter().filter(|item| !item.read).count())
            .unwrap_or(0);

        let navigation = v_flex()
            .w(px(212.))
            .h_full()
            .gap_1()
            .px_2p5()
            .py_3()
            .bg(rail_bg)
            .border_r_1()
            .border_color(chrome_border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pb_3()
                    .mb_1()
                    .border_b_1()
                    .border_color(chrome_border)
                    .child(
                        img(std::sync::Arc::new(Image::from_bytes(
                            ImageFormat::Png,
                            include_bytes!("../../../frontend/static/image/git-managar-orange_default-black.png").to_vec(),
                        )))
                        .w(px(26.))
                        .h(px(26.)),
                    )
                    .child(
                        v_flex()
                            .child(div().text_sm().font_semibold().child("GitManager"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                            ),
                    ),
            )
            .child(self.nav_button(
                "nav-repositories",
                "Repositories",
                NavIcon::Repositories,
                Page::Repositories,
                repo_count.map(|n| n.to_string()),
                cx,
            ))
            .child(self.nav_button(
                "nav-activity",
                "Activity",
                NavIcon::Activity,
                Page::Activity,
                if active_tasks > 0 { Some(active_tasks.to_string()) } else { None },
                cx,
            ))
            .child(div().flex_1())
            .child(div().w_full().border_t_1().border_color(chrome_border).my_1())
            .child(self.nav_button(
                "nav-settings",
                "Settings",
                NavIcon::Settings,
                Page::Settings,
                None,
                cx,
            ))
            .child(self.nav_button(
                "nav-about",
                "About",
                NavIcon::About,
                Page::About,
                None,
                cx,
            ));

        let content = match self.page {
            Page::Repositories => self.render_repositories(&store, window, cx),
            Page::Activity => self.render_activity(&store, cx),
            Page::Settings => self.render_settings(&store, cx),
            Page::About => self.render_about(cx),
        };

        let main_scroll = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .px_5()
            .py_4()
            .bg(canvas_bg)
            .v_flex()
            .gap_3()
            .child(content);

        let (server_dot_color, server_label): (Hsla, &str) = match &store.snapshot {
            Some(s) if s.server.indexing => (rgb(0xd29922).into(), "Indexing"),
            Some(s) if s.server.suspended => (rgb(0xd29922).into(), "Paused"),
            Some(_) => (rgb(0x2ea043).into(), "Server ready"),
            None if store.loading => (rgb(0xd29922).into(), "Connecting"),
            None => (rgb(0xe5534b).into(), "Disconnected"),
        };
        let status_note = store
            .action_status
            .clone()
            .or_else(|| store.error.clone())
            .unwrap_or_default();

        let status_bar = h_flex()
            .w_full()
            .h(px(26.))
            .px_3()
            .items_center()
            .justify_between()
            .gap_3()
            .bg(status_bg)
            .border_t_1()
            .border_color(chrome_border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(server_dot_color))
                    .child(server_label)
                    .when_some(repo_count, |row, count| {
                        row.child(format!("· {count} repos"))
                    })
                    .when(active_tasks > 0, |row| {
                        row.child(format!("· {active_tasks} queued"))
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_right()
                    .whitespace_nowrap()
                    .truncate()
                    .child(status_note),
            );

        let mut right_pane = v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(main_scroll)
            .child(status_bar);

        if self.notifications_open {
            let hover_bg = cx.theme().muted;
            let mut notification_panel = v_flex()
                .occlude()
                .w(px(380.))
                .max_h(px(440.))
                .overflow_y_scrollbar()
                .gap_2()
                .p_3()
                .bg(rail_bg)
                .border_1()
                .border_color(chrome_border)
                .rounded(px(6.))
                .shadow_lg()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .pb_1p5()
                        .border_b_1()
                        .border_color(chrome_border)
                        .child(div().text_xs().font_semibold().child(if unread_count > 0 {
                            format!("Notifications ({unread_count} unread)")
                        } else {
                            "Notifications".to_string()
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    Button::new("main-alerts-open-mini")
                                        .label("Open Mini")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.notifications_open = false;
                                            this.open_mini(cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("main-alerts-close")
                                        .label("Close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.notifications_open = false;
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            if let Some(snapshot) = &store.snapshot {
                for notification in snapshot.notifications.iter().take(8) {
                    let id = notification.id.clone();
                    let open_id = id.clone();
                    let dismiss_id = id.clone();
                    let key = element_key(&id);
                    notification_panel = notification_panel.child(
                        v_flex()
                            .id(("main-notification-card", key))
                            .cursor_pointer()
                            .gap_1()
                            .p_2()
                            .rounded(px(4.))
                            .border_b_1()
                            .border_color(chrome_border)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener({
                                let notif_repo = notification.repository_path.clone();
                                move |this, _, _, cx| {
                                    this.notifications_open = false;
                                    crate::action_notif_mini::launch_action_notif_mini(
                                        notif_repo.clone(),
                                        open_id.clone(),
                                        cx,
                                    );
                                    cx.notify();
                                }
                            }))
                            .child(div().text_xs().font_semibold().child(notification.title.clone()))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(notification.body.clone()))
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap_1p5()
                                    .child(Button::new(("main-notification-mini", key))
                                        .label("Review")
                                        .on_click(cx.listener({
                                            let notif_repo = notification.repository_path.clone();
                                            move |this, _, _, cx| {
                                                this.notifications_open = false;
                                                crate::action_notif_mini::launch_action_notif_mini(
                                                    notif_repo.clone(),
                                                    id.clone(),
                                                    cx,
                                                );
                                                cx.notify();
                                            }
                                        })))
                                    .child(Button::new(("main-notification-dismiss", key))
                                        .label("Dismiss")
                                        .on_click(cx.listener(move |this, _, _, cx| this.dismiss_notification(dismiss_id.clone(), cx)))),
                            ),
                    );
                }
                if snapshot.notifications.is_empty() {
                    notification_panel = notification_panel.child(
                        div().py_2().text_xs().text_color(cx.theme().muted_foreground).child("No unread notifications."),
                    );
                }
            } else {
                notification_panel = notification_panel.child(
                    div().py_2().text_xs().text_color(cx.theme().muted_foreground).child("Server disconnected."),
                );
            }
            right_pane = right_pane.child(
                div()
                    .absolute()
                    .top(px(52.))
                    .right(px(20.))
                    .child(deferred(notification_panel).with_priority(50)),
            );
        }

        let total_kb_slots = 4usize + repo_count.unwrap_or(0).min(24);
        h_flex()
            .id("gitmanager-root-shell")
            .size_full()
            .items_stretch()
            .bg(canvas_bg)
            .text_color(cx.theme().foreground)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.keyboard_nav_active {
                    this.keyboard_nav_active = false;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let key = event.keystroke.key.as_str();
                if key == "tab" {
                    let count = total_kb_slots.max(4);
                    if !this.keyboard_nav_active {
                        this.keyboard_nav_active = true;
                        this.keyboard_focus_index = 0;
                    } else if event.keystroke.modifiers.shift {
                        this.keyboard_focus_index = if this.keyboard_focus_index == 0 {
                            count - 1
                        } else {
                            this.keyboard_focus_index - 1
                        };
                    } else {
                        this.keyboard_focus_index = (this.keyboard_focus_index + 1) % count;
                    }
                    cx.notify();
                } else if key == "escape" {
                    if this.keyboard_nav_active || this.notifications_open || this.detail_actions_open || this.detail_more_open {
                        this.keyboard_nav_active = false;
                        this.notifications_open = false;
                        this.detail_actions_open = false;
                        this.detail_more_open = false;
                        this.detail_branch_picker_open = false;
                        cx.notify();
                    }
                } else if (key == "enter" || key == "space") && this.keyboard_nav_active {
                    match this.keyboard_focus_index {
                        0 => {
                            this.page = Page::Repositories;
                            this.selected_repo_id = None;
                            this.nav_active_gen = this.nav_active_gen.wrapping_add(1);
                        }
                        1 => {
                            this.page = Page::Activity;
                            this.nav_active_gen = this.nav_active_gen.wrapping_add(1);
                        }
                        2 => {
                            this.page = Page::Settings;
                            this.nav_active_gen = this.nav_active_gen.wrapping_add(1);
                        }
                        3 => {
                            this.page = Page::About;
                            this.nav_active_gen = this.nav_active_gen.wrapping_add(1);
                        }
                        card_slot => {
                            let idx = card_slot - 4;
                            let target = this
                                .workspace
                                .read(cx)
                                .snapshot
                                .as_ref()
                                .and_then(|s| s.repositories.repositories.get(idx))
                                .map(|r| (r.id.clone(), r.path.clone()));
                            if let Some((repo_id, repo_path)) = target {
                                this.page = Page::Repositories;
                                this.selected_repo_id = Some(repo_id);
                                this.detail_transition_gen = this.detail_transition_gen.wrapping_add(1);
                                this.load_repository_detail_ipc(repo_path.clone(), cx);
                                this.load_repository_actions(repo_path, cx);
                            }
                        }
                    }
                    cx.notify();
                }
            }))
            .child(navigation)
            .child(right_pane)
    }
}
