//! Centered Mini Notification Action window (`action_notif_mini`).
//!
//! Spawned via full Mini CLI flags:
//! `gitmanager --mini --panel=action-notif --target=path:<repo_path> --target-type=notification:<notif_id> --set-size=540x430 --able-to-maximise=false --spawn-location=center-screen`
//!
//! Displays complete notification context (kind, request details, repository
//! path, timestamp, read state) and provides clear direct action buttons
//! (Sync / Pull Now, Mark Read, Dismiss).

use crate::icons::apply_native_window_icon;
use crate::mini_config::{MiniLaunchConfig, MiniSize, MiniSpawnLocation, MiniTarget, MiniTargetType};
use crate::server::GitManagerServer;
use gitmanager_core::notification_center::{
	dismiss_notification, list_notifications, mark_notification_read, AppNotification,
};
use gpui_kit::component::{
	button::Button, h_flex, v_flex, ActiveTheme as _, Disableable as _, StyledExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, *};
use std::path::PathBuf;

/// Builds the full Mini CLI arguments for spawning the centered Notification Action window.
pub fn build_action_notif_mini_cli_args(repo_path: Option<&str>, notif_id: &str) -> Vec<String> {
	let target_arg = match repo_path {
		Some(p) if !p.trim().is_empty() => format!("--target=path:{p}"),
		_ => format!("--target=repo:{notif_id}"),
	};
	vec![
		"--mini".to_string(),
		"--panel=action-notif".to_string(),
		target_arg,
		format!("--target-type=notification:{notif_id}"),
		"--set-size=540x430".to_string(),
		"--able-to-maximise=false".to_string(),
		"--spawn-location=center-screen".to_string(),
	]
}

/// Launches the centered Notification Action Mini panel (`--panel=action-notif`).
pub fn launch_action_notif_mini(repo_path: Option<String>, notif_id: String, cx: &mut App) {
	if let Ok(exe) = std::env::current_exe() {
		let args = build_action_notif_mini_cli_args(repo_path.as_deref(), &notif_id);
		if std::process::Command::new(&exe).args(&args).spawn().is_ok() {
			return;
		}
	}
	let target = match repo_path {
		Some(p) if !p.trim().is_empty() => MiniTarget::Path(PathBuf::from(p)),
		_ => MiniTarget::Repository(notif_id.clone()),
	};
	let config = MiniLaunchConfig {
		panel: "action-notif".to_string(),
		info: None,
		target,
		target_type: Some(MiniTargetType::Other {
			kind: "notification".to_string(),
			value: notif_id,
		}),
		size: MiniSize::Resizable {
			width: 540,
			height: 430,
		},
		able_to_maximise: false,
		spawn_location: MiniSpawnLocation::CenterScreen,
	};
	open_action_notif_mini_window(config, cx);
}

/// Opens the centered Notification Action Mini window.
pub fn open_action_notif_mini_window(config: MiniLaunchConfig, cx: &mut App) {
	let notif_id = match &config.target_type {
		Some(MiniTargetType::Other { value, .. }) if !value.trim().is_empty() => value.clone(),
		_ => match &config.target {
			MiniTarget::Repository(r) => r.clone(),
			MiniTarget::Path(p) => p.to_string_lossy().to_string(),
		},
	};
	let fallback_repo = match &config.target {
		MiniTarget::Path(p) => Some(p.to_string_lossy().to_string()),
		MiniTarget::Repository(_) => None,
	};

	let (w, h) = match config.size {
		MiniSize::Fixed { width, height } | MiniSize::Resizable { width, height } => {
			(width as f32, height as f32)
		}
	};
	let bounds = Bounds::centered(None, size(px(w.max(480.0)), px(h.max(380.0))), cx);
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::Windowed(bounds)),
		titlebar: Some(TitlebarOptions {
			title: Some("GitManager Mini · Notification Action".into()),
			..Default::default()
		}),
		is_resizable: matches!(config.size, MiniSize::Resizable { .. }),
		is_minimizable: true,
		app_id: Some("gitmanager-mini".into()),
		..Default::default()
	};

	let _ = gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| ActionNotifMiniView::new(notif_id, fallback_repo, window, cx));
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	});
}

fn format_ts_ms(ts_ms: u64) -> String {
	let secs = (ts_ms / 1000) as i64;
	chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)
		.map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
		.unwrap_or_else(|| ts_ms.to_string())
}

