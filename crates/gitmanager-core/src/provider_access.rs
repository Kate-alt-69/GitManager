//! Provider account discovery, CLI detection (`git`, `gh`, `glab`), per-provider
//! access policies, and OS-native encrypted credential storage.
//!
//! Security model:
//! - No custom OAuth client secrets are used; GitHub and GitLab authenticate
//!   directly through their official CLIs (`gh`, `glab`), and Git itself is
//!   probed as a first-class provider (`git config` + credential helper).
//! - Access tokens for token-based providers (Bitbucket, GitBucket, or
//!   token-mode GitLab) are stored exclusively in the OS credential store
//!   (Windows Credential Manager, macOS Keychain, Linux Freedesktop Secret
//!   Service) and are NEVER written to `data/account/access_policies.json`.

use crate::storage::data_dir;
use serde::{Deserialize, Serialize};
use std::fs;
#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
fn hidden_cmd(program: &str) -> Command {
	use std::os::windows::process::CommandExt;
	const CREATE_NO_WINDOW: u32 = 0x0800_0000;
	let mut cmd = Command::new(program);
	cmd.creation_flags(CREATE_NO_WINDOW);
	cmd.stdin(Stdio::null());
	cmd
}

#[cfg(not(target_os = "windows"))]
fn hidden_cmd(program: &str) -> Command {
	let mut cmd = Command::new(program);
	cmd.stdin(Stdio::null());
	cmd
}

/// Per-provider access permissions controlled by the user in Settings → Accounts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountAccessPermissions {
	pub allow_repo_metadata: bool,
	pub allow_pr_and_ci: bool,
	pub allow_remote_settings_and_push: bool,
	pub allow_cloud_archive: bool,
}

impl Default for AccountAccessPermissions {
	fn default() -> Self {
		Self {
			allow_repo_metadata: true,
			allow_pr_and_ci: true,
			allow_remote_settings_and_push: true,
			allow_cloud_archive: false,
		}
	}
}

/// Non-secret persisted account policy & metadata for a single provider entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderAccessPolicy {
	pub provider: String, // "git" | "github" | "gitlab" | "bitbucket" | "gitbucket"
	pub host: String,
	pub username: String,
	pub auth_method: String, // "git-cli" | "gh-cli" | "glab-cli" | "os-credential-token"
	pub has_stored_token: bool,
	#[serde(default)]
	pub permissions: AccountAccessPermissions,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AccessPoliciesFile {
	policies: Vec<ProviderAccessPolicy>,
}

/// Detected local Git identity and credential helper status.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GitAccountStatus {
	pub installed: bool,
	pub version: Option<String>,
	pub user_name: Option<String>,
	pub user_email: Option<String>,
	pub credential_helper: Option<String>,
	pub detected_hosts: Vec<String>,
}

/// Detection status for a provider CLI (`gh` or `glab`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CliToolStatus {
	pub tool: String,
	pub installed: bool,
	pub version: Option<String>,
	pub authenticated: bool,
	pub account_login: Option<String>,
	pub host: Option<String>,
	pub detail: String,
}

/// Status of the OS native encrypted credential store.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CredentialStoreStatus {
	pub backend_name: String,
	pub available: bool,
	pub needs_install: bool,
	pub install_hint: Option<String>,
	pub detail: String,
}

/// Complete snapshot rendered in Settings → Accounts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountsEnvironmentSnapshot {
	pub git: GitAccountStatus,
	pub github_cli: CliToolStatus,
	pub gitlab_cli: CliToolStatus,
	pub credential_store: CredentialStoreStatus,
	pub policies: Vec<ProviderAccessPolicy>,
}

fn policies_path() -> Result<PathBuf, String> {
	crate::storage::ensure_data_layout()?;
	let dir = data_dir()?.join("account");
	fs::create_dir_all(&dir).map_err(|e| format!("Could not create account directory: {e}"))?;
	Ok(dir.join("access_policies.json"))
}

/// Loads all saved non-secret provider access policies.
pub fn load_access_policies() -> Result<Vec<ProviderAccessPolicy>, String> {
	let path = policies_path()?;
	if !path.is_file() {
		return Ok(Vec::new());
	}
	let raw = fs::read_to_string(&path)
		.map_err(|e| format!("Could not read access policies: {e}"))?;
	let parsed: AccessPoliciesFile = serde_json::from_str(&raw)
		.map_err(|e| format!("Could not parse access policies: {e}"))?;
	Ok(parsed.policies)
}

