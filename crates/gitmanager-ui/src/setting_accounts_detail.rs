//! Settings → Accounts view (`setting_accounts_detail`).
//!
//! Manages provider access without custom OAuth apps:
//! - Git itself as a first-class provider (`git config` + credential helper + detected hosts)
//! - GitHub via `gh` CLI (with missing-CLI warning banner & guided installer)
//! - GitLab via `glab` CLI or encrypted OS token (Mini prompt)
//! - Bitbucket / GitBucket via encrypted OS token (Mini prompt)
//! - Per-provider Access permission switches persisted in `data/account/access_policies.json`

use crate::account_token_mini::open_account_token_mini_window;
use crate::main_view::MainView;
use crate::server::WorkspaceStore;
use gitmanager_core::provider_access::{AccountAccessPermissions, ProviderAccessPolicy};
use gpui_kit::component::{
	button::Button, h_flex, switch::Switch, v_flex, ActiveTheme as _, Disableable as _, StyledExt as _,
};
use gpui_kit::{
	ParentElement as _, Styled as _, *,
};

/// Renders the `Settings → Accounts` tab.
pub fn render_setting_accounts_detail(
	view: &mut MainView,
	_store: &WorkspaceStore,
	cx: &mut Context<MainView>,
) -> Div {
	let dark = view.theme_dark;
	let border_color = cx.theme().border;
	let surface_bg = cx.theme().colors.group_box;
	let subtle_bg = cx.theme().muted;
	let dim_color = cx.theme().muted_foreground;
	let fg_color = cx.theme().foreground;
	let ok_color: Hsla = if dark { rgb(0x3fb950).into() } else { rgb(0x1a7f37).into() };
	let warn_color: Hsla = if dark { rgb(0xd29922).into() } else { rgb(0x9a6700).into() };
	let warn_bg: Hsla = if dark { rgba(0xd2992218).into() } else { rgba(0x9a670014).into() };

	let env_snap = view.accounts_env.clone();
	let busy = view.accounts_busy;
	let initial_loading = busy && !view.accounts_loaded;

	let mut root = v_flex().w_full().gap_3();

	// Top header + Refresh button
	root = root.child(
		h_flex()
			.w_full()
			.items_center()
			.justify_between()
			.gap_2()
			.child(
				v_flex()
					.gap_0p5()
					.child(div().text_sm().font_semibold().child("Accounts & Provider Access"))
					.child(
						div()
							.text_xs()
							.text_color(dim_color)
							.child("Uses Git, official provider CLIs (gh / glab), and your OS encrypted credential manager — no custom OAuth app required."),
					),
			)
			.child(
				Button::new("accounts-refresh-env")
					.label(if busy { "Checking…" } else { "Re-check" })
					.disabled(busy)
					.on_click(cx.listener(|this, _, _, cx| {
						this.refresh_accounts_environment(cx);
					})),
			),
	);

	if let Some(status) = &view.accounts_status {
		root = root.child(
			div()
				.w_full()
				.px_3()
				.py_2()
				.bg(surface_bg)
				.border_1()
				.border_color(border_color)
				.rounded(px(5.))
				.text_xs()
				.text_color(fg_color)
				.child(status.clone()),
		);
	}

	// OS Credential Store status strip (includes Linux Secret Service installer when missing)
	let cred = &env_snap.credential_store;
	let mut cred_box = v_flex()
		.w_full()
		.p_3()
		.gap_1p5()
		.bg(surface_bg)
		.border_1()
		.border_color(if cred.available || initial_loading { border_color } else { warn_color })
		.rounded(px(5.))
		.child(
			h_flex()
				.w_full()
				.items_center()
				.justify_between()
				.child(
					div()
						.text_xs()
						.font_semibold()
						.child(if initial_loading { "OS Credential Store · Detecting…".to_string() } else { format!("OS Credential Store · {}", cred.backend_name) }),
				)
				.child(
					div()
						.text_xs()
						.font_semibold()
						.text_color(if initial_loading { dim_color } else if cred.available { ok_color } else { warn_color })
						.child(if initial_loading { "Checking…" } else if cred.available { "Active" } else { "Not Installed" }),
				),
		)
		.child(div().text_xs().text_color(dim_color).child(cred.detail.clone()));

	if cred.needs_install {
		if let Some(hint) = &cred.install_hint {
			cred_box = cred_box.child(div().text_xs().text_color(fg_color).child(hint.clone()));
		}
		cred_box = cred_box.child(
			h_flex().pt_1().child(
				Button::new("accounts-install-linux-keyring")
					.label("Install Secret Service")
					.disabled(busy)
					.on_click(cx.listener(|this, _, _, cx| {
						this.install_linux_keyring(cx);
					})),
			),
		);
	}
	root = root.child(cred_box);

	// 1. Git (First-class Provider)
	let git = &env_snap.git;
	let git_identity = match (&git.user_name, &git.user_email) {
		(Some(name), Some(email)) => format!("{name} <{email}>"),
		(Some(name), None) => name.clone(),
		(None, Some(email)) => email.clone(),
		(None, None) => "No global git user.name / user.email configured".to_string(),
	};
	let git_hosts = git.detected_hosts.join(", ");
	let git_helper = git
		.credential_helper
		.clone()
		.unwrap_or_else(|| "default / SSH".to_string());

	let git_box = section_card(
		"Git (Local & Credential Helper)",
		if initial_loading { "Checking…" } else if git.installed { "Connected" } else { "Missing" },
		if initial_loading { dim_color } else if git.installed { ok_color } else { warn_color },
		border_color,
		surface_bg,
		subtle_bg,
	)
	.child(kv_line("Identity", &git_identity, border_color, dim_color))
	.child(kv_line("Credential helper", &git_helper, border_color, dim_color))
	.child(kv_line("Detected providers", &git_hosts, border_color, dim_color));
	root = root.child(git_box);

	// 2. GitHub (via `gh` CLI)
	let gh = &env_snap.github_cli;
	let gh_status_label = if initial_loading {
		"Checking…"
	} else if !gh.installed {
		"CLI Missing"
	} else if gh.authenticated {
		"Connected"
	} else {
		"Not Signed In"
	};
	let gh_status_color = if initial_loading {
		dim_color
	} else if gh.authenticated {
		ok_color
	} else {
		warn_color
	};
	let mut gh_box = section_card(
		"GitHub (gh CLI)",
		gh_status_label,
		gh_status_color,
		border_color,
		surface_bg,
		subtle_bg,
	);

	if !initial_loading && !gh.installed && !view.accounts_dismissed_gh_prompt {
		gh_box = gh_box.child(
			v_flex()
				.w_full()
				.p_3()
				.gap_2()
				.bg(warn_bg)
				.border_t_1()
				.border_color(warn_color)
				.child(
					div()
						.text_xs()
						.font_semibold()
						.text_color(warn_color)
						.child("Some features may be disabled because GitHub CLI (gh) wasn't found here."),
				)
				.child(
					div()
						.text_xs()
						.text_color(dim_color)
						.child("GitHub PR monitoring, remote repository settings, and CLI sign-in require `gh`. Local Git, commits, and SSH/HTTPS push still work normally."),
				)
				.child(
					h_flex()
						.items_center()
						.gap_2()
						.child(
							Button::new("accounts-install-gh")
								.label("Install GitHub CLI")
								.disabled(busy)
								.on_click(cx.listener(|this, _, _, cx| {
									this.install_provider_cli("gh".to_string(), cx);
								})),
						)
						.child(
							Button::new("accounts-recheck-gh")
								.label("Re-check")
								.disabled(busy)
								.on_click(cx.listener(|this, _, _, cx| {
									this.refresh_accounts_environment(cx);
								})),
						)
						.child(
							Button::new("accounts-dismiss-gh")
								.label("Continue without gh")
								.on_click(cx.listener(|this, _, _, cx| {
									this.accounts_dismissed_gh_prompt = true;
									cx.notify();
								})),
						),
				),
		);
	} else {
		let account_str = gh
			.account_login
			.clone()
			.unwrap_or_else(|| gh.detail.clone());
		gh_box = gh_box.child(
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
						.gap_0p5()
						.child(div().text_xs().font_semibold().child(account_str))
						.child(
							div()
								.text_xs()
								.text_color(dim_color)
								.child(gh.version.clone().unwrap_or_else(|| gh.detail.clone())),
						),
				)
				.child(if gh.installed {
					Button::new("accounts-gh-login")
						.label(if gh.authenticated {
							"Switch / Re-auth (gh)"
						} else {
							"Sign in with gh CLI"
						})
						.disabled(busy)
						.on_click(cx.listener(|this, _, _, cx| {
							this.launch_cli_login("gh".to_string(), cx);
						}))
				} else {
					Button::new("accounts-install-gh-inline")
						.label("Install gh CLI")
						.disabled(busy)
						.on_click(cx.listener(|this, _, _, cx| {
							this.install_provider_cli("gh".to_string(), cx);
						}))
				}),
		);
	}

	let gh_policy = find_or_default_policy(
		&env_snap.policies,
		"github",
		"github.com",
		gh.account_login.as_deref().unwrap_or("github"),
		"gh-cli",
	);
	gh_box = render_access_toggles(gh_box, "gh", gh_policy, border_color, dim_color, cx);
	root = root.child(gh_box);

	// 3. GitLab (`glab` CLI or Encrypted Token via Mini)
	let glab = &env_snap.gitlab_cli;
	let gitlab_token_policy = env_snap
		.policies
		.iter()
		.find(|p| p.provider.eq_ignore_ascii_case("gitlab") && p.has_stored_token)
		.cloned();
	let gitlab_connected = glab.authenticated || gitlab_token_policy.is_some();
	let mut gitlab_box = section_card(
		"GitLab (glab CLI or Token)",
		if gitlab_connected { "Connected" } else { "Not Connected" },
		if gitlab_connected { ok_color } else { dim_color },
		border_color,
		surface_bg,
		subtle_bg,
	)
	.child(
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
					.gap_0p5()
					.child(div().text_xs().font_semibold().child(
						if let Some(tok) = &gitlab_token_policy {
							format!("{} @ {} (OS Encrypted Token)", tok.username, tok.host)
						} else if let Some(user) = &glab.account_login {
							format!("{user} @ gitlab.com (glab CLI)")
						} else {
							glab.detail.clone()
						},
					))
					.child(
						div()
							.text_xs()
							.text_color(dim_color)
							.child("Connect via glab CLI or open the Mini Token Prompt for cloud/self-hosted GitLab."),
					),
			)
			.child(
				h_flex()
					.items_center()
					.gap_1p5()
					.child(if glab.installed {
						Button::new("accounts-glab-login")
							.label("Sign in (glab)")
							.disabled(busy)
							.on_click(cx.listener(|this, _, _, cx| {
								this.launch_cli_login("glab".to_string(), cx);
							}))
					} else {
						Button::new("accounts-install-glab")
							.label("Install glab")
							.disabled(busy)
							.on_click(cx.listener(|this, _, _, cx| {
								this.install_provider_cli("glab".to_string(), cx);
							}))
					})
					.child(
						Button::new("accounts-gitlab-token-mini")
							.label("Token (Mini)")
							.on_click(cx.listener(|_, _, _, cx| {
								open_account_token_mini_window(
									"gitlab".to_string(),
									"gitlab.com".to_string(),
									String::new(),
									cx,
								);
							})),
					),
			),
	);

	let gl_policy = gitlab_token_policy.unwrap_or_else(|| {
		find_or_default_policy(
			&env_snap.policies,
			"gitlab",
			"gitlab.com",
			glab.account_login.as_deref().unwrap_or("gitlab"),
			"glab-cli",
		)
	});
	gitlab_box = render_access_toggles(gitlab_box, "gl", gl_policy, border_color, dim_color, cx);
	root = root.child(gitlab_box);

	// 4. Bitbucket / GitBucket (Token via Mini Window -> OS Encrypted Credential Store)
	let bucket_policies: Vec<ProviderAccessPolicy> = env_snap
		.policies
		.iter()
		.filter(|p| {
			p.provider.eq_ignore_ascii_case("bitbucket")
				|| p.provider.eq_ignore_ascii_case("gitbucket")
		})
		.cloned()
		.collect();

	let mut bucket_box = section_card(
		"Bitbucket & GitBucket (Encrypted Token via Mini)",
		if bucket_policies.is_empty() {
			"Not Connected"
		} else {
			"Connected"
		},
		if bucket_policies.is_empty() { dim_color } else { ok_color },
		border_color,
		surface_bg,
		subtle_bg,
	)
	.child(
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
				div()
					.text_xs()
					.text_color(dim_color)
					.child("Connect Bitbucket or self-hosted GitBucket using a Mini Access Token prompt stored encrypted on your OS."),
			)
			.child(
				h_flex()
					.items_center()
					.gap_1p5()
					.child(
						Button::new("accounts-add-bitbucket")
							.label("Connect Bitbucket")
							.on_click(cx.listener(|_, _, _, cx| {
								open_account_token_mini_window(
									"bitbucket".to_string(),
									"bitbucket.org".to_string(),
									String::new(),
									cx,
								);
							})),
					)
					.child(
						Button::new("accounts-add-gitbucket")
							.label("Connect GitBucket")
							.on_click(cx.listener(|_, _, _, cx| {
								open_account_token_mini_window(
									"gitbucket".to_string(),
									"localhost:8080".to_string(),
									String::new(),
									cx,
								);
							})),
					),
			),
	);

	for (idx, pol) in bucket_policies.into_iter().enumerate() {
		let edit_prov = pol.provider.clone();
		let edit_host = pol.host.clone();
		let edit_user = pol.username.clone();
		let rm_prov = pol.provider.clone();
		let rm_host = pol.host.clone();
		bucket_box = bucket_box.child(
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
						.gap_0p5()
						.child(
							div()
								.text_xs()
								.font_semibold()
								.child(format!("{} · {} @ {}", pol.provider, pol.username, pol.host)),
						)
						.child(
							div()
								.text_xs()
								.text_color(ok_color)
								.child("Token encrypted in OS Credential Store"),
						),
				)
				.child(
					h_flex()
						.items_center()
						.gap_1p5()
						.child(
							Button::new(("accounts-bucket-rotate", idx as u64))
								.label("Update Token")
								.on_click(cx.listener(move |_, _, _, cx| {
									open_account_token_mini_window(
										edit_prov.clone(),
										edit_host.clone(),
										edit_user.clone(),
										cx,
									);
								})),
						)
						.child(
							Button::new(("accounts-bucket-disconnect", idx as u64))
								.label("Disconnect")
								.on_click(cx.listener(move |this, _, _, cx| {
									this.disconnect_provider_account(
										rm_prov.clone(),
										rm_host.clone(),
										cx,
									);
								})),
						),
				),
		);
		bucket_box = render_access_toggles(
			bucket_box,
			if idx == 0 { "bk0" } else { "bk1" },
			pol,
			border_color,
			dim_color,
			cx,
		);
	}

	root.child(bucket_box)
}

