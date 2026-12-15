//! Shared SVG icon assets, multi-provider classification, CI status indicators,
//! hollow GitManager gear-ring loading spinner, path normalization, and safe
//! external URL opening for GitManager's GPUI surfaces.

use gitmanager_core::models::GitRepositoryInfo;
use gpui_kit::component::{h_flex, StyledExt as _};
use gpui_kit::{Styled as _, *};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const SVG_REPO_DEFAULT: &str = include_str!("../assets/icons/repo-default.svg");
const SVG_PROVIDER_GITHUB: &str = include_str!("../assets/icons/provider-github.svg");
const SVG_PROVIDER_GITLAB: &str = include_str!("../assets/icons/provider-gitlab.svg");
const SVG_PROVIDER_BITBUCKET: &str = include_str!("../assets/icons/provider-bitbucket.svg");
const SVG_PROVIDER_REMOTE: &str = include_str!("../assets/icons/provider-git-remote.svg");
const SVG_PROVIDER_LOCAL: &str = include_str!("../assets/icons/provider-local-computer.svg");
const SVG_LOADING_RING: &str = include_str!("../assets/icons/loading-ring.svg");
const SVG_DOTS_VERTICAL: &str = include_str!("../assets/icons/dots-vertical.svg");
const SVG_FOLDER: &str = include_str!("../assets/icons/folder.svg");
const SVG_FILE: &str = include_str!("../assets/icons/file.svg");
const SVG_NAV_REPOS: &str = include_str!("../assets/icons/nav-repos.svg");
const SVG_NAV_ACTIVITY: &str = include_str!("../assets/icons/nav-activity.svg");
const SVG_NAV_ACCOUNTS: &str = include_str!("../assets/icons/nav-accounts.svg");
const SVG_NAV_SETTINGS: &str = include_str!("../assets/icons/nav-settings.svg");
const SVG_NAV_ABOUT: &str = include_str!("../assets/icons/nav-about.svg");

/// Strips Windows extended-length UNC prefixes (`\\?\` / `\\?\UNC\`) for clean UI display.
pub fn display_path(raw: &str) -> String {
	if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
		return format!(r"\\{unc}");
	}
	if let Some(stripped) = raw.strip_prefix(r"\\?\") {
		return stripped.to_string();
	}
	raw.to_string()
}

/// Sidebar navigation icon variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavIcon {
	Repositories,
	Activity,
	Accounts,
	Settings,
	About,
}

impl NavIcon {
	fn svg_source(self) -> &'static str {
		match self {
			Self::Repositories => SVG_NAV_REPOS,
			Self::Activity => SVG_NAV_ACTIVITY,
			Self::Accounts => SVG_NAV_ACCOUNTS,
			Self::Settings => SVG_NAV_SETTINGS,
			Self::About => SVG_NAV_ABOUT,
		}
	}
}

/// Normalized hosting provider for a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoProvider {
	GitHub,
	GitLab,
	Bitbucket,
	GenericRemote,
	Local,
}

impl RepoProvider {
	/// Resolves the repository's hosting provider from `primary_provider`,
	/// remote URL, and `has_remote`.
	pub fn from_repo(repo: &GitRepositoryInfo) -> Self {
		if !repo.has_remote {
			return Self::Local;
		}
		let provider = repo.primary_provider.trim().to_ascii_lowercase();
		let remote_url = repo
			.primary_remote_url
			.as_deref()
			.or(repo.web_url.as_deref())
			.unwrap_or("")
			.to_ascii_lowercase();

		if provider.contains("github") || remote_url.contains("github.com") {
			Self::GitHub
		} else if provider.contains("gitlab") || remote_url.contains("gitlab") {
			Self::GitLab
		} else if provider.contains("bitbucket") || remote_url.contains("bitbucket") {
			Self::Bitbucket
		} else if provider == "local" && remote_url.is_empty() {
			Self::Local
		} else {
			Self::GenericRemote
		}
	}

	pub fn label(self) -> &'static str {
		match self {
			Self::GitHub => "GitHub",
			Self::GitLab => "GitLab",
			Self::Bitbucket => "Bitbucket",
			Self::GenericRemote => "Remote",
			Self::Local => "Local",
		}
	}

	fn svg_source(self) -> &'static str {
		match self {
			Self::GitHub => SVG_PROVIDER_GITHUB,
			Self::GitLab => SVG_PROVIDER_GITLAB,
			Self::Bitbucket => SVG_PROVIDER_BITBUCKET,
			Self::GenericRemote => SVG_PROVIDER_REMOTE,
			Self::Local => SVG_PROVIDER_LOCAL,
		}
	}
}

/// Visual CI state rendered as a textless `CI <bubble>` indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiState {
	Done,
	Pending,
	Failed,
}

