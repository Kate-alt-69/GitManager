//! Centered Mini panels for editing repository-level Git files:
//! - `--panel=git-gitignore-setting` (Create / Edit `.gitignore`)
//! - `--panel=git-submodules-setting` (Add / Manage `.gitmodules` submodules)
//!
//! Designed as a clean, modular starter UI template ready for visual styling passes.

use crate::icons::apply_native_window_icon;
use crate::mini_config::{MiniLaunchConfig, MiniSize, MiniSpawnLocation, MiniTarget};
use gitmanager_core::git_files::{
	add_submodule, extract_gitignore_rules, gitignore_template, load_gitignore, load_submodules,
	remove_submodule, save_gitignore, sync_and_update_submodules, GitSubmoduleEntry,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_kit::component::{
	button::Button,
	h_flex,
	input::{Input, InputState},
	v_flex, ActiveTheme as _, Disableable as _, StyledExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, *};
use std::path::PathBuf;

/// Builds the full Mini CLI arguments for `.gitignore` settings.
pub fn build_gitignore_mini_cli_args(repo_path: &str) -> Vec<String> {
	vec![
		"--mini".to_string(),
		"--panel=git-gitignore-setting".to_string(),
		format!("--target=path:{repo_path}"),
		"--set-size=560x520".to_string(),
		"--able-to-maximise=false".to_string(),
		"--spawn-location=center-screen".to_string(),
	]
}

/// Builds the full Mini CLI arguments for `.gitmodules` (submodules) settings.
pub fn build_submodules_mini_cli_args(repo_path: &str) -> Vec<String> {
	vec![
		"--mini".to_string(),
		"--panel=git-submodules-setting".to_string(),
		format!("--target=path:{repo_path}"),
		"--set-size=600x520".to_string(),
		"--able-to-maximise=false".to_string(),
		"--spawn-location=center-screen".to_string(),
	]
}

/// Launches the `.gitignore` Mini panel (spawning a centered Mini process with in-process fallback).
pub fn launch_gitignore_mini(repo_path: String, cx: &mut App) {
	if let Ok(exe) = std::env::current_exe() {
		let args = build_gitignore_mini_cli_args(&repo_path);
		if std::process::Command::new(&exe).args(&args).spawn().is_ok() {
			return;
		}
	}
	let config = MiniLaunchConfig {
		panel: "git-gitignore-setting".to_string(),
		info: None,
		target: MiniTarget::Path(PathBuf::from(&repo_path)),
		target_type: None,
		size: MiniSize::Resizable {
			width: 560,
			height: 520,
		},
		able_to_maximise: false,
		spawn_location: MiniSpawnLocation::CenterScreen,
	};
	open_gitignore_mini_window(config, cx);
}

/// Launches the `.gitmodules` Mini panel (spawning a centered Mini process with in-process fallback).
pub fn launch_submodules_mini(repo_path: String, cx: &mut App) {
	if let Ok(exe) = std::env::current_exe() {
		let args = build_submodules_mini_cli_args(&repo_path);
		if std::process::Command::new(&exe).args(&args).spawn().is_ok() {
			return;
		}
	}
	let config = MiniLaunchConfig {
		panel: "git-submodules-setting".to_string(),
		info: None,
		target: MiniTarget::Path(PathBuf::from(&repo_path)),
		target_type: None,
		size: MiniSize::Resizable {
			width: 600,
			height: 520,
		},
		able_to_maximise: false,
		spawn_location: MiniSpawnLocation::CenterScreen,
	};
	open_submodules_mini_window(config, cx);
}

fn resolve_target_path(config: &MiniLaunchConfig) -> PathBuf {
	match &config.target {
		MiniTarget::Path(p) => p.clone(),
		MiniTarget::Repository(r) => PathBuf::from(r),
	}
}

fn build_centered_window_options(
	config: &MiniLaunchConfig,
	title: String,
	default_w: f32,
	default_h: f32,
	cx: &App,
) -> WindowOptions {
	let (w, h) = match config.size {
		MiniSize::Fixed { width, height } | MiniSize::Resizable { width, height } => {
			(width as f32, height as f32)
		}
	};
	let width = if w > 0.0 { w } else { default_w };
	let height = if h > 0.0 { h } else { default_h };
	let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
	WindowOptions {
		window_bounds: Some(WindowBounds::Windowed(bounds)),
		titlebar: Some(TitlebarOptions {
			title: Some(title.into()),
			..Default::default()
		}),
		is_resizable: matches!(config.size, MiniSize::Resizable { .. }),
		is_minimizable: true,
		app_id: Some("gitmanager-mini".into()),
		..Default::default()
	}
}

/// Opens the centered `.gitignore` Mini window.
pub fn open_gitignore_mini_window(config: MiniLaunchConfig, cx: &mut App) {
	let repo_path = resolve_target_path(&config);
	let repo_name = repo_path
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("Repository")
		.to_string();
	let exists = gitmanager_core::git_files::repo_has_gitignore(&repo_path);
	let title = if exists {
		format!("GitManager Mini · Edit .gitignore — {repo_name}")
	} else {
		format!("GitManager Mini · Create .gitignore — {repo_name}")
	};
	let options = build_centered_window_options(&config, title, 560.0, 520.0, cx);
	let _ = gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| GitIgnoreMiniView::new(repo_path, window, cx));
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	});
}

