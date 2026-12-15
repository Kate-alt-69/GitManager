//! Dedicated frameless, borderless `--init` & First-Run Setup Mini window (`740 × 490`).
//!
//! Opens immediately on cold start (zero synchronous IPC blocking before window creation)
//! whenever `data/` is freshly initialized, `first_run_complete` is false, or `--init` is passed:
//! 1. **Initializing (`--init` boot stage)**: Ensures `data/` layout, connects to
//!    `gitmanager.server` with automatic retries while the fresh server spins up, and
//!    probes `git` / `gh` in the background.
//! 2. **Workspace**: Interactive folder picker with quick-select detected roots and live
//!    Git repository count + name preview as soon as a folder is chosen.
//! 3. **Preferences**: Interactive Dark/Light live theme preview cards, scanning switches,
//!    and detected Git/GitHub identity summary.
//! 4. **Launching**: Saves preferences, starts the initial scan, opens Main, and closes itself.

use crate::icons::{apply_native_window_icon, display_path, render_brand_logo, render_ring_spinner};
use crate::main_view::focus_or_open_main;
use crate::server::{GitManagerServer, WorkspaceHandle, WorkspaceStore};
use gpui_kit::component::{
	button::Button, h_flex, switch::Switch, v_flex, ActiveTheme as _, Disableable as _,
	StyledExt as _, Theme, ThemeMode,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
	ease_out_quint, Animation, AnimationExt as _, AppContext as _, InteractiveElement as _,
	ParentElement as _, StatefulInteractiveElement as _, Styled as _, WindowControlArea, *,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Opens the frameless, non-resizable `--init` / Setup Mini window centered on screen.
pub fn open_setup_mini_window(cx: &mut App) {
	open_setup_mini_window_with_mode(false, cx);
}

/// Opens the frameless `--init` / Setup Mini window; when `handoff_if_configured` is true
/// (explicit `--init` on an already-configured install), hands off to Main as soon as boot completes.
pub fn open_setup_mini_window_with_mode(handoff_if_configured: bool, cx: &mut App) {
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::centered(None, size(px(740.), px(490.)), cx)),
		window_min_size: Some(size(px(740.), px(490.))),
		titlebar: None,
		window_decorations: Some(WindowDecorations::Client),
		is_resizable: false,
		app_id: Some("gitmanager-setup-mini".into()),
		..Default::default()
	};
	gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| SetupMiniView::new(handoff_if_configured, window, cx));
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	})
	.detach_and_log_err(cx);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupStage {
	Initializing,
	Workspace,
	Preferences,
	Launching,
}

#[derive(Clone, Debug, Default)]
struct FolderPreview {
	scanning: bool,
	repo_count: usize,
	sample_names: Vec<String>,
}

/// Interactive frameless `--init` & onboarding surface for GitManager.
pub struct SetupMiniView {
	workspace: Entity<WorkspaceStore>,
	handoff_if_configured: bool,
	stage: SetupStage,
	stage_anim_gen: u64,
	init_layout_ok: bool,
	init_server_ok: bool,
	init_server_attempts: u8,
	init_tools_ok: bool,
	detected_git_label: Option<String>,
	detected_gh_label: Option<String>,
	selected_root: Option<PathBuf>,
	folder_preview: FolderPreview,
	detected_roots: Vec<(String, PathBuf)>,
	include_hidden: bool,
	index_dependencies: bool,
	show_dependencies: bool,
	register_service: bool,
	theme_dark: bool,
	error: Option<String>,
	status_message: String,
	_store_observer: Subscription,
}

impl SetupMiniView {
	pub fn new(handoff_if_configured: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let observer = cx.observe(&workspace, |_, _, cx| cx.notify());
		let theme_dark = workspace
			.read(cx)
			.snapshot
			.as_ref()
			.map(|s| s.preferences.theme_mode != "light")
			.unwrap_or(true);
		Theme::change(
			if theme_dark {
				ThemeMode::Dark
			} else {
				ThemeMode::Light
			},
			None,
			cx,
		);
		let detected_roots = discover_common_repo_roots();
		let mut view = Self {
			workspace: workspace.clone(),
			handoff_if_configured,
			stage: SetupStage::Initializing,
			stage_anim_gen: 0,
			init_layout_ok: false,
			init_server_ok: workspace.read(cx).snapshot.is_some(),
			init_server_attempts: 0,
			init_tools_ok: false,
			detected_git_label: None,
			detected_gh_label: None,
			selected_root: None,
			folder_preview: FolderPreview::default(),
			detected_roots,
			include_hidden: false,
			index_dependencies: true,
			show_dependencies: true,
			register_service: true,
			theme_dark,
			error: None,
			status_message: "Preparing GitManager workspace and background server…".to_string(),
			_store_observer: observer,
		};
		view.start_cold_boot_sequence(window, cx);
		view
	}