/// Persists all non-secret provider access policies atomically.
pub fn save_access_policies(policies: &[ProviderAccessPolicy]) -> Result<(), String> {
	let path = policies_path()?;
	let payload = AccessPoliciesFile {
		policies: policies.to_vec(),
	};
	let json = serde_json::to_string_pretty(&payload)
		.map_err(|e| format!("Could not serialize access policies: {e}"))?;
	let tmp = path.with_extension("json.tmp");
	fs::write(&tmp, json).map_err(|e| format!("Could not write temporary access policies: {e}"))?;
	fs::rename(&tmp, &path).map_err(|e| format!("Could not finalize access policies: {e}"))?;
	Ok(())
}

/// Upserts a provider's access policy (matching by provider + host).
pub fn upsert_access_policy(policy: ProviderAccessPolicy) -> Result<Vec<ProviderAccessPolicy>, String> {
	let mut policies = load_access_policies().unwrap_or_default();
	if let Some(existing) = policies.iter_mut().find(|p| {
		p.provider.eq_ignore_ascii_case(&policy.provider)
			&& p.host.eq_ignore_ascii_case(&policy.host)
	}) {
		*existing = policy;
	} else {
		policies.push(policy);
	}
	save_access_policies(&policies)?;
	Ok(policies)
}

/// Removes a provider access policy (and deletes any OS-stored token for it).
pub fn remove_access_policy(provider: &str, host: &str) -> Result<Vec<ProviderAccessPolicy>, String> {
	let _ = delete_secret_token(provider, host);
	let mut policies = load_access_policies().unwrap_or_default();
	policies.retain(|p| {
		!(p.provider.eq_ignore_ascii_case(provider) && p.host.eq_ignore_ascii_case(host))
	});
	save_access_policies(&policies)?;
	Ok(policies)
}

/// Captures a full live snapshot of Git identity, `gh`/`glab` CLI status, OS credential store,
/// and saved provider access policies.
pub fn probe_accounts_environment(indexed_hosts: &[String]) -> AccountsEnvironmentSnapshot {
	let git = probe_git_account(indexed_hosts);
	let github_cli = probe_github_cli();
	let gitlab_cli = probe_gitlab_cli();
	let credential_store = probe_credential_store();
	let policies = sync_auto_detected_accounts(&git, &github_cli, &gitlab_cli);
	AccountsEnvironmentSnapshot {
		git,
		github_cli,
		gitlab_cli,
		credential_store,
		policies,
	}
}

/// Automatically registers/updates already-logged-in CLI and Git accounts in
/// `access_policies.json` (preserving user-customized permissions) so GitManager
/// can immediately use existing `gh`, `glab`, and `git` sessions without extra setup.
/// Token-only providers (Bitbucket, GitBucket) are never auto-created.
fn sync_auto_detected_accounts(
	git: &GitAccountStatus,
	github_cli: &CliToolStatus,
	gitlab_cli: &CliToolStatus,
) -> Vec<ProviderAccessPolicy> {
	let mut policies = load_access_policies().unwrap_or_default();
	let mut changed = false;

	if git.installed {
		let username = git
			.user_name
			.clone()
			.or_else(|| git.user_email.clone())
			.unwrap_or_else(|| "local-git".to_string());
		if let Some(existing) = policies
			.iter_mut()
			.find(|p| p.provider.eq_ignore_ascii_case("git"))
		{
			if existing.username != username {
				existing.username = username;
				changed = true;
			}
		} else {
			policies.push(ProviderAccessPolicy {
				provider: "git".to_string(),
				host: "local".to_string(),
				username,
				auth_method: "git-cli".to_string(),
				has_stored_token: false,
				permissions: AccountAccessPermissions::default(),
			});
			changed = true;
		}
	}

	if github_cli.installed && github_cli.authenticated {
		let host = github_cli
			.host
			.clone()
			.unwrap_or_else(|| "github.com".to_string());
		let username = github_cli
			.account_login
			.clone()
			.unwrap_or_else(|| "gh-cli".to_string());
		if let Some(existing) = policies
			.iter_mut()
			.find(|p| p.provider.eq_ignore_ascii_case("github"))
		{
			if existing.username != username || existing.auth_method != "gh-cli" {
				existing.username = username;
				existing.host = host;
				existing.auth_method = "gh-cli".to_string();
				changed = true;
			}
		} else {
			policies.push(ProviderAccessPolicy {
				provider: "github".to_string(),
				host,
				username,
				auth_method: "gh-cli".to_string(),
				has_stored_token: false,
				permissions: AccountAccessPermissions::default(),
			});
			changed = true;
		}
	}

	if gitlab_cli.installed && gitlab_cli.authenticated {
		let host = gitlab_cli
			.host
			.clone()
			.unwrap_or_else(|| "gitlab.com".to_string());
		let username = gitlab_cli
			.account_login
			.clone()
			.unwrap_or_else(|| "glab-cli".to_string());
		if let Some(existing) = policies.iter_mut().find(|p| {
			p.provider.eq_ignore_ascii_case("gitlab") && p.auth_method == "glab-cli"
		}) {
			if existing.username != username {
				existing.username = username;
				changed = true;
			}
		} else if !policies
			.iter()
			.any(|p| p.provider.eq_ignore_ascii_case("gitlab"))
		{
			policies.push(ProviderAccessPolicy {
				provider: "gitlab".to_string(),
				host,
				username,
				auth_method: "glab-cli".to_string(),
				has_stored_token: false,
				permissions: AccountAccessPermissions::default(),
			});
			changed = true;
		}
	}

	if changed {
		let _ = save_access_policies(&policies);
	}
	policies
}

