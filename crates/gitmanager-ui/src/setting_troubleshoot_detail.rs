//! Settings Troubleshoot view (`setting_troubleshoot_detail`) providing
//! server recovery, startup repair, full rescan, and full settings reset
//! (including repo-specific settings).

use crate::main_view::MainView;
use crate::server::WorkspaceStore;
use gpui_kit::component::{button::Button, h_flex, v_flex, ActiveTheme as _, StyledExt as _};
use gpui_kit::{Styled as _, *};

/// Active sub-tab inside Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
	General,
	Accounts,
	Troubleshoot,
}

/// Renders the `setting_troubleshoot_detail` panel under Settings.
pub fn render_setting_troubleshoot_detail(
	view: &mut MainView,
	store: &WorkspaceStore,
	cx: &mut Context<MainView>,
) -> Div {
	let dark = view.theme_dark;
	let border_color = cx.theme().border;
	let surface_bg = cx.theme().colors.group_box;
	let danger_border: Hsla = if dark {
		rgb(0x7a2e2e).into()
	} else {
		rgb(0xe5a4a4).into()
	};
	let danger_text: Hsla = if dark {
		rgb(0xf07a73).into()
	} else {
		rgb(0xcf222e).into()
	};

	let repo_settings_count = store
		.snapshot
		.as_ref()
		.map(|s| s.preferences.repository_settings.len())
		.unwrap_or(0);
	let confirm_reset = view.troubleshoot_confirm_reset;

	let row = |title: &str, desc: &str, action: AnyElement, is_last: bool| -> Div {
		let mut el = h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.gap_4()
			.px_3()
			.py_3()
			.child(
				v_flex()
					.min_w_0()
					.flex_1()
					.gap_0p5()
					.child(div().text_xs().font_semibold().child(title.to_string()))
					.child(
						div()
							.text_xs()
							.text_color(cx.theme().muted_foreground)
							.child(desc.to_string()),
					),
			)
			.child(div().flex_shrink_0().child(action));
		if !is_last {
			el = el.border_b_1().border_color(border_color);
		}
		el
	};

	let service_block = v_flex()
		.w_full()
		.border_1()
		.border_color(border_color)
		.rounded(px(5.))
		.bg(surface_bg)
		.child(row(
			"Restart Background Server",
			"Stops and relaunches gitmanager.server, then refreshes the live workspace connection.",
			Button::new("troubleshoot-restart-server")
				.label("Restart Server")
				.on_click(cx.listener(|this, _, _, cx| {
					this.troubleshoot_restart_server(cx);
				}))
				.into_any_element(),
			false,
		))
		.child(row(
			"Re-register Startup Service",
			"Re-applies user-level startup registration for gitmanager.server.",
			Button::new("troubleshoot-register-startup")
				.label("Repair Startup")
				.on_click(cx.listener(|this, _, _, cx| {
					this.troubleshoot_register_startup(cx);
				}))
				.into_any_element(),
			false,
		))
		.child(row(
			"Force Full Repository Rescan",
			"Re-indexes all configured workspace roots and refreshes provider & commit metadata.",
			Button::new("troubleshoot-force-rescan")
				.label("Force Rescan")
				.on_click(cx.listener(|this, _, _, cx| {
					this.request_scan(cx);
				}))
				.into_any_element(),
			true,
		));

	let reset_action = if confirm_reset {
		h_flex()
			.items_center()
			.gap_1p5()
			.child(
				Button::new("troubleshoot-reset-cancel")
					.label("Cancel")
					.on_click(cx.listener(|this, _, _, cx| {
						this.troubleshoot_confirm_reset = false;
						cx.notify();
					})),
			)
			.child(
				Button::new("troubleshoot-reset-confirm")
					.label("Confirm Reset")
					.on_click(cx.listener(|this, _, _, cx| {
						this.troubleshoot_confirm_reset = false;
						this.troubleshoot_reset_all_settings(cx);
					})),
			)
			.into_any_element()
	} else {
		Button::new("troubleshoot-reset-arm")
			.label("Reset All Settings")
			.on_click(cx.listener(|this, _, _, cx| {
				this.troubleshoot_confirm_reset = true;
				cx.notify();
			}))
			.into_any_element()
	};

	let reset_block = v_flex()
		.w_full()
		.border_1()
		.border_color(danger_border)
		.rounded(px(5.))
		.bg(surface_bg)
		.child(
			h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.gap_4()
				.px_3()
				.py_3()
				.child(
					v_flex()
						.min_w_0()
						.flex_1()
						.gap_0p5()
						.child(
							div()
								.text_xs()
								.font_semibold()
								.text_color(danger_text)
								.child("Reset All Settings (Including Repo-Specific Settings)"),
						)
						.child(
							div()
								.text_xs()
								.text_color(cx.theme().muted_foreground)
								.child(format!(
									"Restores default app preferences and clears {repo_settings_count} saved repo-specific setting override(s)."
								)),
						),
				)
				.child(div().flex_shrink_0().child(reset_action)),
		);

	v_flex()
		.w_full()
		.gap_3()
		.child(service_block)
		.child(reset_block)
}
