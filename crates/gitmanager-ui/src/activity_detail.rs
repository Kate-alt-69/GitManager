//! Compact, de-cluttered Activity view (`activity_detail`) combining live
//! TaskManager lanes with persistent server `activity.log` / `activity-detail.log`
//! records across four clean underline sub-tabs (`Feed`, `Queue`, `History`, `Alerts`).

use crate::icons::render_ring_spinner;
use crate::main_view::{element_key, MainView};
use crate::server::WorkspaceStore;
use gpui_kit::component::{button::Button, h_flex, v_flex, ActiveTheme as _, StyledExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, *};

/// Active sub-tab inside `activity_detail`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityTab {
	Feed,
	Queue,
	History,
	Alerts,
}

impl ActivityTab {
	fn label(self) -> &'static str {
		match self {
			Self::Feed => "Activity Log",
			Self::Queue => "Queue",
			Self::History => "Undo History",
			Self::Alerts => "Alerts",
		}
	}
}

fn format_timestamp_ms(ts_ms: u64) -> String {
	let secs = (ts_ms / 1000) as i64;
	chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)
		.map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
		.unwrap_or_else(|| ts_ms.to_string())
}

fn status_dot_color(status: &str, dark: bool) -> Hsla {
	match status.to_ascii_lowercase().as_str() {
		"completed" | "applied" | "merged" | "opened" => {
			if dark { rgb(0x3fb950).into() } else { rgb(0x1a7f37).into() }
		}
		"failed" | "error" | "closed" => {
			if dark { rgb(0xf85149).into() } else { rgb(0xcf222e).into() }
		}
		"running" | "queued" | "updated" => {
			if dark { rgb(0xd29922).into() } else { rgb(0x9a6700).into() }
		}
		_ => {
			if dark { rgb(0x8b949e).into() } else { rgb(0x57606a).into() }
		}
	}
}