/// Probes Git itself as a provider: user.name, user.email, credential.helper, and known hosts.
pub fn probe_git_account(indexed_hosts: &[String]) -> GitAccountStatus {
	let version = run_capture("git", &["--version"]).ok();
	let installed = version.is_some();
	let user_name = run_capture("git", &["config", "--global", "--get", "user.name"])
		.ok()
		.filter(|s| !s.is_empty());
	let user_email = run_capture("git", &["config", "--global", "--get", "user.email"])
		.ok()
		.filter(|s| !s.is_empty());
	let credential_helper = run_capture("git", &["config", "--get", "credential.helper"])
		.ok()
		.filter(|s| !s.is_empty());

	let mut hosts = Vec::new();
	for h in indexed_hosts {
		let trimmed = h.trim().to_string();
		if !trimmed.is_empty() && !hosts.iter().any(|x: &String| x.eq_ignore_ascii_case(&trimmed)) {
			hosts.push(trimmed);
		}
	}
	if hosts.is_empty() {
		hosts.push("local".to_string());
	}

	GitAccountStatus {
		installed,
		version,
		user_name,
		user_email,
		credential_helper,
		detected_hosts: hosts,
	}
}

/// Locates `gh` on PATH or standard Windows/macOS/Linux install locations.
pub fn resolve_gh_binary() -> String {
	if run_capture("gh", &["--version"]).is_ok() {
		return "gh".to_string();
	}
	#[cfg(target_os = "windows")]
	{
		let mut candidates: Vec<PathBuf> = vec![
			PathBuf::from(r"C:\Program Files\GitHub CLI\gh.exe"),
			PathBuf::from(r"C:\Program Files (x86)\GitHub CLI\gh.exe"),
		];
		if let Ok(local) = std::env::var("LOCALAPPDATA") {
			candidates.push(Path::new(&local).join("Programs").join("GitHub CLI").join("gh.exe"));
			candidates.push(Path::new(&local).join("Microsoft").join("WinGet").join("Links").join("gh.exe"));
		}
		if let Ok(profile) = std::env::var("USERPROFILE") {
			candidates.push(Path::new(&profile).join("scoop").join("shims").join("gh.exe"));
		}
		if let Ok(prog_data) = std::env::var("ProgramData") {
			candidates.push(Path::new(&prog_data).join("chocolatey").join("bin").join("gh.exe"));
		}
		for candidate in candidates {
			if candidate.is_file() {
				return candidate.to_string_lossy().to_string();
			}
		}
		if let Ok(where_out) = run_capture("where", &["gh"]) {
			if let Some(first) = where_out.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
				return first.to_string();
			}
		}
	}
	"gh".to_string()
}

/// Locates `glab` on PATH or common Windows install locations.
pub fn resolve_glab_binary() -> String {
	if run_capture("glab", &["--version"]).is_ok() {
		return "glab".to_string();
	}
	#[cfg(target_os = "windows")]
	{
		let mut candidates: Vec<PathBuf> = vec![
			PathBuf::from(r"C:\Program Files\glab\glab.exe"),
			PathBuf::from(r"C:\Program Files (x86)\glab\glab.exe"),
		];
		if let Ok(local) = std::env::var("LOCALAPPDATA") {
			candidates.push(Path::new(&local).join("Programs").join("glab").join("glab.exe"));
			candidates.push(Path::new(&local).join("Microsoft").join("WinGet").join("Links").join("glab.exe"));
		}
		if let Ok(profile) = std::env::var("USERPROFILE") {
			candidates.push(Path::new(&profile).join("scoop").join("shims").join("glab.exe"));
		}
		for candidate in candidates {
			if candidate.is_file() {
				return candidate.to_string_lossy().to_string();
			}
		}
	}
	"glab".to_string()
}