/// Opens the centered `.gitmodules` (Submodules) Mini window.
pub fn open_submodules_mini_window(config: MiniLaunchConfig, cx: &mut App) {
	let repo_path = resolve_target_path(&config);
	let repo_name = repo_path
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("Repository")
		.to_string();
	let exists = gitmanager_core::git_files::repo_has_gitmodules(&repo_path);
	let title = if exists {
		format!("GitManager Mini · Submodules — {repo_name}")
	} else {
		format!("GitManager Mini · Add Submodule — {repo_name}")
	};
	let options = build_centered_window_options(&config, title, 600.0, 520.0, cx);
	let _ = gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| GitSubmodulesMiniView::new(repo_path, window, cx));
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	});
}

// ---------------------------------------------------------------------------
// .gitignore Mini Panel (Starter UI Template)
// ---------------------------------------------------------------------------

pub struct GitIgnoreMiniView {
	repo_path: PathBuf,
	exists: bool,
	raw_content: String,
	rules: Vec<String>,
	pattern_input: Entity<InputState>,
	dirty: bool,
	status_message: Option<String>,
	error_message: Option<String>,
}

impl GitIgnoreMiniView {
	pub fn new(repo_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
		let pattern_input = cx.new(|cx| {
			InputState::new(window, cx).placeholder("Add ignore pattern (e.g. target/, *.log, .env)")
		});
		let (exists, raw_content, rules, error_message) = match load_gitignore(&repo_path) {
			Ok(doc) => (doc.exists, doc.raw_content, doc.rules, None),
			Err(err) => (false, String::new(), Vec::new(), Some(err)),
		};
		Self {
			repo_path,
			exists,
			raw_content,
			rules,
			pattern_input,
			dirty: false,
			status_message: None,
			error_message,
		}
	}

	fn append_pattern(&mut self, pattern: &str) {
		let trimmed = pattern.trim();
		if trimmed.is_empty() {
			return;
		}
		if self.rules.iter().any(|r| r == trimmed) {
			return;
		}
		if !self.raw_content.is_empty() && !self.raw_content.ends_with('\n') {
			self.raw_content.push('\n');
		}
		self.raw_content.push_str(trimmed);
		self.raw_content.push('\n');
		self.rules = extract_gitignore_rules(&self.raw_content);
		self.dirty = true;
		self.error_message = None;
		self.status_message = Some(format!("Added pattern: {trimmed}"));
	}

	fn remove_pattern(&mut self, target: &str) {
		let filtered: Vec<&str> = self
			.raw_content
			.lines()
			.filter(|line| line.trim() != target)
			.collect();
		self.raw_content = if filtered.is_empty() {
			String::new()
		} else {
			format!("{}\n", filtered.join("\n"))
		};
		self.rules = extract_gitignore_rules(&self.raw_content);
		self.dirty = true;
		self.status_message = Some(format!("Removed pattern: {target}"));
	}

	fn apply_template(&mut self, template_id: &str, label: &str) {
		let tpl = gitignore_template(template_id);
		if tpl.is_empty() {
			return;
		}
		if !self.raw_content.is_empty() && !self.raw_content.ends_with('\n') {
			self.raw_content.push('\n');
		}
		if !self.raw_content.is_empty() {
			self.raw_content.push('\n');
		}
		self.raw_content.push_str(tpl);
		self.rules = extract_gitignore_rules(&self.raw_content);
		self.dirty = true;
		self.error_message = None;
		self.status_message = Some(format!("Applied {label} starter template."));
	}