impl CiState {
	pub fn dot_color(self, dark: bool) -> Hsla {
		match (self, dark) {
			(Self::Done, true) => rgb(0x2ea043).into(),
			(Self::Done, false) => rgb(0x1a7f37).into(),
			(Self::Pending, true) => rgb(0xd29922).into(),
			(Self::Pending, false) => rgb(0x9a6700).into(),
			(Self::Failed, true) => rgb(0xe5534b).into(),
			(Self::Failed, false) => rgb(0xcf222e).into(),
		}
	}

	pub fn ring_color(self, dark: bool) -> Hsla {
		match (self, dark) {
			(Self::Done, true) => rgba(0x2ea04340).into(),
			(Self::Done, false) => rgba(0x1a7f3738).into(),
			(Self::Pending, true) => rgba(0xd2992266).into(),
			(Self::Pending, false) => rgba(0x9a670055).into(),
			(Self::Failed, true) => rgba(0xe5534b40).into(),
			(Self::Failed, false) => rgba(0xcf222e38).into(),
		}
	}
}

fn tinted_svg_image(svg: &str, hex_color: &str, size_px: f32) -> Img {
	let rendered = svg.replace("currentColor", hex_color);
	img(Arc::new(Image::from_bytes(
		ImageFormat::Svg,
		rendered.into_bytes(),
	)))
	.w(px(size_px))
	.h(px(size_px))
}

/// Renders a crisp sidebar navigation icon tinted for active/inactive state.
pub fn render_nav_icon(icon: NavIcon, active: bool, dark: bool) -> Img {
	let hex = match (active, dark) {
		(true, _) => "#f05032",
		(false, true) => "#9aa3b2",
		(false, false) => "#525b6a",
	};
	tinted_svg_image(icon.svg_source(), hex, 15.0)
}

/// Renders the repository icon (default vector repository icon tinted to the active theme).
pub fn render_repo_icon(dark: bool) -> Img {
	let hex = if dark { "#9aa3b2" } else { "#525b6a" };
	tinted_svg_image(SVG_REPO_DEFAULT, hex, 15.0)
}

/// Renders the provider icon (GitHub, GitLab, Bitbucket, Generic Remote, or Local Computer).
pub fn render_provider_icon(provider: RepoProvider, dark: bool) -> Img {
	let hex = if dark { "#7c8594" } else { "#647082" };
	tinted_svg_image(provider.svg_source(), hex, 15.0)
}

/// Renders a crisp folder icon for the File Manager.
pub fn render_folder_icon(dark: bool) -> Img {
	let hex = if dark { "#e0a96d" } else { "#b07228" };
	tinted_svg_image(SVG_FOLDER, hex, 15.0)
}

/// Renders a crisp file icon for the File Manager.
pub fn render_file_icon(dark: bool) -> Img {
	let hex = if dark { "#8b949e" } else { "#57606a" };
	tinted_svg_image(SVG_FILE, hex, 15.0)
}

/// Renders vertical 3-dots (`⋮`, top-to-bottom) for file row action menus.
pub fn render_dots_vertical_icon(dark: bool) -> Img {
	let hex = if dark { "#9aa3b2" } else { "#525b6a" };
	tinted_svg_image(SVG_DOTS_VERTICAL, hex, 14.0)
}

fn cached_loading_ring_svg_path() -> SharedString {
	static PATH: OnceLock<SharedString> = OnceLock::new();
	PATH.get_or_init(|| {
		let dir = std::env::temp_dir().join("gitmanager-icons-v2");
		let _ = std::fs::create_dir_all(&dir);
		let file = dir.join("loading-ring.svg");
		let _ = std::fs::write(&file, SVG_LOADING_RING);
		SharedString::from(file.to_string_lossy().into_owned())
	})
	.clone()
}

/// Renders GitManager's hollow 8-tooth gear ring loading spinner (no center emblem)
/// using native GPUI rotation animation with a mechanical step-glide feel.
pub fn render_ring_spinner(id: impl Into<ElementId>, size_px: f32, dark: bool, label: Option<&str>) -> Div {
	let ring_color: Hsla = if dark {
		rgb(0xd4dae3).into()
	} else {
		rgb(0x3a414d).into()
	};
	let inner_track: Hsla = if dark {
		rgba(0xf0503238).into()
	} else {
		rgba(0xf0503230).into()
	};
	let label_color: Hsla = if dark {
		rgb(0x9aa3b2).into()
	} else {
		rgb(0x525b6a).into()
	};
	let svg_path = cached_loading_ring_svg_path();
	let inner_size = (size_px * 0.56).max(10.0);

	let spinner = div()
		.relative()
		.w(px(size_px))
		.h(px(size_px))
		.flex()
		.items_center()
		.justify_center()
		.child(
			div()
				.w(px(inner_size))
				.h(px(inner_size))
				.rounded_full()
				.border_1()
				.border_color(inner_track),
		)
		.child(
			div()
				.absolute()
				.inset_0()
				.flex()
				.items_center()
				.justify_center()
				.child(
					svg()
						.external_path(svg_path)
						.w(px(size_px))
						.h(px(size_px))
						.text_color(ring_color)
						.with_animation(
							id,
							Animation::new(Duration::from_millis(1650))
								.repeat()
								.with_easing(|t| {
									// Smooth mechanical gear cadence: accelerates smoothly then settles gently per half-turn.
									let s = (t * std::f32::consts::PI * 2.0).sin() * 0.06;
									(t + s).clamp(0.0, 1.0)
								}),
							|this, delta| this.with_transformation(Transformation::rotate(percentage(delta))),
						),
				),
		);

	let mut row = h_flex().items_center().gap_2p5().child(spinner);
	if let Some(text) = label {
		row = row.child(div().text_xs().text_color(label_color).child(text.to_string()));
	}
	row
}