/// Reads `~/.config/gh/hosts.yml` (or `%APPDATA%\GitHub CLI\hosts.yml`) as a fast,
/// zero-network fallback to detect an already-logged-in GitHub CLI account.
fn read_gh_hosts_login() -> Option<(String, String)> {
	let mut candidates: Vec<PathBuf> = Vec::new();
	if let Ok(cfg) = std::env::var("GH_CONFIG_DIR") {
		candidates.push(PathBuf::from(cfg).join("hosts.yml"));
	}
	#[cfg(target_os = "windows")]
	if let Ok(appdata) = std::env::var("APPDATA") {
		candidates.push(PathBuf::from(appdata).join("GitHub CLI").join("hosts.yml"));
	}
	if let Some(home) = dirs::home_dir() {
		candidates.push(home.join(".config").join("gh").join("hosts.yml"));
	}
	for path in candidates {
		let Ok(content) = fs::read_to_string(&path) else {
			continue;
		};
		let mut current_host: Option<String> = None;
		for line in content.lines() {
			let trimmed = line.trim();
			if trimmed.is_empty() || trimmed.starts_with('#') {
				continue;
			}
			if !line.starts_with(' ') && !line.starts_with('\t') && trimmed.ends_with(':') {
				current_host = Some(trimmed.trim_end_matches(':').to_string());
			} else if let Some(rest) = trimmed.strip_prefix("user:") {
				let user = rest.trim().trim_matches('"').trim_matches('\'').to_string();
				if !user.is_empty() {
					return Some((
						current_host.unwrap_or_else(|| "github.com".to_string()),
						user,
					));
				}
			}
		}
	}
	None
}

/// Probes GitHub CLI (`gh`) installation and active authentication state.
pub fn probe_github_cli() -> CliToolStatus {
	let bin = resolve_gh_binary();
	let Ok(ver_out) = run_capture(&bin, &["--version"]) else {
		return CliToolStatus {
			tool: "gh".to_string(),
			installed: false,
			version: None,
			authenticated: false,
			account_login: None,
			host: None,
			detail: "GitHub CLI (gh) was not found on PATH.".to_string(),
		};
	};
	let version = ver_out.lines().next().map(|l| l.trim().to_string());
	let hosts_fallback = read_gh_hosts_login();

	let auth_out = run_output_timeout(
		&bin,
		&["auth", "status"],
		&[("GH_PROMPT_DISABLED", "1"), ("NO_COLOR", "1")],
		5000,
	);
	match auth_out {
		Ok((success, stdout, stderr)) => {
			let combined = format!("{stdout}\n{stderr}");
			let authenticated = success
				|| combined.contains("Logged in to")
				|| hosts_fallback.is_some();
			let mut account_login = extract_login_from_auth_status(&combined)
				.or_else(|| hosts_fallback.as_ref().map(|(_, u)| u.clone()));
			if authenticated && account_login.is_none() {
				if let Ok((true, login_out, _)) = run_output_timeout(
					&bin,
					&["api", "user", "--jq", ".login"],
					&[("GH_PROMPT_DISABLED", "1")],
					3000,
				) {
					let trimmed = login_out.trim().to_string();
					if !trimmed.is_empty() {
						account_login = Some(trimmed);
					}
				}
			}
			let host = Some(
				hosts_fallback
					.map(|(h, _)| h)
					.unwrap_or_else(|| "github.com".to_string()),
			);
			let detail = if authenticated {
				match &account_login {
					Some(user) => format!("Auto-detected active gh session for {user} on github.com."),
					None => "Auto-detected active gh CLI session.".to_string(),
				}
			} else {
				"GitHub CLI is installed, but not signed in yet.".to_string()
			};
			CliToolStatus {
				tool: "gh".to_string(),
				installed: true,
				version,
				authenticated,
				account_login,
				host,
				detail,
			}
		}
		Err(e) => {
			if let Some((host, user)) = hosts_fallback {
				return CliToolStatus {
					tool: "gh".to_string(),
					installed: true,
					version,
					authenticated: true,
					account_login: Some(user.clone()),
					host: Some(host.clone()),
					detail: format!("Auto-detected gh session for {user} on {host}."),
				};
			}
			CliToolStatus {
				tool: "gh".to_string(),
				installed: true,
				version,
				authenticated: false,
				account_login: None,
				host: None,
				detail: format!("Could not query gh auth status: {e}"),
			}
		}
	}
}