fn friendly_kind(kind: &str) -> &'static str {
	match kind.to_ascii_lowercase().as_str() {
		"repository-update" | "update" | "sync" => "Sync / Update Request",
		"pull-request" | "pr" => "Pull Request Alert",
		"archive" => "Archive Notification",
		_ => "GitManager Alert",
	}
}

pub struct ActionNotifMiniView {
	notif_id: String,
	notification: Option<AppNotification>,
	fallback_repo_path: Option<String>,
	busy: bool,
	status_message: Option<String>,
	error_message: Option<String>,
}

impl ActionNotifMiniView {
	pub fn new(
		notif_id: String,
		fallback_repo_path: Option<String>,
		_window: &mut Window,
		_cx: &mut Context<Self>,
	) -> Self {
		let notification = list_notifications()
			.ok()
			.and_then(|list| list.into_iter().find(|n| n.id == notif_id));
		Self {
			notif_id,
			notification,
			fallback_repo_path,
			busy: false,
			status_message: None,
			error_message: None,
		}
	}

	fn repo_path(&self) -> Option<String> {
		self.notification
			.as_ref()
			.and_then(|n| n.repository_path.clone())
			.or_else(|| self.fallback_repo_path.clone())
	}

	fn repo_name(&self) -> String {
		self.repo_path()
			.as_deref()
			.and_then(|p| PathBuf::from(p).file_name().map(|n| n.to_string_lossy().to_string()))
			.unwrap_or_else(|| "Repository".to_string())
	}