	fn save(&mut self) {
		match save_gitignore(&self.repo_path, &self.raw_content) {
			Ok(doc) => {
				self.exists = doc.exists;
				self.raw_content = doc.raw_content;
				self.rules = doc.rules;
				self.dirty = false;
				self.error_message = None;
				self.status_message = Some("Saved .gitignore cleanly.".to_string());
			}
			Err(err) => {
				self.error_message = Some(err);
			}
		}
	}
}

impl Render for GitIgnoreMiniView {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let bg = cx.theme().background;
		let surface = cx.theme().secondary;
		let border = cx.theme().border;
		let fg = cx.theme().foreground;
		let dim = cx.theme().muted_foreground;
		let accent = cx.theme().primary;

		let heading = if self.exists {
			"Edit .gitignore"
		} else {
			"Create .gitignore"
		};

		let mut rules_list = v_flex().w_full().gap_1();
		if self.rules.is_empty() {
			rules_list = rules_list.child(
				div()
					.w_full()
					.p_4()
					.rounded(px(6.))
					.bg(surface)
					.border_1()
					.border_color(border)
					.text_xs()
					.text_color(dim)
					.child("No ignore rules yet. Add a pattern above or apply a starter template."),
			);
		} else {
			for (idx, rule) in self.rules.iter().enumerate() {
				let rule_to_remove = rule.clone();
				rules_list = rules_list.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.px_3()
						.py(px(6.))
						.rounded(px(6.))
						.bg(surface)
						.border_1()
						.border_color(border)
						.child(div().text_xs().text_color(fg).child(rule.clone()))
						.child(
							Button::new(("rm-gitignore-rule", idx as u64))
								.label("Remove")
								.on_click(cx.listener(move |this, _, _, cx| {
									this.remove_pattern(&rule_to_remove);
									cx.notify();
								})),
						),
				);
			}
		}

		v_flex()
			.size_full()
			.bg(bg)
			.text_color(fg)
			.p_4()
			.gap_3()
			// Header
			.child(
				v_flex()
					.gap_0p5()
					.child(div().text_base().font_bold().child(heading))
					.child(
						div()
							.text_xs()
							.text_color(dim)
							.child(self.repo_path.display().to_string()),
					),
			)
			// Starter templates strip
			.child(
				h_flex()
					.w_full()
					.items_center()
					.gap_1p5()
					.child(div().text_xs().text_color(dim).child("Templates:"))
					.child(Button::new("tpl-rust").label("+ Rust").on_click(cx.listener(
						|this, _, _, cx| {
							this.apply_template("rust", "Rust");
							cx.notify();
						},
					)))
					.child(Button::new("tpl-node").label("+ Node").on_click(cx.listener(
						|this, _, _, cx| {
							this.apply_template("node", "Node");
							cx.notify();
						},
					)))
					.child(
						Button::new("tpl-python")
							.label("+ Python")
							.on_click(cx.listener(|this, _, _, cx| {
								this.apply_template("python", "Python");
								cx.notify();
							})),
					)
					.child(
						Button::new("tpl-general")
							.label("+ OS / IDE")
							.on_click(cx.listener(|this, _, _, cx| {
								this.apply_template("general", "OS / IDE");
								cx.notify();
							})),
					),
			)
			// Add pattern input row
			.child(
				h_flex()
					.w_full()
					.items_center()
					.gap_2()
					.child(div().flex_1().child(Input::new(&self.pattern_input)))
					.child(Button::new("add-gitignore-rule").label("Add Rule").on_click(
						cx.listener(|this, _, window, cx| {
							let val = this.pattern_input.read(cx).value().to_string();
							this.append_pattern(&val);
							this.pattern_input.update(cx, |input, cx| {
								input.set_value("", window, cx);
							});
							cx.notify();
						}),
					)),
			)
			// Rules list
			.child(
				div()
					.w_full()
					.flex_1()
					.min_h_0()
					.overflow_y_scrollbar()
					.child(rules_list),
			)
			// Status / Error
			.when_some(self.error_message.clone(), |el, err| {
				el.child(div().text_xs().text_color(gpui_kit::rgb(0xef4444)).child(err))
			})
			.when_some(self.status_message.clone(), |el, msg| {
				el.child(div().text_xs().text_color(accent).child(msg))
			})
			// Footer
			.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.pt_2()
					.border_t_1()
					.border_color(border)
					.child(
						div()
							.text_xs()
							.text_color(dim)
							.child(format!("{} rule(s)", self.rules.len())),
					)
					.child(
						h_flex()
							.items_center()
							.gap_2()
							.child(Button::new("close-gitignore-mini").label("Close").on_click(
								cx.listener(|_, _, window, _| {
									window.remove_window();
								}),
							))
							.child(
								Button::new("save-gitignore-mini")
									.label(if self.exists {
										"Save .gitignore"
									} else {
										"Create .gitignore"
									})
									.disabled(!self.dirty && self.exists)
									.on_click(cx.listener(|this, _, _, cx| {
										this.save();
										cx.notify();
									})),
							),
					),
			)
	}
}