/// Probes GitLab CLI (`glab`) installation and active authentication state.
pub fn probe_gitlab_cli() -> CliToolStatus {
	let bin = resolve_glab_binary();
	let Ok(ver_out) = run_capture(&bin, &["--version"]) else {
		return CliToolStatus {
			tool: "glab".to_string(),
			installed: false,
			version: None,
			authenticated: false,
			account_login: None,
			host: None,
			detail: "GitLab CLI (glab) is optional and not installed.".to_string(),
		};
	};
	let version = ver_out.lines().next().map(|l| l.trim().to_string());
	match run_output_timeout(&bin, &["auth", "status"], &[("NO_COLOR", "1")], 5000) {
		Ok((success, stdout, stderr)) => {
			let combined = format!("{stdout}\n{stderr}");
			let authenticated = success || combined.contains("Logged in to");
			let account_login = extract_login_from_auth_status(&combined);
			CliToolStatus {
				tool: "glab".to_string(),
				installed: true,
				version,
				authenticated,
				account_login: account_login.clone(),
				host: Some("gitlab.com".to_string()),
				detail: if authenticated {
					match account_login {
						Some(user) => format!("Auto-detected active glab session for {user}."),
						None => "Auto-detected active glab CLI session.".to_string(),
					}
				} else {
					"glab CLI is installed, but not signed in yet.".to_string()
				},
			}
		}
		Err(e) => CliToolStatus {
			tool: "glab".to_string(),
			installed: true,
			version,
			authenticated: false,
			account_login: None,
			host: None,
			detail: format!("Could not query glab auth status: {e}"),
		},
	}
}

fn extract_login_from_auth_status(output: &str) -> Option<String> {
	for line in output.lines() {
		let trimmed = line.trim();
		if let Some(idx) = trimmed.find("account ") {
			let rest = &trimmed[idx + "account ".len()..];
			let user = rest.split_whitespace().next().unwrap_or("").trim_matches(|c| c == '(' || c == ')' || c == ',');
			if !user.is_empty() {
				return Some(user.to_string());
			}
		}
		if let Some(idx) = trimmed.find("as ") {
			let rest = &trimmed[idx + "as ".len()..];
			let user = rest.split_whitespace().next().unwrap_or("").trim_matches(|c| c == '(' || c == ')' || c == ',');
			if !user.is_empty() {
				return Some(user.to_string());
			}
		}
	}
	None
}

/// Installs the official provider CLI (`gh` or `glab`) via the OS package manager.
pub fn install_provider_cli(tool: &str) -> Result<String, String> {
	let tool_lower = tool.trim().to_ascii_lowercase();
	#[cfg(target_os = "windows")]
	let (prog, args): (&str, Vec<&str>) = match tool_lower.as_str() {
		"gh" | "github" => (
			"winget",
			vec![
				"install",
				"--id",
				"GitHub.cli",
				"-e",
				"--accept-source-agreements",
				"--accept-package-agreements",
			],
		),
		"glab" | "gitlab" => (
			"winget",
			vec![
				"install",
				"--id",
				"GLab.GLab",
				"-e",
				"--accept-source-agreements",
				"--accept-package-agreements",
			],
		),
		other => return Err(format!("Unsupported provider CLI '{other}'.")),
	};

	#[cfg(target_os = "macos")]
	let (prog, args): (&str, Vec<&str>) = match tool_lower.as_str() {
		"gh" | "github" => ("brew", vec!["install", "gh"]),
		"glab" | "gitlab" => ("brew", vec!["install", "glab"]),
		other => return Err(format!("Unsupported provider CLI '{other}'.")),
	};

	#[cfg(target_os = "linux")]
	let (prog, args): (&str, Vec<&str>) = {
		let pkg = match tool_lower.as_str() {
			"gh" | "github" => "gh",
			"glab" | "gitlab" => "glab",
			other => return Err(format!("Unsupported provider CLI '{other}'.")),
		};
		if command_exists("apt-get") {
			("pkexec", vec!["apt-get", "install", "-y", pkg])
		} else if command_exists("dnf") {
			("pkexec", vec!["dnf", "install", "-y", pkg])
		} else if command_exists("pacman") {
			("pkexec", vec!["pacman", "-S", "--noconfirm", pkg])
		} else {
			return Err(format!(
				"No supported Linux package manager found. Please install `{pkg}` manually."
			));
		}
	};

	let output = hidden_cmd(prog)
		.args(&args)
		.output()
		.map_err(|e| format!("Could not launch `{prog}` to install `{tool_lower}`: {e}"))?;

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
		let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
		let msg = if !stderr.is_empty() { stderr } else { stdout };
		return Err(if msg.is_empty() {
			format!("Installation command `{prog}` exited with {}.", output.status)
		} else {
			msg
		});
	}

	let _ = crate::activity_log::record_activity(
		"account",
		"completed",
		tool_lower.clone(),
		None,
		format!("Installed {tool_lower} CLI"),
		format!("Installed {tool_lower} via {prog}."),
		None,
		None,
	);
	Ok(format!("Installed {tool_lower} CLI successfully."))
}