/// Renders the textless `CI <bubble>` indicator (Green = Done, Yellow = Pending, Red = Failed).
pub fn render_ci_bubble(state: CiState, dark: bool) -> Div {
	let dot_size = if state == CiState::Pending { 6.0 } else { 8.0 };
	let text_color: Hsla = if dark {
		rgb(0x9aa3b2).into()
	} else {
		rgb(0x525b6a).into()
	};

	let mut bubble = div()
		.w(px(14.))
		.h(px(14.))
		.rounded_full()
		.flex()
		.items_center()
		.justify_center()
		.border_2()
		.border_color(state.ring_color(dark));

	if state == CiState::Pending {
		bubble = bubble.border_color(state.dot_color(dark));
	}

	bubble = bubble.child(
		div()
			.w(px(dot_size))
			.h(px(dot_size))
			.rounded_full()
			.bg(state.dot_color(dark)),
	);

	div()
		.flex()
		.flex_row()
		.items_center()
		.gap_1p5()
		.px_1p5()
		.py_0p5()
		.rounded_sm()
		.child(
			div()
				.text_xs()
				.font_semibold()
				.text_color(text_color)
				.child("CI"),
		)
		.child(bubble)
}

/// Computes the direct CI results URL for a remote repository (GitHub Actions,
/// GitLab Pipelines, Bitbucket Pipelines), or `None` for local-only repos.
pub fn ci_results_url(repo: &GitRepositoryInfo) -> Option<String> {
	let provider = RepoProvider::from_repo(repo);
	if provider == RepoProvider::Local {
		return None;
	}
	let base = repo
		.web_url
		.as_deref()
		.filter(|url| !url.trim().is_empty())
		.map(|url| url.trim_end_matches('/').to_string())
		.or_else(|| normalize_remote_to_https(repo.primary_remote_url.as_deref()?))?;

	let suffix = match provider {
		RepoProvider::GitHub => "/actions",
		RepoProvider::GitLab => "/-/pipelines",
		RepoProvider::Bitbucket => "/pipelines",
		RepoProvider::GenericRemote => "",
		RepoProvider::Local => return None,
	};
	Some(format!("{base}{suffix}"))
}

fn normalize_remote_to_https(remote: &str) -> Option<String> {
	let trimmed = remote.trim().trim_end_matches(".git").trim_end_matches('/');
	if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
		return Some(trimmed.to_string());
	}
	if let Some(rest) = trimmed.strip_prefix("git@") {
		let (host, path) = rest.split_once(':')?;
		return Some(format!("https://{host}/{path}"));
	}
	None
}

/// Safely opens an `http://` or `https://` URL in the system default browser.
pub fn open_external_url(url: &str) -> Result<(), String> {
	if !url.starts_with("https://") && !url.starts_with("http://") {
		return Err("Only http:// and https:// URLs can be opened externally.".to_string());
	}
	#[cfg(target_os = "windows")]
	{
		std::process::Command::new("cmd")
			.args(["/C", "start", "", url])
			.spawn()
			.map_err(|error| format!("Could not open browser: {error}"))?;
		Ok(())
	}
	#[cfg(target_os = "macos")]
	{
		std::process::Command::new("open")
			.arg(url)
			.spawn()
			.map_err(|error| format!("Could not open browser: {error}"))?;
		Ok(())
	}
	#[cfg(all(unix, not(target_os = "macos")))]
	{
		std::process::Command::new("xdg-open")
			.arg(url)
			.spawn()
			.map_err(|error| format!("Could not open browser: {error}"))?;
		Ok(())
	}
}