	/// Runs the non-blocking `--init` bootstrap sequence so a fresh launch with deleted
	/// `data/` always shows live progress and retries until `gitmanager.server` is ready.
	fn start_cold_boot_sequence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let workspace = self.workspace.clone();
		let handoff_if_configured = self.handoff_if_configured;
		cx.spawn_in(window, async move |this, cx| {
			// Step 1: Ensure local data directory layout exists immediately
			let layout_res = cx
				.background_spawn(async move { gitmanager_core::storage::ensure_data_layout() })
				.await;
			let _ = this.update(cx, |this, cx| {
				this.init_layout_ok = layout_res.is_ok();
				if let Err(err) = &layout_res {
					this.error = Some(format!("Data layout initialization warning: {err}"));
				}
				cx.notify();
			});

			// Step 2: Connect to gitmanager.server with automatic cold-start retries
			let mut loaded_snapshot = None;
			for attempt in 1..=16u8 {
				let _ = this.update(cx, |this, cx| {
					this.init_server_attempts = attempt;
					this.status_message = if attempt == 1 {
						"Connecting to gitmanager.server…".to_string()
					} else {
						format!("Starting background server (attempt {attempt}/16)…")
					};
					cx.notify();
				});
				let attempt_res = cx
					.background_spawn(async move { GitManagerServer::load_workspace() })
					.await;
				if let Ok(snap) = attempt_res {
					loaded_snapshot = Some(snap);
					break;
				}
				cx.background_executor()
					.timer(Duration::from_millis(350))
					.await;
			}

			// Step 3: Probe Git + GitHub CLI in background (fast, timeout-bounded)
			let env_probe = cx
				.background_spawn(async move {
					let git = gitmanager_core::provider_access::probe_git_account(&[]);
					let gh = gitmanager_core::provider_access::probe_github_cli();
					(git, gh)
				})
				.await;

			let _ = this.update_in(cx, |this, window, cx| {
				let (git, gh) = env_probe;
				this.init_tools_ok = true;
				this.detected_git_label = if git.installed {
					Some(
						git.user_name
							.or(git.user_email)
							.unwrap_or_else(|| "Git installed".to_string()),
					)
				} else {
					None
				};
				this.detected_gh_label = if gh.installed && gh.authenticated {
					Some(
						gh.account_login
							.map(|u| format!("gh: {u}"))
							.unwrap_or_else(|| "gh signed in".to_string()),
					)
				} else if gh.installed {
					Some("gh installed (not signed in)".to_string())
				} else {
					None
				};

				if let Some(snap) = loaded_snapshot {
					this.init_server_ok = true;
					let already_complete = snap.preferences.first_run_complete;
					workspace.update(cx, |store, cx| {
						store.snapshot = Some(std::sync::Arc::new(snap));
						store.loading = false;
						store.error = None;
						cx.notify();
					});
					if handoff_if_configured && already_complete {
						focus_or_open_main(cx);
						window.remove_window();
						return;
					}
				} else {
					workspace.update(cx, |store, cx| store.refresh(cx));
				}

				// Smoothly transition from Initializing -> Workspace
				this.set_stage(SetupStage::Workspace, cx);
			});
		})
		.detach();
	}

	fn set_stage(&mut self, next: SetupStage, cx: &mut Context<Self>) {
		self.stage = next;
		self.stage_anim_gen = self.stage_anim_gen.wrapping_add(1);
		self.error = None;
		cx.notify();
	}

	fn select_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
		self.selected_root = Some(path.clone());
		self.error = None;
		self.folder_preview = FolderPreview {
			scanning: true,
			repo_count: 0,
			sample_names: Vec::new(),
		};
		cx.notify();

		let expected = path.clone();
		cx.spawn(async move |this, cx| {
			let (count, samples) = cx
				.background_spawn(async move { quick_preview_git_repos(&path) })
				.await;
			let _ = this.update(cx, |this, cx| {
				if this.selected_root.as_ref() != Some(&expected) {
					return;
				}
				this.folder_preview = FolderPreview {
					scanning: false,
					repo_count: count,
					sample_names: samples,
				};
				cx.notify();
			});
		})
		.detach();
	}

	fn pick_folder(&mut self, cx: &mut Context<Self>) {
		let receiver = cx.prompt_for_paths(PathPromptOptions {
			files: false,
			directories: true,
			multiple: false,
			prompt: Some("Choose the folder containing your repositories".into()),
		});
		cx.spawn(async move |this, cx| {
			let result = receiver.await;
			let _ = this.update(cx, |this, cx| match result {
				Ok(Ok(Some(paths))) => {
					if let Some(first) = paths.into_iter().next() {
						this.select_root(first, cx);
					}
				}
				Ok(Ok(None)) | Err(_) => {}
				Ok(Err(error)) => {
					this.error = Some(format!("Could not open folder picker: {error}"));
					cx.notify();
				}
			});
		})
		.detach();
	}

	fn finish_and_launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let Some(root) = self.selected_root.clone() else {
			self.error = Some("Choose a repository folder before continuing.".to_string());
			cx.notify();
			return;
		};
		let canonical_root = match std::fs::canonicalize(&root) {
			Ok(path) if path.is_dir() => path,
			Ok(_) => {
				self.error = Some("The selected path is not a directory.".to_string());
				cx.notify();
				return;
			}
			Err(error) => {
				self.error = Some(format!("Selected folder is unavailable: {error}"));
				cx.notify();
				return;
			}
		};

		let mut preferences = self
			.workspace
			.read(cx)
			.snapshot
			.as_ref()
			.map(|s| s.preferences.clone())
			.unwrap_or_default();
		preferences.scan_roots = vec![canonical_root.to_string_lossy().to_string()];
		preferences.include_hidden_dirs = self.include_hidden;
		preferences.index_dependency_repositories = self.index_dependencies;
		preferences.show_dependency_repositories = self.show_dependencies;
		preferences.theme_mode = if self.theme_dark {
			"dark".to_string()
		} else {
			"light".to_string()
		};
		preferences.first_run_complete = true;

		let register_service = self.register_service;
		self.set_stage(SetupStage::Launching, cx);
		self.status_message = "Saving preferences and starting initial scan…".to_string();
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					// Also persist locally so even a cold restart sees first_run_complete = true
					let mut local_prefs = preferences.clone();
					let _ = gitmanager_core::app_preferences::save_background_preferences(&mut local_prefs);
					GitManagerServer::save_preferences(preferences)?;
					GitManagerServer::request_scan()?;
					if register_service {
						let _ = install_background_server_startup();
					}
					Ok::<(), String>(())
				})
				.await;

			let _ = this.update_in(cx, |this, window, cx| match result {
				Ok(()) => {
					this.workspace.update(cx, |store, cx| store.refresh(cx));
					focus_or_open_main(cx);
					window.remove_window();
				}
				Err(error) => {
					this.stage = SetupStage::Preferences;
					this.error = Some(error);
					cx.notify();
				}
			});
		})
		.detach();
	}
}