/// Launches the provider CLI's own interactive login flow (no custom OAuth app).
pub fn launch_cli_auth_login(tool: &str) -> Result<String, String> {
	let tool_lower = tool.trim().to_ascii_lowercase();
	let bin = if tool_lower == "gh" || tool_lower == "github" {
		resolve_gh_binary()
	} else if tool_lower == "glab" || tool_lower == "gitlab" {
		"glab".to_string()
	} else {
		return Err(format!("Unsupported CLI login tool '{tool}'."));
	};

	#[cfg(target_os = "windows")]
	{
		let login_cmd = if tool_lower == "gh" || tool_lower == "github" {
			format!("\"{bin}\" auth login --web")
		} else {
			format!("\"{bin}\" auth login")
		};
		Command::new("cmd")
			.args(["/C", "start", "GitManager Account Sign-In", "cmd", "/K", &login_cmd])
			.spawn()
			.map_err(|e| format!("Could not open sign-in terminal for {tool_lower}: {e}"))?;
	}

	#[cfg(not(target_os = "windows"))]
	{
		let args: &[&str] = if tool_lower == "gh" || tool_lower == "github" {
			&["auth", "login", "--web"]
		} else {
			&["auth", "login"]
		};
		Command::new(&bin)
			.args(args)
			.spawn()
			.map_err(|e| format!("Could not launch {tool_lower} auth login: {e}"))?;
	}

	Ok(format!("Opened {tool_lower} CLI sign-in flow. Click Refresh once completed."))
}

/// Probes the OS-native encrypted credential manager.
pub fn probe_credential_store() -> CredentialStoreStatus {
	#[cfg(target_os = "windows")]
	{
		CredentialStoreStatus {
			backend_name: "Windows Credential Manager".to_string(),
			available: true,
			needs_install: false,
			install_hint: None,
			detail: "Tokens are encrypted in Windows Credential Vault (Win32 CredWriteW).".to_string(),
		}
	}

	#[cfg(target_os = "macos")]
	{
		let ok = Path::new("/usr/bin/security").is_file();
		CredentialStoreStatus {
			backend_name: "macOS Keychain".to_string(),
			available: ok,
			needs_install: false,
			install_hint: None,
			detail: if ok {
				"Tokens are encrypted in your macOS login Keychain.".to_string()
			} else {
				"macOS security CLI was not found.".to_string()
			},
		}
	}

	#[cfg(target_os = "linux")]
	{
		let has_secret_tool = command_exists("secret-tool");
		let has_daemon = command_exists("gnome-keyring-daemon")
			|| command_exists("kwalletd6")
			|| command_exists("kwalletd5")
			|| command_exists("keepassxc");
		let available = has_secret_tool && has_daemon;
		let install_hint = if !available {
			Some(linux_secret_service_install_hint())
		} else {
			None
		};
		CredentialStoreStatus {
			backend_name: "Linux Secret Service (libsecret)".to_string(),
			available,
			needs_install: !available,
			install_hint,
			detail: if available {
				"Tokens are encrypted via Freedesktop Secret Service.".to_string()
			} else {
				"No Secret Service credential manager (gnome-keyring / libsecret) was detected on Linux.".to_string()
			},
		}
	}
}

#[cfg(target_os = "linux")]
fn linux_secret_service_install_hint() -> String {
	if command_exists("apt-get") {
		"sudo apt-get install -y gnome-keyring libsecret-tools".to_string()
	} else if command_exists("dnf") {
		"sudo dnf install -y gnome-keyring libsecret".to_string()
	} else if command_exists("pacman") {
		"sudo pacman -S --noconfirm gnome-keyring libsecret".to_string()
	} else if command_exists("zypper") {
		"sudo zypper install -y gnome-keyring libsecret-tools".to_string()
	} else {
		"Install gnome-keyring and libsecret-tools using your distribution package manager."
			.to_string()
	}
}