// ---------------------------------------------------------------------------
// .gitmodules / Submodules Mini Panel (Starter UI Template)
// ---------------------------------------------------------------------------

pub struct GitSubmodulesMiniView {
	repo_path: PathBuf,
	entries: Vec<GitSubmoduleEntry>,
	url_input: Entity<InputState>,
	path_input: Entity<InputState>,
	branch_input: Entity<InputState>,
	busy: bool,
	status_message: Option<String>,
	error_message: Option<String>,
}

impl GitSubmodulesMiniView {
	pub fn new(repo_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
		let url_input = cx.new(|cx| {
			InputState::new(window, cx).placeholder("Submodule Git URL (https://... or git@...)")
		});
		let path_input = cx.new(|cx| {
			InputState::new(window, cx).placeholder("Local path (e.g. libs/shared)")
		});
		let branch_input = cx.new(|cx| {
			InputState::new(window, cx).placeholder("Branch (optional)")
		});
		let (entries, error_message) = match load_submodules(&repo_path) {
			Ok(list) => (list, None),
			Err(err) => (Vec::new(), Some(err)),
		};
		Self {
			repo_path,
			entries,
			url_input,
			path_input,
			branch_input,
			busy: false,
			status_message: None,
			error_message,
		}
	}

	fn reload(&mut self) {
		match load_submodules(&self.repo_path) {
			Ok(list) => {
				self.entries = list;
				self.error_message = None;
			}
			Err(err) => self.error_message = Some(err),
		}
	}