/// Quickly counts direct & 1-level nested `.git` repositories inside a chosen folder for live preview.
fn quick_preview_git_repos(root: &Path) -> (usize, Vec<String>) {
	let mut count = 0usize;
	let mut samples = Vec::new();
	if root.join(".git").exists() {
		count += 1;
		if let Some(name) = root.file_name().and_then(|n| n.to_str()) {
			samples.push(name.to_string());
		}
		return (count, samples);
	}
	let Ok(entries) = std::fs::read_dir(root) else {
		return (0, Vec::new());
	};
	for entry in entries.flatten() {
		let path = entry.path();
		if !path.is_dir() {
			continue;
		}
		let name = entry.file_name().to_string_lossy().to_string();
		if name.starts_with('.') || name == "node_modules" || name == "target" {
			continue;
		}
		if path.join(".git").exists() {
			count += 1;
			if samples.len() < 4 {
				samples.push(name);
			}
		} else if let Ok(sub_entries) = std::fs::read_dir(&path) {
			for sub in sub_entries.flatten() {
				let sp = sub.path();
				if sp.is_dir() && sp.join(".git").exists() {
					count += 1;
					if samples.len() < 4 {
						samples.push(sub.file_name().to_string_lossy().to_string());
					}
				}
			}
		}
	}
	(count, samples)
}