/// Installs a Freedesktop Secret Service credential manager on Linux when missing.
pub fn install_linux_secret_service() -> Result<String, String> {
	#[cfg(not(target_os = "linux"))]
	{
		Ok("This OS already ships a native encrypted credential manager.".to_string())
	}

	#[cfg(target_os = "linux")]
	{
		let (prog, args): (&str, Vec<&str>) = if command_exists("apt-get") {
			("pkexec", vec!["apt-get", "install", "-y", "gnome-keyring", "libsecret-tools"])
		} else if command_exists("dnf") {
			("pkexec", vec!["dnf", "install", "-y", "gnome-keyring", "libsecret"])
		} else if command_exists("pacman") {
			("pkexec", vec!["pacman", "-S", "--noconfirm", "gnome-keyring", "libsecret"])
		} else if command_exists("zypper") {
			("pkexec", vec!["zypper", "install", "-y", "gnome-keyring", "libsecret-tools"])
		} else {
			return Err("Could not detect apt, dnf, pacman, or zypper to install Secret Service.".to_string());
		};

		let output = hidden_cmd(prog)
			.args(&args)
			.output()
			.map_err(|e| format!("Could not launch `{prog}` to install Secret Service: {e}"))?;
		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
			return Err(if stderr.is_empty() {
				format!("Secret Service install exited with {}.", output.status)
			} else {
				stderr
			});
		}
		Ok("Installed Freedesktop Secret Service (gnome-keyring + libsecret).".to_string())
	}
}

fn credential_target_name(provider: &str, host: &str) -> String {
	format!(
		"GitManager:{}:{}",
		provider.trim().to_ascii_lowercase(),
		host.trim().to_ascii_lowercase()
	)
}

/// Stores an access token encrypted inside the OS native credential store.
pub fn store_secret_token(
	provider: &str,
	host: &str,
	username: &str,
	token: &str,
) -> Result<(), String> {
	let token = token.trim();
	if token.is_empty() {
		return Err("Access token cannot be empty.".to_string());
	}
	let target = credential_target_name(provider, host);

	#[cfg(target_os = "windows")]
	{
		windows_cred_write(&target, username, token)?;
		return Ok(());
	}

	#[cfg(target_os = "macos")]
	{
		let out = hidden_cmd("/usr/bin/security")
			.args([
				"add-generic-password",
				"-U",
				"-a",
				username,
				"-s",
				&target,
				"-w",
				token,
			])
			.output()
			.map_err(|e| format!("Could not invoke macOS Keychain: {e}"))?;
		if !out.status.success() {
			let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
			return Err(format!("macOS Keychain rejected token: {stderr}"));
		}
		return Ok(());
	}

	#[cfg(target_os = "linux")]
	{
		if !command_exists("secret-tool") {
			return Err(
				"Linux Secret Service (`secret-tool` / `gnome-keyring`) is not installed. Install it first from Settings → Accounts.".to_string(),
			);
		}
		let label = format!("GitManager ({provider} @ {host})");
		let mut child = hidden_cmd("secret-tool")
			.args([
				"store",
				"--label",
				&label,
				"service",
				"gitmanager",
				"provider",
				provider,
				"host",
				host,
				"username",
				username,
			])
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.spawn()
			.map_err(|e| format!("Could not invoke secret-tool: {e}"))?;
		if let Some(mut stdin) = child.stdin.take() {
			stdin
				.write_all(token.as_bytes())
				.map_err(|e| format!("Could not write token to Secret Service: {e}"))?;
		}
		let out = child
			.wait_with_output()
			.map_err(|e| format!("Failed waiting for secret-tool: {e}"))?;
		if !out.status.success() {
			let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
			return Err(format!("Linux Secret Service failed to store token: {stderr}"));
		}
		let _ = target;
		return Ok(());
	}
}

/// Deletes an access token from the OS native credential store.
pub fn delete_secret_token(provider: &str, host: &str) -> Result<(), String> {
	let target = credential_target_name(provider, host);

	#[cfg(target_os = "windows")]
	{
		windows_cred_delete(&target);
		return Ok(());
	}

	#[cfg(target_os = "macos")]
	{
		let _ = hidden_cmd("/usr/bin/security")
			.args(["delete-generic-password", "-s", &target])
			.output();
		return Ok(());
	}

	#[cfg(target_os = "linux")]
	{
		if command_exists("secret-tool") {
			let _ = hidden_cmd("secret-tool")
				.args(["clear", "service", "gitmanager", "provider", provider, "host", host])
				.output();
		}
		let _ = target;
		return Ok(());
	}
}

/// Saves a token-authenticated provider account (Bitbucket, GitBucket, or token-mode GitLab):
/// encrypts the token in the OS credential store and records non-secret policy metadata.
pub fn connect_token_account(
	provider: &str,
	host: &str,
	username: &str,
	token: &str,
) -> Result<Vec<ProviderAccessPolicy>, String> {
	let provider_clean = provider.trim().to_ascii_lowercase();
	let host_clean = host.trim().to_string();
	let user_clean = username.trim().to_string();
	if provider_clean.is_empty() || host_clean.is_empty() || user_clean.is_empty() {
		return Err("Provider, host, and username are required.".to_string());
	}
	store_secret_token(&provider_clean, &host_clean, &user_clean, token)?;
	let policy = ProviderAccessPolicy {
		provider: provider_clean.clone(),
		host: host_clean.clone(),
		username: user_clean.clone(),
		auth_method: "os-credential-token".to_string(),
		has_stored_token: true,
		permissions: AccountAccessPermissions::default(),
	};
	let updated = upsert_access_policy(policy)?;
	let _ = crate::activity_log::record_activity(
		"account",
		"completed",
		provider_clean.clone(),
		None,
		format!("Connected {provider_clean} account ({user_clean})"),
		format!("Stored encrypted access token for {user_clean} @ {host_clean} in OS credential store."),
		None,
		None,
	);
	Ok(updated)
}

