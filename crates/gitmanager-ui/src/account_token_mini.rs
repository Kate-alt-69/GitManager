//! Compact Mini Access Token Prompt window (`account_token_mini`).
//!
//! Used for token-based providers (Bitbucket, GitBucket, or token-mode GitLab)
//! where no official first-party CLI is used. Tokens are stored encrypted in
//! the OS native credential store (Windows Credential Manager, macOS Keychain,
//! or Linux Freedesktop Secret Service) and never written to plain-text JSON.

use crate::icons::apply_native_window_icon;
use crate::server::{WorkspaceHandle, WorkspaceStore};
use gitmanager_core::provider_access::{
	connect_token_account, install_linux_secret_service, probe_credential_store,
	CredentialStoreStatus,
};
use gpui_kit::component::{
	button::Button, h_flex, input::{Input, InputState}, v_flex, ActiveTheme as _, Disableable as _, StyledExt as _,
};
use gpui_kit::{
	AppContext as _, ParentElement as _,
	Styled as _, *,
};

/// Opens the fixed-size Mini Access Token Prompt window for a provider.
pub fn open_account_token_mini_window(
	provider: String,
	default_host: String,
	default_username: String,
	cx: &mut App,
) {
	let title_provider = match provider.to_ascii_lowercase().as_str() {
		"bitbucket" => "Bitbucket",
		"gitbucket" => "GitBucket",
		"gitlab" => "GitLab",
		_ => "Provider",
	};
	let title = format!("GitManager Mini · {title_provider} Access Token");
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::centered(None, size(px(480.), px(410.)), cx)),
		window_min_size: Some(size(px(480.), px(410.))),
		is_resizable: false,
		titlebar: Some(TitlebarOptions {
			title: Some(title.into()),
			..Default::default()
		}),
		app_id: Some("gitmanager-mini-account-token".into()),
		..Default::default()
	};
	gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| {
			AccountTokenMiniView::new(provider, default_host, default_username, window, cx)
		});
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	})
	.detach_and_log_err(cx);
}

/// Interactive Mini window for entering and encrypting a provider access token.
pub struct AccountTokenMiniView {
	workspace: Entity<WorkspaceStore>,
	provider: String,
	host_input: Entity<InputState>,
	username_input: Entity<InputState>,
	token_input: Entity<InputState>,
	cred_store: CredentialStoreStatus,
	busy: bool,
	status: Option<String>,
	error: Option<String>,
}

impl AccountTokenMiniView {
	pub fn new(
		provider: String,
		default_host: String,
		default_username: String,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> Self {
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let host_input = cx.new(|cx| {
			let mut state = InputState::new(window, cx).placeholder("e.g. bitbucket.org or git.company.com");
			if !default_host.is_empty() {
				state.set_value(default_host, window, cx);
			}
			state
		});
		let username_input = cx.new(|cx| {
			let mut state = InputState::new(window, cx).placeholder("Username or workspace handle");
			if !default_username.is_empty() {
				state.set_value(default_username, window, cx);
			}
			state
		});
		let token_input = cx.new(|cx| {
			InputState::new(window, cx)
				.placeholder("Paste Personal Access Token or App Password")
				.masked(true)
		});
		let cred_store = probe_credential_store();

		Self {
			workspace,
			provider,
			host_input,
			username_input,
			token_input,
			cred_store,
			busy: false,
			status: None,
			error: None,
		}
	}

	fn save_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let host = self.host_input.read(cx).value().trim().to_string();
		let username = self.username_input.read(cx).value().trim().to_string();
		let token = self.token_input.read(cx).value().trim().to_string();
		if host.is_empty() || username.is_empty() || token.is_empty() {
			self.error = Some("Host, username, and access token are all required.".to_string());
			cx.notify();
			return;
		}

		self.busy = true;
		self.error = None;
		self.status = Some(format!(
			"Encrypting token in {}…",
			self.cred_store.backend_name
		));
		cx.notify();

		let provider = self.provider.clone();
		let workspace = self.workspace.clone();
		let win_handle = window.window_handle();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					connect_token_account(&provider, &host, &username, &token)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match result {
					Ok(_) => {
						this.status = Some("Access token encrypted and saved.".to_string());
						workspace.update(cx, |store, cx| store.refresh(cx));
						let _ = win_handle.update(cx, |_, window, _| {
							window.remove_window();
						});
					}
					Err(err) => {
						this.status = None;
						this.error = Some(err);
					}
				}
				cx.notify();
			});
		})
		.detach();
	}

	fn install_keyring(&mut self, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		self.busy = true;
		self.error = None;
		self.status = Some("Installing Linux Secret Service (gnome-keyring + libsecret)…".to_string());
		cx.notify();

		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					let res = install_linux_secret_service();
					let store = probe_credential_store();
					(res, store)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				this.cred_store = result.1;
				match result.0 {
					Ok(msg) => this.status = Some(msg),
					Err(err) => {
						this.status = None;
						this.error = Some(err);
					}
				}
				cx.notify();
			});
		})
		.detach();
	}
}