fn discover_common_repo_roots() -> Vec<(String, PathBuf)> {
	let mut found = Vec::new();
	let mut candidates: Vec<(String, PathBuf)> = Vec::new();
	if let Some(home) = std::env::var_os("USERPROFILE")
		.or_else(|| std::env::var_os("HOME"))
		.map(PathBuf::from)
	{
		candidates.push(("Projects".to_string(), home.join("Projects")));
		candidates.push(("GitHub".to_string(), home.join("Documents").join("GitHub")));
		candidates.push(("source/repos".to_string(), home.join("source").join("repos")));
		candidates.push(("Code".to_string(), home.join("Code")));
		candidates.push(("Repos".to_string(), home.join("Repos")));
	}
	for (label, path) in candidates {
		if path.is_dir() && found.len() < 4 {
			found.push((label, path));
		}
	}
	found
}

fn install_background_server_startup() -> Result<(), String> {
	let current = std::env::current_exe()
		.map_err(|error| format!("Could not resolve GitManager executable: {error}"))?;
	let parent = current
		.parent()
		.ok_or_else(|| "Could not resolve GitManager installation folder.".to_string())?;
	let binary_name = if cfg!(windows) {
		"gitmanager.server.exe"
	} else {
		"gitmanager.server"
	};
	let server = parent.join(binary_name);
	if !server.is_file() {
		return Err("gitmanager.server binary not found alongside gitmanager.".to_string());
	}
	let mut cmd = std::process::Command::new(&server);
	cmd.arg("--install-user-service");
	#[cfg(target_os = "windows")]
	{
		use std::os::windows::process::CommandExt;
		cmd.creation_flags(0x0800_0000);
	}
	let status = cmd
		.status()
		.map_err(|error| format!("Could not register background server: {error}"))?;
	if status.success() {
		Ok(())
	} else {
		Err(format!("Service registration exited with status {status}"))
	}
}

impl Render for SetupMiniView {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let dark = self.theme_dark;
		let border_color = cx.theme().border;
		let bg_color = cx.theme().background;
		let rail_bg = cx.theme().colors.group_box;
		let subtle_bg = cx.theme().secondary;
		let hover_bg = cx.theme().muted;
		let dim_color = cx.theme().muted_foreground;
		let fg_color = cx.theme().foreground;
		let accent: Hsla = if dark {
			rgb(0xf06d2f).into()
		} else {
			rgb(0xd9571d).into()
		};
		let accent_soft: Hsla = if dark {
			rgba(0xf06d2f18).into()
		} else {
			rgba(0xd9571d14).into()
		};
		let ok_green: Hsla = if dark {
			rgb(0x3fb950).into()
		} else {
			rgb(0x1a7f37).into()
		};
		let err_color = cx.theme().colors.danger_foreground;

		let server_ready = self.init_server_ok || self.workspace.read(cx).snapshot.is_some();

		// Interactive step rail item (completed steps are clickable to jump back)
		let step_row = |id: &'static str,
		                num: &'static str,
		                title: &'static str,
		                subtitle: &'static str,
		                active: bool,
		                done: bool,
		                target_stage: Option<SetupStage>| {
			let badge_bg = if done {
				ok_green
			} else if active {
				accent
			} else {
				subtle_bg
			};
			let badge_fg: Hsla = if done || active {
				rgb(0xffffff).into()
			} else {
				dim_color
			};
			let mut row = h_flex()
				.id(id)
				.w_full()
				.items_center()
				.gap_2p5()
				.px_2()
				.py_2()
				.rounded(px(6.))
				.when(active, |r| r.bg(accent_soft))
				.when(done && target_stage.is_some(), |r| {
					r.cursor_pointer().hover(move |s| s.bg(hover_bg))
				})
				.child(
					div()
						.w(px(22.))
						.h(px(22.))
						.rounded_full()
						.bg(badge_bg)
						.border_1()
						.border_color(if done || active { badge_bg } else { border_color })
						.flex()
						.items_center()
						.justify_center()
						.flex_shrink_0()
						.text_xs()
						.font_semibold()
						.text_color(badge_fg)
						.child(if done { "✓" } else { num }),
				)
				.child(
					v_flex()
						.min_w_0()
						.flex_1()
						.gap_0p5()
						.child(
							div()
								.text_xs()
								.font_semibold()
								.text_color(if active || done { fg_color } else { dim_color })
								.child(title),
						)
						.child(div().text_xs().text_color(dim_color).child(subtitle)),
				);
			if done {
				if let Some(dest) = target_stage {
					row = row.on_click(cx.listener(move |this, _, _, cx| {
						this.set_stage(dest, cx);
					}));
				}
			}
			row
		};