#[cfg(target_os = "windows")]
fn windows_cred_write(target: &str, username: &str, secret: &str) -> Result<(), String> {
	use std::ffi::c_void;

	const CRED_TYPE_GENERIC: u32 = 1;
	const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

	#[repr(C)]
	struct FileTime {
		low: u32,
		high: u32,
	}

	#[repr(C)]
	struct CredentialW {
		flags: u32,
		cred_type: u32,
		target_name: *mut u16,
		comment: *mut u16,
		last_written: FileTime,
		credential_blob_size: u32,
		credential_blob: *mut u8,
		persist: u32,
		attribute_count: u32,
		attributes: *mut c_void,
		target_alias: *mut u16,
		user_name: *mut u16,
	}

	#[link(name = "advapi32")]
	unsafe extern "system" {
		fn CredWriteW(credential: *mut CredentialW, flags: u32) -> i32;
	}

	let mut target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
	let mut user_w: Vec<u16> = username.encode_utf16().chain(std::iter::once(0)).collect();
	let mut secret_bytes: Vec<u8> = secret.as_bytes().to_vec();

	let mut cred = CredentialW {
		flags: 0,
		cred_type: CRED_TYPE_GENERIC,
		target_name: target_w.as_mut_ptr(),
		comment: std::ptr::null_mut(),
		last_written: FileTime { low: 0, high: 0 },
		credential_blob_size: secret_bytes.len() as u32,
		credential_blob: secret_bytes.as_mut_ptr(),
		persist: CRED_PERSIST_LOCAL_MACHINE,
		attribute_count: 0,
		attributes: std::ptr::null_mut(),
		target_alias: std::ptr::null_mut(),
		user_name: user_w.as_mut_ptr(),
	};

	let ok = unsafe { CredWriteW(&mut cred, 0) };
	// Zeroize in-memory secret bytes immediately after CredWriteW
	for byte in &mut secret_bytes {
		*byte = 0;
	}
	if ok == 0 {
		return Err("Windows Credential Manager (CredWriteW) rejected the credential.".to_string());
	}
	Ok(())
}

#[cfg(target_os = "windows")]
fn windows_cred_delete(target: &str) {
	const CRED_TYPE_GENERIC: u32 = 1;
	#[link(name = "advapi32")]
	unsafe extern "system" {
		fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
	}
	let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
	unsafe {
		let _ = CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0);
	}
}

fn run_output_timeout(
	program: &str,
	args: &[&str],
	envs: &[(&str, &str)],
	timeout_ms: u64,
) -> Result<(bool, String, String), String> {
	let mut cmd = hidden_cmd(program);
	cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
	for (k, v) in envs {
		cmd.env(k, v);
	}
	let mut child = cmd.spawn().map_err(|e| e.to_string())?;
	let start = std::time::Instant::now();
	let limit = std::time::Duration::from_millis(timeout_ms);
	loop {
		match child.try_wait() {
			Ok(Some(_)) => {
				let out = child.wait_with_output().map_err(|e| e.to_string())?;
				return Ok((
					out.status.success(),
					String::from_utf8_lossy(&out.stdout).trim().to_string(),
					String::from_utf8_lossy(&out.stderr).trim().to_string(),
				));
			}
			Ok(None) => {
				if start.elapsed() >= limit {
					let _ = child.kill();
					let _ = child.wait();
					return Err(format!("{program} timed out after {timeout_ms}ms"));
				}
				std::thread::sleep(std::time::Duration::from_millis(25));
			}
			Err(e) => return Err(e.to_string()),
		}
	}
}

fn run_capture(program: &str, args: &[&str]) -> Result<String, String> {
	let (ok, stdout, stderr) = run_output_timeout(program, args, &[], 3000)?;
	if !ok {
		return Err(stderr);
	}
	Ok(stdout)
}

#[cfg(target_os = "linux")]
fn command_exists(name: &str) -> bool {
	if let Some(path_var) = std::env::var_os("PATH") {
		for dir in std::env::split_paths(&path_var) {
			if dir.join(name).is_file() {
				return true;
			}
		}
	}
	false
}