/// Renders the compact `activity_detail` surface.
pub fn render_activity_detail(
	view: &mut MainView,
	store: &WorkspaceStore,
	cx: &mut Context<MainView>,
) -> Div {
	let dark = view.theme_dark;
	let border_color = cx.theme().border;
	let surface_bg = cx.theme().colors.group_box;
	let subtle_bg = cx.theme().secondary;
	let accent_color: Hsla = if dark {
		rgb(0xf06d2f).into()
	} else {
		rgb(0xd9571d).into()
	};
	let active_tab = view.activity_tab;

	let Some(snapshot) = &store.snapshot else {
		return v_flex()
			.w_full()
			.py_8()
			.items_center()
			.justify_center()
			.child(render_ring_spinner(
				"activity-loading-ring",
				28.0,
				dark,
				Some("Connecting to server…"),
			));
	};

	let running = snapshot.tasks.total_running;
	let queued = snapshot.tasks.total_queued;
	let paused = snapshot.tasks.paused;
	let unread = snapshot.notifications.iter().filter(|n| !n.read).count();
	let log_count = snapshot.activity_log.len();

	// Compact top control bar: live counts + actions
	let header = h_flex()
		.w_full()
		.items_center()
		.justify_between()
		.gap_3()
		.pb_2p5()
		.border_b_1()
		.border_color(border_color)
		.child(
			h_flex()
				.items_center()
				.gap_3()
				.child(div().text_base().font_semibold().child("Activity"))
				.child(
					div()
						.text_xs()
						.text_color(cx.theme().muted_foreground)
						.child(if paused {
							format!("{running} running · {queued} queued · {log_count} logged · Paused")
						} else {
							format!("{running} running · {queued} queued · {log_count} logged")
						}),
				),
		)
		.child(
			h_flex()
				.items_center()
				.gap_1p5()
				.child(
					Button::new("activity-pause-toggle")
						.label(if paused { "Resume" } else { "Pause" })
						.on_click(cx.listener(move |this, _, _, cx| {
							this.set_queue_paused(!paused, cx);
						})),
				)
				.child(
					Button::new("activity-refresh")
						.label("Refresh")
						.on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
				)
				.child(
					Button::new("activity-open-mini")
						.label("Mini")
						.on_click(cx.listener(|this, _, _, cx| this.open_mini(cx))),
				)
				.child(view.render_alerts_button(store, cx)),
		);

	// Underline sub-tabs (Activity Log | Queue | Undo History | Alerts)
	let mut tabs = h_flex()
		.w_full()
		.items_center()
		.gap_5()
		.border_b_1()
		.border_color(border_color);

	for (idx, tab) in [
		ActivityTab::Feed,
		ActivityTab::Queue,
		ActivityTab::History,
		ActivityTab::Alerts,
	]
	.into_iter()
	.enumerate()
	{
		let is_active = active_tab == tab;
		let count_suffix = match tab {
			ActivityTab::Feed if log_count > 0 => format!(" ({log_count})"),
			ActivityTab::Queue if running + queued > 0 => format!(" ({})", running + queued),
			ActivityTab::History if !snapshot.tasks.history.is_empty() => {
				format!(" ({})", snapshot.tasks.history.len())
			}
			ActivityTab::Alerts if unread > 0 => format!(" ({unread})"),
			_ => String::new(),
		};
		let mut tab_el = div()
			.id(("activity-tab", idx as u64))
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
				this.activity_tab = tab;
				cx.notify();
			}))
			.child(format!("{}{}", tab.label(), count_suffix));
		if is_active {
			tab_el = tab_el.border_b_2().border_color(accent_color);
		}
		tabs = tabs.child(tab_el);
	}

	let body = match active_tab {
		ActivityTab::Feed => {
			let mut active_items = Vec::new();
			for group in &snapshot.tasks.groups {
				for task in &group.tasks {
					if task.status == "running" || task.status == "queued" {
						active_items.push((group.repo_name.clone(), task.clone()));
					}
				}
			}
			if active_items.is_empty() && snapshot.activity_log.is_empty() {
				empty_row(
					border_color,
					surface_bg,
					"No activity recorded yet. Pulls, commits, scans, and PR events will appear here from activity.log.",
					cx,
				)
			} else {
				let mut container = v_flex().w_full().gap_2();

				// Live running/queued strip at top when active
				if !active_items.is_empty() {
					let mut active_list = v_flex()
						.w_full()
						.border_1()
						.border_color(border_color)
						.rounded(px(5.))
						.bg(surface_bg);
					for (repo_name, task) in active_items {
						let task_id = task.id;
						active_list = active_list.child(
							h_flex()
								.w_full()
								.items_center()
								.justify_between()
								.gap_3()
								.px_3()
								.py_2()
								.border_b_1()
								.border_color(border_color)
								.child(
									h_flex()
										.min_w_0()
										.flex_1()
										.items_center()
										.gap_2p5()
										.child(render_ring_spinner(("feed-spin", task_id), 15.0, dark, None))
										.child(div().text_xs().font_semibold().whitespace_nowrap().child(repo_name))
										.child(
											div()
												.min_w_0()
												.flex_1()
												.text_xs()
												.truncate()
												.text_color(cx.theme().muted_foreground)
												.child(format!("{} · {} ({}%)", task.title, task.phase, task.progress)),
										),
								)
								.child(
									Button::new(("feed-cancel", task_id))
										.label("Cancel")
										.on_click(cx.listener(move |this, _, _, cx| {
											this.cancel_task(task_id, cx);
										})),
								),
						);
					}
					container = container.child(active_list);
				}

				// Dedicated Activity Detail view when a specific activity record is selected
				if let Some(selected_id) = view.selected_activity_id.as_deref() {
					if let Some(record) = snapshot
						.activity_log
						.iter()
						.find(|r| r.activity_id == selected_id)
					{
						let dot_color = status_dot_color(&record.status, dark);
						let ts_label = format_timestamp_ms(record.timestamp_ms);
						let detail_text = gitmanager_core::activity_log::load_activity_detail(&record.activity_id)
							.ok()
							.flatten()
							.and_then(|rec| rec.details)
							.or_else(|| record.details.clone())
							.unwrap_or_else(|| "No additional detail lines recorded in activity-detail.log.".to_string());

						// Compute elapsed duration if a matching earlier queued event exists for the same repo/action
						let duration_label = snapshot
							.activity_log
							.iter()
							.find(|other| {
								other.activity_id != record.activity_id
									&& other.repository == record.repository
									&& other.kind == record.kind
									&& other.timestamp_ms <= record.timestamp_ms
									&& (record.timestamp_ms - other.timestamp_ms) <= 300_000
							})
							.map(|earlier| {
								let ms = record.timestamp_ms.saturating_sub(earlier.timestamp_ms);
								if ms < 1000 {
									format!("{ms} ms")
								} else {
									format!("{:.2} s", ms as f64 / 1000.0)
								}
							})
							.unwrap_or_else(|| "Instant / < 1 s".to_string());

						let requester = if record.summary.to_ascii_lowercase().contains("auto")
							|| record.kind.to_ascii_lowercase().contains("monitor")
						{
							"gitmanager.server (BGW)"
						} else if record.summary.to_ascii_lowercase().contains("alert") {
							"Notification Action (Mini)"
						} else {
							"User / Task Manager"
						};

						let mut commands: Vec<String> = Vec::new();
						let mut repo_path_line: Option<String> = None;
						for line in detail_text.lines() {
							let trimmed = line.trim();
							if let Some(cmd) = trimmed.strip_prefix("Command:") {
								commands.push(cmd.trim().to_string());
							} else if let Some(path) = trimmed.strip_prefix("Path:") {
								repo_path_line = Some(path.trim().trim_start_matches(r"\?").to_string());
							}
						}

						let mut cmd_card = v_flex()
							.w_full()
							.border_1()
							.border_color(border_color)
							.rounded(px(6.))
							.bg(surface_bg)
							.child(
								h_flex()
									.justify_between()
									.px_3()
									.py_2()
									.bg(subtle_bg)
									.child(div().text_xs().font_semibold().child("Executed Commands & Results"))
									.child(div().text_xs().text_color(cx.theme().muted_foreground).child(ts_label.clone())),
							);

						if commands.is_empty() {
							cmd_card = cmd_card.child(
								div()
									.px_3()
									.py_2p5()
									.border_t_1()
									.border_color(border_color)
									.text_xs()
									.text_color(cx.theme().muted_foreground)
									.child(format!("Action: {} · Status: {}", record.kind, record.status)),
							);
						} else {
							for cmd in commands {
								cmd_card = cmd_card.child(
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
												.child(div().w(px(7.)).h(px(7.)).rounded_full().bg(dot_color))
												.child(div().text_xs().font_semibold().child(cmd)),
										)
										.child(
											div()
												.text_xs()
												.text_color(dot_color)
												.child(record.status.clone()),
										),
								);
							}
						}

						let meta_card = |label: &'static str, value: String| {
							v_flex()
								.flex_1()
								.min_w(px(140.))
								.p_3()
								.gap_1()
								.rounded(px(6.))
								.bg(surface_bg)
								.border_1()
								.border_color(border_color)
								.child(div().text_xs().text_color(cx.theme().muted_foreground).child(label))
								.child(div().text_xs().font_semibold().truncate().child(value))
						};

						let detail_page = v_flex()
							.w_full()
							.gap_3()
							.child(
								div()
									.id("activity-detail-back")
									.cursor_pointer()
									.text_xs()
									.font_medium()
									.text_color(cx.theme().muted_foreground)
									.hover(|s| s.text_color(cx.theme().foreground))
									.on_click(cx.listener(|this, _, _, cx| {
										this.selected_activity_id = None;
										cx.notify();
									}))
									.child("← Back to Activity Log"),
							)
							.child(
								v_flex()
									.gap_1()
									.child(
										h_flex()
											.items_center()
											.gap_2()
											.child(div().w(px(8.)).h(px(8.)).rounded_full().bg(dot_color))
											.child(div().text_base().font_bold().child(format!(
												"{} — {}",
												record.repository, record.summary
											))),
									)
									.when_some(repo_path_line, |el, path| {
										el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(path))
									}),
							)
							.child(
								h_flex()
									.w_full()
									.gap_2p5()
									.child(meta_card("Status", record.status.clone()))
									.child(meta_card("Requested By", requester.to_string()))
									.child(meta_card("When", ts_label.clone()))
									.child(meta_card("Duration", duration_label)),
							)
							.child(cmd_card)
							.child(
								v_flex()
									.w_full()
									.border_1()
									.border_color(border_color)
									.rounded(px(6.))
									.bg(surface_bg)
									.child(
										h_flex()
											.justify_between()
											.px_3()
											.py_2()
											.bg(subtle_bg)
											.child(div().text_xs().font_semibold().child("Execution Log"))
											.child(
												div()
													.text_xs()
													.text_color(cx.theme().muted_foreground)
													.child(format!("{} · activity-detail.log", record.activity_id)),
											),
									)
									.child(
										div()
											.w_full()
											.p_3()
											.border_t_1()
											.border_color(border_color)
											.text_xs()
											.text_color(cx.theme().foreground)
											.child(detail_text),
									),
							);

						return v_flex().w_full().gap_3().child(header).child(tabs).child(detail_page);
					}
				}

				// Persistent activity.log / activity-detail.log rows
				if !snapshot.activity_log.is_empty() {
					let mut log_list = v_flex()
						.w_full()
						.border_1()
						.border_color(border_color)
						.rounded(px(5.))
						.bg(surface_bg);

					for record in snapshot.activity_log.iter().take(60) {
						let key = element_key(&record.activity_id);
						let act_id = record.activity_id.clone();
						let dot_color = status_dot_color(&record.status, dark);
						let ts_label = format_timestamp_ms(record.timestamp_ms);

						let row = h_flex()
							.id(("activity-log-row", key))
							.w_full()
							.cursor_pointer()
							.items_center()
							.justify_between()
							.gap_3()
							.px_3()
							.py_2()
							.border_b_1()
							.border_color(border_color)
							.hover(|s| s.bg(subtle_bg))
							.on_click(cx.listener(move |this, _, _, cx| {
								this.selected_activity_id = Some(act_id.clone());
								cx.notify();
							}))
							.child(
								h_flex()
									.min_w_0()
									.flex_1()
									.items_center()
									.gap_2p5()
									.child(div().w(px(7.)).h(px(7.)).rounded_full().bg(dot_color).flex_shrink_0())
									.child(
										div()
											.text_xs()
											.font_semibold()
											.whitespace_nowrap()
											.child(record.repository.clone()),
									)
									.child(
										div()
											.min_w_0()
											.flex_1()
											.text_xs()
											.truncate()
											.text_color(cx.theme().muted_foreground)
											.child(record.summary.clone()),
									),
							)
							.child(
								h_flex()
									.items_center()
									.gap_3()
									.flex_shrink_0()
									.child(
										div()
											.text_xs()
											.text_color(cx.theme().muted_foreground)
											.child(record.activity_id.clone()),
									)
									.child(
										div()
											.text_xs()
											.text_color(cx.theme().muted_foreground)
											.child(ts_label),
									)
									.child(
										div()
											.text_xs()
											.text_color(cx.theme().muted_foreground)
											.child("›"),
									),
							);

						log_list = log_list.child(row);
					}
					container = container.child(log_list);
				}
				container
			}
		}
		ActivityTab::Queue => {
			let mut active_items = Vec::new();
			for group in &snapshot.tasks.groups {
				for task in &group.tasks {
					if task.status == "running" || task.status == "queued" {
						active_items.push((group.repo_name.clone(), task.clone()));
					}
				}
			}
			if active_items.is_empty() {
				empty_row(border_color, surface_bg, "Queue is idle.", cx)
			} else {
				let mut list = v_flex()
					.w_full()
					.border_1()
					.border_color(border_color)
					.rounded(px(5.))
					.bg(surface_bg);
				for (repo_name, task) in active_items {
					let task_id = task.id;
					list = list.child(
						h_flex()
							.w_full()
							.items_center()
							.justify_between()
							.gap_3()
							.px_3()
							.py_2()
							.border_b_1()
							.border_color(border_color)
							.child(
								h_flex()
									.min_w_0()
									.flex_1()
									.items_center()
									.gap_2p5()
									.child(if task.status == "running" {
										render_ring_spinner(("task-spin", task_id), 16.0, dark, None)
									} else {
										div()
											.w(px(7.))
											.h(px(7.))
											.rounded_full()
											.bg(cx.theme().muted_foreground)
									})
									.child(
										div()
											.text_xs()
											.font_semibold()
											.whitespace_nowrap()
											.child(repo_name),
									)
									.child(
										div()
											.min_w_0()
											.flex_1()
											.text_xs()
											.truncate()
											.text_color(cx.theme().muted_foreground)
											.child(format!("{} · {}", task.title, task.phase)),
									),
							)
							.child(
								h_flex()
									.items_center()
									.gap_2()
									.child(
										div()
											.text_xs()
											.text_color(cx.theme().muted_foreground)
											.child(format!("{}%", task.progress)),
									)
									.child(
										Button::new(("activity-cancel", task_id))
											.label("Cancel")
											.on_click(cx.listener(move |this, _, _, cx| {
												this.cancel_task(task_id, cx);
											})),
									),
							),
					);
				}
				list
			}
		}
		ActivityTab::History => {
			if snapshot.tasks.history.is_empty() {
				empty_row(border_color, surface_bg, "No reversible task operations in this session.", cx)
			} else {
				let mut list = v_flex()
					.w_full()
					.border_1()
					.border_color(border_color)
					.rounded(px(5.))
					.bg(surface_bg);
				for entry in snapshot.tasks.history.iter().take(24) {
					let task_id = entry.id;
					let mut row = h_flex()
						.w_full()
						.items_center()
						.justify_between()
						.gap_3()
						.px_3()
						.py_2()
						.border_b_1()
						.border_color(border_color)
						.child(
							h_flex()
								.min_w_0()
								.flex_1()
								.items_center()
								.gap_2()
								.child(
									div()
										.text_xs()
										.font_semibold()
										.whitespace_nowrap()
										.child(entry.repo_name.clone()),
								)
								.child(
									div()
										.min_w_0()
										.flex_1()
										.text_xs()
										.truncate()
										.text_color(cx.theme().muted_foreground)
										.child(format!("{} · {}", entry.title, entry.status)),
								),
						);
					let mut actions = h_flex().items_center().gap_1p5();
					if entry.status == "applied" && entry.reversible {
						actions = actions.child(
							Button::new(("activity-undo", task_id))
								.label("Undo")
								.on_click(cx.listener(move |this, _, _, cx| {
									this.undo_task(task_id, cx);
								})),
						);
					}
					if entry.status == "reverted" && entry.reversible {
						actions = actions.child(
							Button::new(("activity-redo", task_id))
								.label("Redo")
								.on_click(cx.listener(move |this, _, _, cx| {
									this.redo_task(task_id, cx);
								})),
						);
					}
					row = row.child(actions);
					list = list.child(row);
				}
				list
			}
		}
		ActivityTab::Alerts => {
			if snapshot.notifications.is_empty() {
				empty_row(border_color, surface_bg, "No alerts.", cx)
			} else {
				let mut list = v_flex()
					.w_full()
					.border_1()
					.border_color(border_color)
					.rounded(px(5.))
					.bg(surface_bg);
				for item in snapshot.notifications.iter().take(24) {
					let key = element_key(&item.id);
					let open_id = item.id.clone();
					let open_repo = item.repository_path.clone();
					let row_open_id = item.id.clone();
					let row_open_repo = item.repository_path.clone();
					let read_id = item.id.clone();
					let dismiss_id = item.id.clone();
					list = list.child(
						h_flex()
							.id(("activity-alert-row", key))
							.w_full()
							.cursor_pointer()
							.items_center()
							.justify_between()
							.gap_3()
							.px_3()
							.py_2p5()
							.border_b_1()
							.border_color(border_color)
							.hover(|s| s.bg(subtle_bg))
							.on_click(cx.listener(move |_, _, _, cx| {
								crate::action_notif_mini::launch_action_notif_mini(
									row_open_repo.clone(),
									row_open_id.clone(),
									cx,
								);
							}))
							.child(
								v_flex()
									.min_w_0()
									.flex_1()
									.gap_0p5()
									.child(
										h_flex()
											.items_center()
											.gap_2()
											.when(!item.read, |r| {
												r.child(div().w(px(6.)).h(px(6.)).rounded_full().bg(cx.theme().primary))
											})
											.child(div().text_xs().font_semibold().child(item.title.clone())),
									)
									.child(
										div()
											.text_xs()
											.text_color(cx.theme().muted_foreground)
											.child(item.body.clone()),
									),
							)
							.child(
								h_flex()
									.items_center()
									.gap_1p5()
									.child(
										Button::new(("activity-alert-open", key))
											.label("Review")
											.on_click(cx.listener(move |_, _, _, cx| {
												crate::action_notif_mini::launch_action_notif_mini(
													open_repo.clone(),
													open_id.clone(),
													cx,
												);
											})),
									)
									.when(!item.read, |el| {
										el.child(
											Button::new(("activity-alert-read", key))
												.label("Read")
												.on_click(cx.listener(move |this, _, _, cx| {
													this.mark_notification_read(read_id.clone(), cx);
												})),
										)
									})
									.child(
										Button::new(("activity-alert-dismiss", key))
											.label("Dismiss")
											.on_click(cx.listener(move |this, _, _, cx| {
												this.dismiss_notification(dismiss_id.clone(), cx);
											})),
									),
							),
					);
				}
				list
			}
		}
	};

	v_flex().w_full().gap_3().child(header).child(tabs).child(body)
}

fn empty_row(border_color: Hsla, surface_bg: Hsla, message: &str, cx: &mut Context<MainView>) -> Div {
	div()
		.w_full()
		.px_3()
		.py_4()
		.border_1()
		.border_color(border_color)
		.rounded(px(5.))
		.bg(surface_bg)
		.text_xs()
		.text_color(cx.theme().muted_foreground)
		.child(message.to_string())
}
