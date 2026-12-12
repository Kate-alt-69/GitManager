//! Full-window Commit Detailed View (`commit-viewer-detail`) rendered inside `MainView`.
//!
//! Displays commit metadata, diff statistics, and full commit message in either
//! structured `UI` mode or natively selectable `Text` mode (for standard drag-select + Ctrl+C).

use crate::icons::{display_path, render_ring_spinner};
use crate::main_view::MainView;
use crate::server::WorkspaceStore;
use gitmanager_core::models::CommitDetails;
use gpui_kit::component::{
	button::Button, h_flex, input::Textarea, v_flex, ActiveTheme as _, Selectable as _,
	StyledExt as _,
};
use gpui_kit::{Styled as _, *};

/// Formats a `CommitDetails` record as clean selectable plain text.
pub fn format_commit_details_text(repo_path: &str, details: &CommitDetails) -> String {
	format!(
		"Commit: {}\nShort SHA: {}\nRepository: {}\nAuthor: {} <{}>\nAuthored: {}\nStats: {} files changed, +{} insertions, -{} deletions\n\n{}",
		details.oid,
		details.short_oid,
		display_path(repo_path),
		details.author_name,
		details.author_email,
		details.authored_at,
		details.files_changed,
		details.insertions,
		details.deletions,
		details.message.trim(),
	)
}

/// Renders the `commit-viewer-detail` view inside the already-open `MainView`.
pub fn render_commit_viewer_detail(
	view: &mut MainView,
	store: &WorkspaceStore,
	cx: &mut Context<MainView>,
) -> Div {
	let dark = view.theme_dark;
	let border_color = cx.theme().border;
	let surface_bg = cx.theme().colors.group_box;
	let dim_color = cx.theme().muted_foreground;
	let accent_color: Hsla = if dark {
		rgb(0xf06d2f).into()
	} else {
		rgb(0xd9571d).into()
	};

	let repo_path = view
		.commit_detail_repo_path
		.clone()
		.unwrap_or_default();
	let oid = view.commit_detail_oid.clone().unwrap_or_default();
	let short_oid: String = oid.chars().take(8).collect();
	let text_mode = view.commit_detail_text_mode;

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
				.items_center()
				.gap_3()
				.child(
					Button::new("commit-detail-back")
						.label("← Back")
						.on_click(cx.listener(|this, _, _, cx| {
							this.close_commit_detail(cx);
						})),
				)
				.child(
					v_flex()
						.gap(px(2.))
						.child(
							h_flex()
								.items_baseline()
								.gap_2()
								.child(div().text_base().font_semibold().child("Commit"))
								.child(
									div()
										.text_sm()
										.font_semibold()
										.text_color(accent_color)
										.child(if short_oid.is_empty() {
											"—".to_string()
										} else {
											short_oid.clone()
										}),
								),
						)
						.child(
							div()
								.text_xs()
								.text_color(dim_color)
								.child(display_path(&repo_path)),
						),
				),
		)
		.child(
			h_flex()
				.items_center()
				.gap_1p5()
				.child(
					Button::new("commit-detail-mode-ui")
						.label("UI")
						.selected(!text_mode)
						.on_click(cx.listener(|this, _, _, cx| {
							this.commit_detail_text_mode = false;
							cx.notify();
						})),
				)
				.child(
					Button::new("commit-detail-mode-text")
						.label("Text")
						.selected(text_mode)
						.on_click(cx.listener(|this, _, window, cx| {
							this.commit_detail_text_mode = true;
							this.sync_commit_detail_text_buffer(window, cx);
							cx.notify();
						})),
				)
				.child(
					Button::new("commit-detail-open-mini")
						.label("Open Mini")
						.on_click(cx.listener({
							let r = repo_path.clone();
							let o = oid.clone();
							move |this, _, _, cx| {
								this.open_commit_viewer_mini(r.clone(), o.clone(), cx);
							}
						})),
				)
				.child(view.render_alerts_button(store, cx)),
		);

	let root = v_flex().w_full().flex_1().gap_3().child(header);

	if view.commit_detail_loading {
		return root.child(
			div()
				.w_full()
				.py_12()
				.flex()
				.items_center()
				.justify_center()
				.child(render_ring_spinner(
					"commit-detail-loading-ring",
					30.0,
					dark,
					Some("Loading commit details…"),
				)),
		);
	}

	let Some(details) = view.selected_commit_details.as_ref() else {
		let msg = view
			.repo_operation_status
			.clone()
			.unwrap_or_else(|| "Commit details are unavailable.".to_string());
		return root.child(
			div()
				.p_4()
				.border_1()
				.border_color(border_color)
				.rounded(px(5.))
				.bg(surface_bg)
				.text_xs()
				.text_color(dim_color)
				.child(msg),
		);
	};

	if text_mode {
		let text_state = view.commit_detail_text_state.clone();
		return root.child(
			v_flex()
				.w_full()
				.flex_1()
				.min_h(px(360.))
				.gap_1p5()
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child("Selectable plain-text view — highlight any text and press Ctrl+C to copy."),
				)
				.child(
					div()
						.w_full()
						.h(px(420.))
						.child(Textarea::new(&text_state).h_full().w_full()),
				),
		);
	}

	let meta_row = |label: &str, value: String| -> Div {
		h_flex()
			.w_full()
			.items_start()
			.gap_3()
			.px_3()
			.py_2()
			.border_t_1()
			.border_color(border_color)
			.child(
				div()
					.w(px(120.))
					.flex_shrink_0()
					.text_xs()
					.text_color(dim_color)
					.child(label.to_string()),
			)
			.child(div().flex_1().min_w_0().text_xs().child(value))
	};

	let summary_card = v_flex()
		.w_full()
		.border_1()
		.border_color(border_color)
		.rounded(px(5.))
		.bg(surface_bg)
		.child(
			v_flex()
				.px_3()
				.py_3()
				.gap_1()
				.child(div().text_sm().font_semibold().child(details.summary.clone()))
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child(format!(
							"{} files changed · +{} · -{}",
							details.files_changed, details.insertions, details.deletions
						)),
				),
		)
		.child(meta_row("Commit SHA", details.oid.clone()))
		.child(meta_row(
			"Author",
			format!("{} <{}>", details.author_name, details.author_email),
		))
		.child(meta_row("Authored", details.authored_at.clone()));

	let message_box = v_flex()
		.w_full()
		.border_1()
		.border_color(border_color)
		.rounded(px(5.))
		.bg(surface_bg)
		.child(
			div()
				.px_3()
				.py_2()
				.border_b_1()
				.border_color(border_color)
				.text_xs()
				.font_semibold()
				.child("Commit Message"),
		)
		.child(
			div()
				.px_3()
				.py_3()
				.text_xs()
				.child(details.message.trim().to_string()),
		);

	root.child(summary_card).child(message_box)
}