		let left_rail = v_flex()
			.w(px(224.))
			.h_full()
			.flex_shrink_0()
			.bg(rail_bg)
			.border_r_1()
			.border_color(border_color)
			.p_4()
			.justify_between()
			.child(
				v_flex()
					.gap_5()
					.child(
						h_flex()
							.w_full()
							.window_control_area(WindowControlArea::Drag)
							.items_center()
							.gap_2p5()
							.child(render_brand_logo(30.0))
							.child(
								v_flex()
									.child(div().text_sm().font_bold().child("GitManager"))
									.child(
										div()
											.text_xs()
											.text_color(dim_color)
											.child("Interactive Setup"),
									),
							),
					)
					.child(
						v_flex()
							.w_full()
							.gap_1()
							.child(step_row(
								"step-init",
								"0",
								"Initialize",
								"Server & CLI probe",
								self.stage == SetupStage::Initializing,
								self.stage != SetupStage::Initializing,
								None,
							))
							.child(step_row(
								"step-workspace",
								"1",
								"Workspace",
								"Pick repository root",
								self.stage == SetupStage::Workspace,
								matches!(self.stage, SetupStage::Preferences | SetupStage::Launching),
								Some(SetupStage::Workspace),
							))
							.child(step_row(
								"step-prefs",
								"2",
								"Preferences",
								"Theme & indexing",
								self.stage == SetupStage::Preferences,
								self.stage == SetupStage::Launching,
								Some(SetupStage::Preferences),
							))
							.child(step_row(
								"step-launch",
								"3",
								"Launch",
								"Start indexing",
								self.stage == SetupStage::Launching,
								false,
								None,
							)),
					),
			)
			.child(
				v_flex()
					.gap_1p5()
					.pt_3()
					.border_t_1()
					.border_color(border_color)
					.child(
						h_flex()
							.items_center()
							.gap_1p5()
							.text_xs()
							.text_color(if server_ready { ok_green } else { dim_color })
							.child(
								div()
									.w(px(7.))
									.h(px(7.))
									.rounded_full()
									.bg(if server_ready { ok_green } else { accent }),
							)
							.child(if server_ready {
								"Server ready"
							} else {
								"Starting server…"
							}),
					)
					.when_some(self.detected_gh_label.clone(), |col, gh| {
						col.child(div().text_xs().text_color(dim_color).child(gh))
					}),
			);

		let step_header_label = match self.stage {
			SetupStage::Initializing => "Initializing · Cold Start",
			SetupStage::Workspace => "Step 1 of 2 · Workspace",
			SetupStage::Preferences => "Step 2 of 2 · Preferences",
			SetupStage::Launching => "Launching GitManager",
		};

		let top_strip = h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.px_5()
			.pt_3()
			.pb_1()
			.child(
				div()
					.flex_1()
					.h(px(24.))
					.window_control_area(WindowControlArea::Drag)
					.flex()
					.items_center()
					.text_xs()
					.font_medium()
					.text_color(dim_color)
					.child(step_header_label),
			)
			.child(
				div()
					.id("setup-mini-close")
					.cursor_pointer()
					.w(px(26.))
					.h(px(26.))
					.rounded(px(5.))
					.flex()
					.items_center()
					.justify_center()
					.text_xs()
					.text_color(dim_color)
					.hover(move |s| s.bg(hover_bg).text_color(fg_color))
					.on_click(cx.listener(|_, _, window, _| {
						window.remove_window();
					}))
					.child("×"),
			);