fn find_or_default_policy(
	policies: &[ProviderAccessPolicy],
	provider: &str,
	host: &str,
	username: &str,
	auth_method: &str,
) -> ProviderAccessPolicy {
	policies
		.iter()
		.find(|p| p.provider.eq_ignore_ascii_case(provider) && p.host.eq_ignore_ascii_case(host))
		.cloned()
		.unwrap_or_else(|| ProviderAccessPolicy {
			provider: provider.to_string(),
			host: host.to_string(),
			username: username.to_string(),
			auth_method: auth_method.to_string(),
			has_stored_token: false,
			permissions: AccountAccessPermissions::default(),
		})
}

fn render_access_toggles(
	mut box_el: Div,
	prefix: &'static str,
	policy: ProviderAccessPolicy,
	border_color: Hsla,
	dim_color: Hsla,
	cx: &mut Context<MainView>,
) -> Div {
	let toggles: [(&str, &str, bool, fn(&mut AccountAccessPermissions, bool)); 4] = [
		("meta", "Repo & Branch Metadata", policy.permissions.allow_repo_metadata, |p, v| p.allow_repo_metadata = v),
		("pr", "PRs / MRs & CI Status", policy.permissions.allow_pr_and_ci, |p, v| p.allow_pr_and_ci = v),
		("remote", "Remote Settings & Push", policy.permissions.allow_remote_settings_and_push, |p, v| p.allow_remote_settings_and_push = v),
		("cloud", "Cloud Archive Sync", policy.permissions.allow_cloud_archive, |p, v| p.allow_cloud_archive = v),
	];

	let mut row = h_flex()
		.w_full()
		.flex_wrap()
		.items_center()
		.gap_4()
		.px_3()
		.py_2()
		.border_t_1()
		.border_color(border_color)
		.child(div().text_xs().text_color(dim_color).child("Access:"));

	for (key, label, checked, setter) in toggles {
		let base_pol = policy.clone();
		let id_str: SharedString = format!("acc-perm-{prefix}-{key}").into();
		row = row.child(
			Switch::new(id_str)
				.label(label)
				.checked(checked)
				.on_click(cx.listener(move |this, next: &bool, _, cx| {
					let mut updated = base_pol.clone();
					setter(&mut updated.permissions, *next);
					this.save_provider_access_policy(updated, cx);
				})),
		);
	}

	box_el = box_el.child(row);
	box_el
}

fn section_card(
	title: &str,
	status_text: &str,
	status_color: Hsla,
	border_color: Hsla,
	surface_bg: Hsla,
	subtle_bg: Hsla,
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
				.child(div().text_xs().font_semibold().text_color(status_color).child(status_text.to_string())),
		)
}

fn kv_line(label: &str, value: &str, border_color: Hsla, dim_color: Hsla) -> Div {
	h_flex()
		.w_full()
		.items_center()
		.justify_between()
		.gap_3()
		.px_3()
		.py_1p5()
		.border_t_1()
		.border_color(border_color)
		.text_xs()
		.child(div().text_color(dim_color).child(label.to_string()))
		.child(div().font_medium().child(value.to_string()))
}