	fn run_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let url = self.url_input.read(cx).value().to_string();
		let sub_path = self.path_input.read(cx).value().to_string();
		let branch_raw = self.branch_input.read(cx).value().to_string();
		let branch = if branch_raw.trim().is_empty() {
			None
		} else {
			Some(branch_raw)
		};
		let repo_path = self.repo_path.clone();
		self.busy = true;
		self.error_message = None;
		self.status_message = Some("Adding submodule…".to_string());
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let res = cx
				.background_spawn(async move {
					add_submodule(&repo_path, &url, &sub_path, branch.as_deref())
				})
				.await;
			let _ = this.update_in(cx, |this, window, cx| {
				this.busy = false;
				match res {
					Ok(msg) => {
						this.status_message = Some(msg);
						this.url_input.update(cx, |i, cx| i.set_value("", window, cx));
						this.path_input.update(cx, |i, cx| i.set_value("", window, cx));
						this.branch_input.update(cx, |i, cx| i.set_value("", window, cx));
						this.reload();
					}
					Err(err) => {
						this.error_message = Some(err);
						this.status_message = None;
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn run_sync_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let repo_path = self.repo_path.clone();
		self.busy = true;
		self.error_message = None;
		self.status_message = Some("Syncing & updating submodules…".to_string());
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let res = cx
				.background_spawn(async move { sync_and_update_submodules(&repo_path) })
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match res {
					Ok(msg) => {
						this.status_message = Some(msg);
						this.reload();
					}
					Err(err) => {
						this.error_message = Some(err);
						this.status_message = None;
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn run_remove(&mut self, sub_path: String, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let repo_path = self.repo_path.clone();
		self.busy = true;
		self.error_message = None;
		self.status_message = Some(format!("Removing submodule {sub_path}…"));
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let res = cx
				.background_spawn(async move { remove_submodule(&repo_path, &sub_path) })
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match res {
					Ok(msg) => {
						this.status_message = Some(msg);
						this.reload();
					}
					Err(err) => {
						this.error_message = Some(err);
						this.status_message = None;
					}
				}
				cx.notify();
			});
		})
		.detach();
	}
}

impl Render for GitSubmodulesMiniView {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let bg = cx.theme().background;
		let surface = cx.theme().secondary;
		let border = cx.theme().border;
		let fg = cx.theme().foreground;
		let dim = cx.theme().muted_foreground;
		let accent = cx.theme().primary;

		let mut list = v_flex().w_full().gap_1p5();
		if self.entries.is_empty() {
			list = list.child(
				div()
					.w_full()
					.p_4()
					.rounded(px(6.))
					.bg(surface)
					.border_1()
					.border_color(border)
					.text_xs()
					.text_color(dim)
					.child("No submodules configured in .gitmodules yet. Add one above."),
			);
		} else {
			for (idx, entry) in self.entries.iter().enumerate() {
				let rm_path = entry.path.clone();
				let mut meta = vec![entry.url.clone()];
				if let Some(b) = &entry.branch {
					meta.push(format!("branch: {b}"));
				}
				if let Some(sha) = &entry.commit {
					meta.push(if entry.initialized {
						sha.clone()
					} else {
						format!("{sha} (uninitialized)")
					});
				}
				list = list.child(
					h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.rounded(px(6.))
						.bg(surface)
						.border_1()
						.border_color(border)
						.child(
							v_flex()
								.gap_0p5()
								.child(div().text_xs().font_semibold().text_color(fg).child(entry.path.clone()))
								.child(div().text_xs().text_color(dim).child(meta.join(" · "))),
						)
						.child(
							Button::new(("rm-submodule", idx as u64))
								.label("Remove")
								.disabled(self.busy)
								.on_click(cx.listener(move |this, _, window, cx| {
									this.run_remove(rm_path.clone(), window, cx);
								})),
						),
				);
			}
		}

		v_flex()
			.size_full()
			.bg(bg)
			.text_color(fg)
			.p_4()
			.gap_3()
			// Header
			.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.child(
						v_flex()
							.gap_0p5()
							.child(div().text_base().font_bold().child("Git Submodules (.gitmodules)"))
							.child(
								div()
									.text_xs()
									.text_color(dim)
									.child(self.repo_path.display().to_string()),
							),
					)
					.child(
						Button::new("sync-submodules-btn")
							.label("Sync & Update")
							.disabled(self.busy || self.entries.is_empty())
							.on_click(cx.listener(|this, _, window, cx| {
								this.run_sync_all(window, cx);
							})),
					),
			)
			// Add submodule form
			.child(
				v_flex()
					.w_full()
					.p_3()
					.gap_2()
					.rounded(px(6.))
					.bg(surface)
					.border_1()
					.border_color(border)
					.child(div().text_xs().font_semibold().child("Add Submodule"))
					.child(Input::new(&self.url_input))
					.child(
						h_flex()
							.w_full()
							.gap_2()
							.child(div().flex_1().child(Input::new(&self.path_input)))
							.child(div().w(px(140.)).child(Input::new(&self.branch_input)))
							.child(
								Button::new("add-submodule-btn")
									.label("Add")
									.disabled(self.busy)
									.on_click(cx.listener(|this, _, window, cx| {
										this.run_add(window, cx);
									})),
							),
					),
			)
			// Submodule list
			.child(
				div()
					.w_full()
					.flex_1()
					.min_h_0()
					.overflow_y_scrollbar()
					.child(list),
			)
			.when_some(self.error_message.clone(), |el, err| {
				el.child(div().text_xs().text_color(gpui_kit::rgb(0xef4444)).child(err))
			})
			.when_some(self.status_message.clone(), |el, msg| {
				el.child(div().text_xs().text_color(accent).child(msg))
			})
			// Footer
			.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.pt_2()
					.border_t_1()
					.border_color(border)
					.child(
						div()
							.text_xs()
							.text_color(dim)
							.child(format!("{} submodule(s)", self.entries.len())),
					)
					.child(Button::new("close-submodules-mini").label("Close").on_click(
						cx.listener(|_, _, window, _| {
							window.remove_window();
						}),
					)),
			)
	}
}