		// Stage content body
		let stage_body: Div = match self.stage {
			SetupStage::Initializing => {
				let boot_item = |label: &'static str, detail: String, done: bool| {
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.px_3()
						.py_2p5()
						.bg(rail_bg)
						.border_1()
						.border_color(if done { ok_green } else { border_color })
						.rounded(px(6.))
						.child(
							h_flex()
								.items_center()
								.gap_2p5()
								.child(
									div()
										.w(px(8.))
										.h(px(8.))
										.rounded_full()
										.bg(if done { ok_green } else { accent }),
								)
								.child(div().text_xs().font_semibold().child(label)),
						)
						.child(div().text_xs().text_color(dim_color).child(detail))
				};

				v_flex()
					.w_full()
					.flex_1()
					.justify_center()
					.gap_4()
					.child(
						h_flex()
							.items_center()
							.gap_3()
							.child(render_ring_spinner("setup-init-spinner", 22.0, self.theme_dark, None))
							.child(
								v_flex()
									.gap_0p5()
									.child(div().text_lg().font_bold().child("Starting GitManager"))
									.child(
										div()
											.text_xs()
											.text_color(dim_color)
											.child(self.status_message.clone()),
									),
							),
					)
					.child(
						v_flex()
							.w_full()
							.gap_2()
							.child(boot_item(
								"Workspace Layout",
								if self.init_layout_ok {
									"Ready".to_string()
								} else {
									"Creating data/…".to_string()
								},
								self.init_layout_ok,
							))
							.child(boot_item(
								"Background Server",
								if server_ready {
									"Connected".to_string()
								} else if self.init_server_attempts > 1 {
									format!("Waiting for pipe ({}/16)…", self.init_server_attempts)
								} else {
									"Connecting…".to_string()
								},
								server_ready,
							))
							.child(boot_item(
								"Git & Provider CLIs",
								if self.init_tools_ok {
									self.detected_gh_label
										.clone()
										.or_else(|| self.detected_git_label.clone())
										.unwrap_or_else(|| "Checked".to_string())
								} else {
									"Detecting…".to_string()
								},
								self.init_tools_ok,
							)),
					)
			}
			SetupStage::Workspace => {
				let folder_text = self
					.selected_root
					.as_ref()
					.map(|p| display_path(&p.to_string_lossy()))
					.unwrap_or_else(|| "Click Browse or pick a detected folder below…".to_string());
				let has_folder = self.selected_root.is_some();

				let mut quick_chips = h_flex().w_full().flex_wrap().items_center().gap_1p5();
				for (idx, (label, path)) in self.detected_roots.iter().enumerate() {
					let selected = self.selected_root.as_ref() == Some(path);
					let target_path = path.clone();
					quick_chips = quick_chips.child(
						div()
							.id(("setup-detected-root", idx as u64))
							.cursor_pointer()
							.px_2p5()
							.py_1()
							.rounded(px(5.))
							.bg(if selected { accent_soft } else { subtle_bg })
							.border_1()
							.border_color(if selected { accent } else { border_color })
							.text_xs()
							.font_medium()
							.text_color(if selected { accent } else { fg_color })
							.hover(move |s| s.bg(hover_bg))
							.on_click(cx.listener(move |this, _, _, cx| {
								this.select_root(target_path.clone(), cx);
							}))
							.child(if selected {
								format!("✓ {label}")
							} else {
								label.clone()
							}),
					);
				}

				let mut preview_box = v_flex()
					.w_full()
					.p_3()
					.gap_2()
					.bg(rail_bg)
					.border_1()
					.border_color(if has_folder { accent } else { border_color })
					.rounded(px(7.))
					.child(
						h_flex()
							.w_full()
							.items_center()
							.justify_between()
							.gap_3()
							.child(
								div()
									.min_w_0()
									.flex_1()
									.truncate()
									.text_sm()
									.font_medium()
									.text_color(if has_folder { fg_color } else { dim_color })
									.child(folder_text),
							)
							.child(
								Button::new("setup-mini-browse")
									.label("Browse…")
									.on_click(cx.listener(|this, _, _, cx| {
										this.pick_folder(cx);
									})),
							),
					);

				if has_folder {
					let preview_line = if self.folder_preview.scanning {
						"Scanning folder for Git repositories…".to_string()
					} else if self.folder_preview.repo_count == 0 {
						"No .git repositories detected at top level (deep scan will still run).".to_string()
					} else {
						let sample = self.folder_preview.sample_names.join(", ");
						if self.folder_preview.repo_count > self.folder_preview.sample_names.len() {
							format!(
								"✓ {} Git repositories found ({}, …)",
								self.folder_preview.repo_count, sample
							)
						} else {
							format!(
								"✓ {} Git repository(s) found ({})",
								self.folder_preview.repo_count, sample
							)
						}
					};
					preview_box = preview_box.child(
						div()
							.text_xs()
							.text_color(if self.folder_preview.repo_count > 0 {
								ok_green
							} else {
								dim_color
							})
							.child(preview_line),
					);
				}

				let mut col = v_flex()
					.w_full()
					.gap_3p5()
					.child(
						v_flex()
							.gap_1()
							.child(div().text_lg().font_bold().child("Choose your workspace"))
							.child(
								div()
									.text_xs()
									.text_color(dim_color)
									.child("Select the parent folder where your Git repositories live. GitManager scans beneath it without moving or modifying files."),
							),
					)
					.child(preview_box);

				if !self.detected_roots.is_empty() {
					col = col.child(
						v_flex()
							.gap_1p5()
							.child(
								div()
									.text_xs()
									.font_medium()
									.text_color(dim_color)
									.child("Quick-pick detected folders"),
							)
							.child(quick_chips),
					);
				}
				col
			}
			SetupStage::Preferences => {
				let theme_card = |id: &'static str,
				                  label: &'static str,
				                  preview_bg: Hsla,
				                  preview_bar: Hsla,
				                  selected: bool,
				                  target_dark: bool| {
					v_flex()
						.id(id)
						.flex_1()
						.cursor_pointer()
						.p_2p5()
						.gap_2()
						.bg(if selected { accent_soft } else { rail_bg })
						.border_1()
						.border_color(if selected { accent } else { border_color })
						.rounded(px(7.))
						.on_click(cx.listener(move |this, _, _, cx| {
							this.theme_dark = target_dark;
							Theme::change(
								if target_dark {
									ThemeMode::Dark
								} else {
									ThemeMode::Light
								},
								None,
								cx,
							);
							cx.notify();
						}))
						.child(
							div()
								.w_full()
								.h(px(36.))
								.rounded(px(4.))
								.bg(preview_bg)
								.border_1()
								.border_color(border_color)
								.p_1p5()
								.flex()
								.items_center()
								.gap_1p5()
								.child(div().w(px(14.)).h_full().rounded(px(2.)).bg(preview_bar))
								.child(
									v_flex()
										.flex_1()
										.gap_1()
										.child(div().w(px(48.)).h(px(6.)).rounded(px(2.)).bg(accent))
										.child(div().w_full().h(px(5.)).rounded(px(2.)).bg(preview_bar)),
								),
						)
						.child(
							h_flex()
								.items_center()
								.justify_between()
								.child(div().text_xs().font_semibold().child(label))
								.child(
									div()
										.text_xs()
										.text_color(if selected { accent } else { dim_color })
										.child(if selected { "✓ Active" } else { "Select" }),
								),
						)
				};

				let pref_row = |id: &'static str,
				                title: &'static str,
				                subtitle: &'static str,
				                checked: bool,
				                on_change: Box<dyn Fn(&mut SetupMiniView, bool)>| {
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.bg(rail_bg)
						.border_1()
						.border_color(border_color)
						.rounded(px(6.))
						.child(
							v_flex()
								.gap_0p5()
								.child(div().text_xs().font_semibold().child(title))
								.child(div().text_xs().text_color(dim_color).child(subtitle)),
						)
						.child(
							Switch::new(id)
								.checked(checked)
								.on_click(cx.listener(move |this, next: &bool, _, cx| {
									on_change(this, *next);
									cx.notify();
								})),
						)
				};

				v_flex()
					.w_full()
					.gap_3()
					.child(
						v_flex()
							.gap_0p5()
							.child(div().text_lg().font_bold().child("Appearance & scanning"))
							.child(
								div()
									.text_xs()
									.text_color(dim_color)
									.child("Click a theme card to preview it live. You can adjust any option later in Settings."),
							),
					)
					.child(
						h_flex()
							.w_full()
							.gap_2p5()
							.child(theme_card(
								"setup-theme-dark",
								"Dark",
								rgb(0x111317).into(),
								rgb(0x252932).into(),
								self.theme_dark,
								true,
							))
							.child(theme_card(
								"setup-theme-light",
								"Light",
								rgb(0xf6f7f9).into(),
								rgb(0xd8dde6).into(),
								!self.theme_dark,
								false,
							)),
					)
					.child(
						v_flex()
							.w_full()
							.gap_1p5()
							.child(pref_row(
								"setup-pref-hidden",
								"Index hidden directories",
								"Include dot-prefixed folders during workspace scans.",
								self.include_hidden,
								Box::new(|this, v| this.include_hidden = v),
							))
							.child(pref_row(
								"setup-pref-deps",
								"Index dependency repositories",
								"Track nested vendor / dependency repos separately.",
								self.index_dependencies,
								Box::new(|this, v| this.index_dependencies = v),
							))
							.child(pref_row(
								"setup-pref-service",
								"Start background server at sign-in",
								"Keep repository index and notifications warm in the background.",
								self.register_service,
								Box::new(|this, v| this.register_service = v),
							)),
					)
			}
			SetupStage::Launching => v_flex()
				.w_full()
				.flex_1()
				.items_center()
				.justify_center()
				.gap_3()
				.child(render_ring_spinner("setup-launch-spinner", 28.0, self.theme_dark, None))
				.child(div().text_base().font_semibold().child("Launching GitManager"))
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child(self.status_message.clone()),
				),
		};

		let animated_body = stage_body.with_animation(
			("setup-stage-anim", self.stage_anim_gen),
			Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
			|el, delta| el.opacity(0.2 + 0.8 * delta).mt(px((1.0 - delta) * 8.0)),
		);

		let footer: Div = match self.stage {
			SetupStage::Initializing => h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.pt_3()
				.border_t_1()
				.border_color(border_color)
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child("Preparing your environment automatically…"),
				)
				.child(
					Button::new("setup-skip-init")
						.label("Continue now →")
						.on_click(cx.listener(|this, _, _, cx| {
							this.set_stage(SetupStage::Workspace, cx);
						})),
				),
			SetupStage::Workspace => h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.pt_3()
				.border_t_1()
				.border_color(border_color)
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child(if self.selected_root.is_some() {
							"Ready to configure preferences."
						} else {
							"Select a workspace folder to continue."
						}),
				)
				.child(
					Button::new("setup-next-prefs")
						.label("Continue →")
						.disabled(self.selected_root.is_none())
						.on_click(cx.listener(|this, _, _, cx| {
							this.set_stage(SetupStage::Preferences, cx);
						})),
				),
			SetupStage::Preferences => h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.pt_3()
				.border_t_1()
				.border_color(border_color)
				.child(
					Button::new("setup-back-workspace")
						.label("← Back")
						.on_click(cx.listener(|this, _, _, cx| {
							this.set_stage(SetupStage::Workspace, cx);
						})),
				)
				.child(
					Button::new("setup-finish-launch")
						.label("Finish & Open GitManager →")
						.on_click(cx.listener(|this, _, window, cx| {
							this.finish_and_launch(window, cx);
						})),
				),
			SetupStage::Launching => h_flex().w_full().pt_3(),
		};

		let mut right_pane = v_flex()
			.flex_1()
			.min_w_0()
			.h_full()
			.justify_between()
			.child(top_strip)
			.child(
				v_flex()
					.flex_1()
					.min_h_0()
					.px_5()
					.py_3()
					.justify_between()
					.child(animated_body)
					.when_some(self.error.clone(), |col, err| {
						col.child(div().text_xs().text_color(err_color).child(err))
					})
					.child(footer),
			);

		if !dark {
			right_pane = right_pane.bg(bg_color);
		}

		h_flex()
			.size_full()
			.bg(bg_color)
			.text_color(fg_color)
			.border_1()
			.border_color(border_color)
			.rounded(px(8.))
			.overflow_hidden()
			.child(left_rail)
			.child(right_pane)
	}
}