impl Render for AccountTokenMiniView {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let bg = cx.theme().background;
		let surface = cx.theme().colors.group_box;
		let border = cx.theme().border;
		let muted = cx.theme().muted_foreground;
		let fg = cx.theme().foreground;
		let warn_color: Hsla = rgb(0xd29922).into();
		let ok_color: Hsla = rgb(0x3fb950).into();
		let err_color = cx.theme().colors.danger_foreground;

		let provider_title = match self.provider.to_ascii_lowercase().as_str() {
			"bitbucket" => "Bitbucket",
			"gitbucket" => "GitBucket",
			"gitlab" => "GitLab",
			_ => "Provider",
		};

		let mut vault_box = v_flex()
			.w_full()
			.p_2p5()
			.gap_1()
			.bg(surface)
			.border_1()
			.border_color(if self.cred_store.available { border } else { warn_color })
			.rounded(px(5.))
			.child(
				h_flex()
					.items_center()
					.justify_between()
					.child(
						div()
							.text_xs()
							.font_semibold()
							.text_color(if self.cred_store.available { ok_color } else { warn_color })
							.child(format!("Vault: {}", self.cred_store.backend_name)),
					)
					.child(
						div()
							.text_xs()
							.text_color(muted)
							.child(if self.cred_store.available {
								"Encrypted"
							} else {
								"Install Required"
							}),
					),
			)
			.child(div().text_xs().text_color(muted).child(self.cred_store.detail.clone()));

		if self.cred_store.needs_install {
			if let Some(hint) = &self.cred_store.install_hint {
				vault_box = vault_box.child(div().text_xs().text_color(fg).child(hint.clone()));
			}
			vault_box = vault_box.child(
				h_flex().pt_1().child(
					Button::new("token-mini-install-keyring")
						.label("Install Secret Service")
						.disabled(self.busy)
						.on_click(cx.listener(|this, _, _, cx| this.install_keyring(cx))),
				),
			);
		}

		let mut body = v_flex()
			.size_full()
			.p_4()
			.gap_3()
			.bg(bg)
			.text_color(fg)
			.child(
				v_flex()
					.gap_0p5()
					.child(
						div()
							.text_base()
							.font_semibold()
							.child(format!("Connect {provider_title} Account")),
					)
					.child(
						div()
							.text_xs()
							.text_color(muted)
							.child("Enter an Access Token or App Password. It is encrypted in your OS credential store and never written to plain-text settings."),
					),
			)
			.child(vault_box)
			.child(
				v_flex()
					.gap_1()
					.child(div().text_xs().font_medium().child("Host"))
					.child(Input::new(&self.host_input)),
			)
			.child(
				v_flex()
					.gap_1()
					.child(div().text_xs().font_medium().child("Username / Workspace"))
					.child(Input::new(&self.username_input)),
			)
			.child(
				v_flex()
					.gap_1()
					.child(div().text_xs().font_medium().child("Access Token"))
					.child(Input::new(&self.token_input)),
			);

		if let Some(err) = &self.error {
			body = body.child(div().text_xs().text_color(err_color).child(err.clone()));
		} else if let Some(status) = &self.status {
			body = body.child(div().text_xs().text_color(muted).child(status.clone()));
		}

		let win_handle = window.window_handle();
		body.child(
			h_flex()
				.w_full()
				.justify_end()
				.gap_2()
				.pt_1()
				.child(
					Button::new("token-mini-cancel")
						.label("Cancel")
						.disabled(self.busy)
						.on_click(move |_, _, cx| {
							let _ = win_handle.update(cx, |_, window, _| {
								window.remove_window();
							});
						}),
				)
				.child(
					Button::new("token-mini-save")
						.label(if self.busy { "Saving…" } else { "Save Encrypted Token" })
						.disabled(self.busy || !self.cred_store.available)
						.on_click(cx.listener(|this, _, window, cx| {
							this.save_token(window, cx);
						})),
				),
		)
	}
}