	fn run_sync_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let Some(repo_path) = self.repo_path() else {
			self.error_message = Some("This notification has no associated repository path.".to_string());
			cx.notify();
			return;
		};
		let repo_name = self.repo_name();
		let notif_id = self.notif_id.clone();
		self.busy = true;
		self.error_message = None;
		self.status_message = Some(format!("Queueing sync (git pull --ff-only) for {repo_name}…"));
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let res = cx
				.background_spawn(async move {
					let label = format!("Sync {repo_name} (from alert)");
					let enqueue = GitManagerServer::enqueue_task(crash_helper::EnqueueTaskRequest {
						repo_name: repo_name.clone(),
						disk_path: repo_path.clone(),
						kind: "pull".to_string(),
						title: Some(label),
						clone_url: None,
						commit_message: None,
						branch: None,
						paths: None,
					});
					let _ = GitManagerServer::mark_notification_read(notif_id.clone())
						.or_else(|_| mark_notification_read(&notif_id));
					enqueue.map(|_| format!("Sync queued for {repo_name} and alert marked read."))
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match res {
					Ok(msg) => {
						if let Some(n) = this.notification.as_mut() {
							n.read = true;
						}
						this.status_message = Some(msg);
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

	fn run_mark_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let notif_id = self.notif_id.clone();
		self.busy = true;
		self.error_message = None;
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let res = cx
				.background_spawn(async move {
					GitManagerServer::mark_notification_read(notif_id.clone())
						.or_else(|_| mark_notification_read(&notif_id))
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match res {
					Ok(()) => {
						if let Some(n) = this.notification.as_mut() {
							n.read = true;
						}
						this.status_message = Some("Marked notification as read.".to_string());
					}
					Err(err) => this.error_message = Some(err),
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn run_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let notif_id = self.notif_id.clone();
		self.busy = true;
		self.error_message = None;
		cx.notify();

		cx.spawn_in(window, async move |this, cx| {
			let res = cx
				.background_spawn(async move {
					GitManagerServer::dismiss_notification(notif_id.clone())
						.or_else(|_| dismiss_notification(&notif_id))
				})
				.await;
			let _ = this.update_in(cx, |this, window, cx| {
				this.busy = false;
				match res {
					Ok(()) => window.remove_window(),
					Err(err) => {
						this.error_message = Some(err);
						cx.notify();
					}
				}
			});
		})
		.detach();
	}
}

impl Render for ActionNotifMiniView {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let bg = cx.theme().background;
		let surface = cx.theme().secondary;
		let border = cx.theme().border;
		let fg = cx.theme().foreground;
		let dim = cx.theme().muted_foreground;
		let accent = cx.theme().primary;
		let dark = cx.theme().mode.is_dark();
		let sync_bg: Hsla = if dark { rgb(0x16a34a).into() } else { rgb(0x0284c7).into() };

		let (kind_label, title, body, created_str, is_read) = match &self.notification {
			Some(n) => (
				friendly_kind(&n.kind),
				n.title.clone(),
				n.body.clone(),
				format_ts_ms(n.created_at_unix_ms),
				n.read,
			),
			None => (
				"GitManager Alert",
				format!("Notification {}", self.notif_id),
				"This notification could not be found in local storage (it may have already been dismissed).".to_string(),
				"—".to_string(),
				true,
			),
		};

		let repo_path = self.repo_path();

		v_flex()
			.size_full()
			.bg(bg)
			.text_color(fg)
			.p_5()
			.gap_3()
			// Header
			.child(
				v_flex()
					.gap_1()
					.child(
						h_flex()
							.items_center()
							.justify_between()
							.child(
								div()
									.text_xs()
									.font_semibold()
									.text_color(accent)
									.child(kind_label),
							)
							.child(
								div()
									.text_xs()
									.text_color(dim)
									.child(if is_read { "Read" } else { "Unread" }),
							),
					)
					.child(div().text_lg().font_bold().child(title)),
			)
			// Request / Message Card
			.child(
				v_flex()
					.w_full()
					.p_3()
					.gap_2()
					.rounded(px(6.))
					.bg(surface)
					.border_1()
					.border_color(border)
					.child(div().text_xs().font_semibold().text_color(dim).child("REQUEST DETAILS"))
					.child(div().text_sm().text_color(fg).child(body)),
			)
			// Structured Metadata
			.child(
				v_flex()
					.w_full()
					.rounded(px(6.))
					.bg(surface)
					.border_1()
					.border_color(border)
					.child(
						h_flex()
							.justify_between()
							.px_3()
							.py_2()
							.child(div().text_xs().text_color(dim).child("Notification ID"))
							.child(div().text_xs().text_color(fg).child(self.notif_id.clone())),
					)
					.child(
						h_flex()
							.justify_between()
							.px_3()
							.py_2()
							.border_t_1()
							.border_color(border)
							.child(div().text_xs().text_color(dim).child("Received"))
							.child(div().text_xs().text_color(fg).child(created_str)),
					)
					.when_some(repo_path.clone(), |el, path| {
						el.child(
							h_flex()
								.justify_between()
								.gap_3()
								.px_3()
								.py_2()
								.border_t_1()
								.border_color(border)
								.child(div().text_xs().text_color(dim).child("Repository"))
								.child(div().text_xs().text_color(fg).truncate().child(path)),
						)
					}),
			)
			.child(div().flex_1())
			.when_some(self.error_message.clone(), |el, err| {
				el.child(div().text_xs().text_color(rgb(0xef4444)).child(err))
			})
			.when_some(self.status_message.clone(), |el, msg| {
				el.child(div().text_xs().text_color(accent).child(msg))
			})
			// Action Footer
			.child(
				h_flex()
					.w_full()
					.items_center()
					.justify_between()
					.pt_3()
					.border_t_1()
					.border_color(border)
					.child(
						h_flex()
							.items_center()
							.gap_2()
							.child(
								Button::new("notif-dismiss-btn")
									.label("Dismiss")
									.disabled(self.busy)
									.on_click(cx.listener(|this, _, window, cx| {
										this.run_dismiss(window, cx);
									})),
							)
							.when(!is_read, |row| {
								row.child(
									Button::new("notif-read-btn")
										.label("Mark Read")
										.disabled(self.busy)
										.on_click(cx.listener(|this, _, window, cx| {
											this.run_mark_read(window, cx);
										})),
								)
							}),
					)
					.child(
						h_flex()
							.items_center()
							.gap_2()
							.child(Button::new("notif-close-btn").label("Close").on_click(
								cx.listener(|_, _, window, _| {
									window.remove_window();
								}),
							))
							.when(repo_path.is_some(), |row| {
								row.child(
									div()
										.id("notif-sync-now-btn")
										.cursor_pointer()
										.px_3()
										.py(px(6.))
										.rounded(px(6.))
										.bg(sync_bg)
										.text_xs()
										.font_semibold()
										.text_color(rgb(0xffffff))
										.hover(move |s| s.opacity(0.9))
										.on_click(cx.listener(|this, _, window, cx| {
											this.run_sync_now(window, cx);
										}))
										.child("Sync / Pull Now"),
								)
							}),
					),
			)
	}
}