const BELL_SVG_DARK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#c9d1d9" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2a3.5 3.5 0 0 0-3.5 3.5v2.3c0 .7-.25 1.38-.7 1.9L3 10.6h10l-.8-.9a2.85 2.85 0 0 1-.7-1.9V5.5A3.5 3.5 0 0 0 8 2Z"/><path d="M6.4 12.6a1.75 1.75 0 0 0 3.2 0"/></svg>"##;
const BELL_SVG_LIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#24292f" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2a3.5 3.5 0 0 0-3.5 3.5v2.3c0 .7-.25 1.38-.7 1.9L3 10.6h10l-.8-.9a2.85 2.85 0 0 1-.7-1.9V5.5A3.5 3.5 0 0 0 8 2Z"/><path d="M6.4 12.6a1.75 1.75 0 0 0 3.2 0"/></svg>"##;

/// Renders the top-right notification bell icon (15x15).
pub fn render_bell_icon(dark: bool) -> Div {
	static DARK_BELL: OnceLock<Arc<Image>> = OnceLock::new();
	static LIGHT_BELL: OnceLock<Arc<Image>> = OnceLock::new();
	let image = if dark {
		DARK_BELL.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, BELL_SVG_DARK.to_vec()))).clone()
	} else {
		LIGHT_BELL.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, BELL_SVG_LIGHT.to_vec()))).clone()
	};
	div()
		.w(px(15.))
		.h(px(15.))
		.flex()
		.items_center()
		.justify_center()
		.flex_shrink_0()
		.child(img(image).w(px(15.)).h(px(15.)))
}

/// Applies the embedded `icon.ico` (Win32 resource ID 1) to all top-level windows
/// belonging to the current process via `WM_SETICON` so both the Windows taskbar
/// and window titlebar display GitManager's native icon instead of the default box.
#[cfg(target_os = "windows")]
pub fn apply_native_window_icon() {
	use std::ffi::c_void;

	const IMAGE_ICON: u32 = 1;
	const LR_DEFAULTCOLOR: u32 = 0x0000_0000;
	const LR_SHARED: u32 = 0x0000_8000;
	const WM_SETICON: u32 = 0x0080;
	const ICON_SMALL: usize = 0;
	const ICON_BIG: usize = 1;

	#[repr(C)]
	struct EnumPayload {
		pid: u32,
		small_icon: *mut c_void,
		big_icon: *mut c_void,
	}

	#[link(name = "kernel32")]
	unsafe extern "system" {
		fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
		fn GetCurrentProcessId() -> u32;
	}

	#[link(name = "user32")]
	unsafe extern "system" {
		fn LoadImageW(
			hinst: *mut c_void,
			name: *const u16,
			r#type: u32,
			cx: i32,
			cy: i32,
			fu_load: u32,
		) -> *mut c_void;
		fn EnumWindows(
			cb: unsafe extern "system" fn(*mut c_void, isize) -> i32,
			lparam: isize,
		) -> i32;
		fn GetWindowThreadProcessId(hwnd: *mut c_void, process_id: *mut u32) -> u32;
		fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
	}

	unsafe extern "system" fn enum_cb(hwnd: *mut c_void, lparam: isize) -> i32 {
		let payload = unsafe { &*(lparam as *const EnumPayload) };
		let mut win_pid: u32 = 0;
		unsafe {
			GetWindowThreadProcessId(hwnd, &mut win_pid);
		}
		if win_pid == payload.pid {
			unsafe {
				if !payload.small_icon.is_null() {
					SendMessageW(hwnd, WM_SETICON, ICON_SMALL, payload.small_icon as isize);
				}
				if !payload.big_icon.is_null() {
					SendMessageW(hwnd, WM_SETICON, ICON_BIG, payload.big_icon as isize);
				}
			}
		}
		1
	}

	unsafe {
		let hinst = GetModuleHandleW(std::ptr::null());
		if hinst.is_null() {
			return;
		}
		let res_id = 1usize as *const u16;
		let small_icon = LoadImageW(hinst, res_id, IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR | LR_SHARED);
		let big_icon = LoadImageW(hinst, res_id, IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR | LR_SHARED);
		if small_icon.is_null() && big_icon.is_null() {
			return;
		}
		let payload = EnumPayload {
			pid: GetCurrentProcessId(),
			small_icon,
			big_icon,
		};
		EnumWindows(enum_cb, (&payload as *const EnumPayload) as isize);
	}
}

#[cfg(not(target_os = "windows"))]
pub fn apply_native_window_icon() {}

const BRAND_LOGO_PNG: &[u8] = include_bytes!("../../../src-tauri/icons/128x128.png");

/// Renders the embedded GitManager brand logo at `size_px`.
pub fn render_brand_logo(size_px: f32) -> Div {
	static LOGO: OnceLock<Arc<Image>> = OnceLock::new();
	let image = LOGO
		.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, BRAND_LOGO_PNG.to_vec())))
		.clone();
	div()
		.w(px(size_px))
		.h(px(size_px))
		.flex()
		.items_center()
		.justify_center()
		.flex_shrink_0()
		.child(img(image).w(px(size_px)).h(px(size_px)))
}
