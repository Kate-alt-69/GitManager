#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gitmanager_ui::{main_view::{ActiveMainWindow, MainView}, mini::MiniSurface, mini_config::{MiniLaunchConfig, MiniSize}, server::{WorkspaceHandle, WorkspaceStore}};
use gpui_kit::component::{Root, Theme, ThemeMode};
use gpui_kit::{AppContext as _, *};
use std::ffi::OsString;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

#[cfg(target_os = "windows")]
fn find_main_window_bounds(width: u32, height: u32) -> Option<WindowBounds> {
    use std::ffi::c_void;

    #[repr(C)]
    struct NativeRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut c_void;
        fn GetWindowRect(window: *mut c_void, rect: *mut NativeRect) -> i32;
    }

    let title = "GitManager".encode_utf16().chain(std::iter::once(0)).collect::<Vec<_>>();
    let window = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if window.is_null() {
        return None;
    }

    let mut rect = NativeRect { left: 0, top: 0, right: 0, bottom: 0 };
    if unsafe { GetWindowRect(window, &mut rect) } == 0 {
        return None;
    }

    let parent_width = rect.right.saturating_sub(rect.left).max(0) as u32;
    let parent_height = rect.bottom.saturating_sub(rect.top).max(0) as u32;
    let x = rect.left.saturating_add(parent_width.saturating_sub(width) as i32 / 2);
    let y = rect.top.saturating_add(parent_height.saturating_sub(height) as i32 / 2);
    Some(WindowBounds::Windowed(Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px(width as f32), px(height as f32)),
    )))
}

#[cfg(not(target_os = "windows"))]
fn find_main_window_bounds(_: u32, _: u32) -> Option<WindowBounds> {
    None
}

fn start_supervision(args: &[OsString]) -> Result<(), String> {
    if crash_helper::is_supervised_child(args) {
        return Ok(());
    }

    let executable = std::env::current_exe()
        .map_err(|error| format!("Could not resolve GitManager's executable path: {error}"))?;
    match crash_helper::launch_supervisor(&executable, args) {
        Ok(true) => std::process::exit(0),
        Ok(false) if cfg!(debug_assertions) || crash_helper::supervisor_should_bypass() => Ok(()),
        Ok(false) => Err("GitManager's crash_helper sidecar is missing. Rebuild or reinstall the native application.".to_string()),
        Err(error) if cfg!(debug_assertions) => {
            eprintln!("GitManager supervisor is unavailable in this development run: {error}");
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn main() {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if let Err(error) = start_supervision(&args) {
        crash_helper::report_supervisor_launch_failure(&error);
        eprintln!("{error}");
        std::process::exit(2);
    }

    let mini_config = match MiniLaunchConfig::parse(&args) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("Invalid Mini launch configuration: {error}");
            eprintln!("Example: gitmanager.exe --mini --panel=properties --info=properties.open --target=path:D:\\Project_Customs\\example-folder --target-type=folder --fixed-size=589x240 --able-to-maximise=false --spawn-location=middle-of-main");
            std::process::exit(2);
        }
    };
    let mini_mode = mini_config.is_some();
    let force_init = args.iter().any(|arg| arg == "--init");
    // Instant local-disk preferences check (zero IPC blocking before opening a window!).
    // If data/ was wiped or preferences.json doesn't exist yet, open the frameless --init / Setup window immediately.
    let local_prefs = gitmanager_core::app_preferences::load_background_preferences().ok();
    let needs_first_run_setup = force_init
        || local_prefs
            .as_ref()
            .map(|prefs| !prefs.first_run_complete)
            .unwrap_or(true);
    let initial_theme_dark = local_prefs
        .as_ref()
        .map(|prefs| {
            if !prefs.first_run_complete {
                true
            } else {
                prefs.theme_mode != "light"
            }
        })
        .unwrap_or(true);
    let heartbeat_stop = Arc::new(AtomicBool::new(false));
    let thread_stop = heartbeat_stop.clone();
    let heartbeat_thread = std::thread::Builder::new()
        .name("gitmanager-ui-heartbeat".to_string())
        .spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                let _ = crash_helper::report_ui_heartbeat_from_env();
                std::thread::sleep(Duration::from_secs(3));
            }
        })
        .ok();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(
                if initial_theme_dark { ThemeMode::Dark } else { ThemeMode::Light },
                None,
                cx,
            );
            let workspace = cx.new(|_| WorkspaceStore::default());
            cx.set_global(WorkspaceHandle(workspace));
            cx.set_global(ActiveMainWindow::default());

            if mini_mode {
                let config = mini_config.expect("Mini mode requires a parsed launch configuration");
                let (width, height, fixed_size) = match config.size {
                    MiniSize::Fixed { width, height } => (width, height, true),
                    MiniSize::Resizable { width, height } => (width, height, false),
                };
                let requested_resizable = !fixed_size;
                // GPUI 0.13 exposes resizability but no independent maximize toggle.
                // Disabling maximize therefore also disables resizing when requested.
                let is_resizable = requested_resizable && config.able_to_maximise;
                if config.able_to_maximise == false && requested_resizable {
                    eprintln!("Mini: GPUI currently couples the maximize restriction to resizability; this window will be non-resizable.");
                }
                let window_bounds = match config.spawn_location {
                    gitmanager_ui::mini_config::MiniSpawnLocation::MiddleOfMain => {
                        find_main_window_bounds(width, height).unwrap_or_else(|| {
                            eprintln!("Mini: no GitManager Main window was found; using the active display center.");
                            WindowBounds::centered(None, size(px(width as f32), px(height as f32)), cx)
                        })
                    }
                    gitmanager_ui::mini_config::MiniSpawnLocation::CenterScreen => {
                        WindowBounds::centered(None, size(px(width as f32), px(height as f32)), cx)
                    }
                };
                let options = WindowOptions {
                    window_bounds: Some(window_bounds),
                    titlebar: Some(TitlebarOptions { title: Some("GitManager Mini".into()), ..Default::default() }),
                    window_min_size: if fixed_size { Some(size(px(width as f32), px(height as f32))) } else { Some(size(px(240.), px(160.))) },
                    is_resizable,
                    app_id: Some("gitmanager-mini".into()),
                    ..Default::default()
                };
                if config.panel == "action-notif" {
                    gitmanager_ui::action_notif_mini::open_action_notif_mini_window(config, cx);
                } else if config.panel == "git-gitignore-setting" {
                    gitmanager_ui::git_files_mini::open_gitignore_mini_window(config, cx);
                } else if config.panel == "git-submodules-setting" {
                    gitmanager_ui::git_files_mini::open_submodules_mini_window(config, cx);
                } else if config.panel == "action-run" {
                    gitmanager_ui::action_run_mini::open_action_run_mini_window(config, None, cx);
                } else if config.panel == "account-token" {
                    let provider_raw = match &config.target {
                        gitmanager_ui::mini_config::MiniTarget::Repository(r) => r.clone(),
                        gitmanager_ui::mini_config::MiniTarget::Path(p) => p.to_string_lossy().to_string(),
                    };
                    let (provider, default_host) = match provider_raw.to_ascii_lowercase().as_str() {
                        "gitbucket" => ("gitbucket".to_string(), "localhost:8080".to_string()),
                        "gitlab" => ("gitlab".to_string(), "gitlab.com".to_string()),
                        _ => ("bitbucket".to_string(), "bitbucket.org".to_string()),
                    };
                    let mut tok_opts = options;
                    tok_opts.is_resizable = false;
                    tok_opts.titlebar = Some(TitlebarOptions {
                        title: Some(format!("GitManager Mini · {provider} Access Token").into()),
                        ..Default::default()
                    });
                    gpui_kit::open_window(tok_opts, cx, move |window, cx| {
                        gitmanager_ui::icons::apply_native_window_icon();
                        let view = cx.new(|cx| {
                            gitmanager_ui::account_token_mini::AccountTokenMiniView::new(
                                provider,
                                default_host,
                                String::new(),
                                window,
                                cx,
                            )
                        });
                        cx.new(|cx| Root::new(view, window, cx))
                    })
                    .detach_and_log_err(cx);
                } else {
                let is_commit_tool = config.panel == "commit-tool"
                    || (config.panel == "commit"
                        && !matches!(
                            config.target_type,
                            Some(gitmanager_ui::mini_config::MiniTargetType::Commit(_))
                        ));
                if is_commit_tool {
                    let repo_path = match &config.target {
                        gitmanager_ui::mini_config::MiniTarget::Path(p) => p.to_string_lossy().to_string(),
                        gitmanager_ui::mini_config::MiniTarget::Repository(r) => r.clone(),
                    };
                    let repo_name = std::path::Path::new(&repo_path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Repository")
                        .to_string();
                    let branch = std::process::Command::new("git")
                        .current_dir(&repo_path)
                        .args(["rev-parse", "--abbrev-ref", "HEAD"])
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .filter(|b| !b.is_empty())
                        .unwrap_or_else(|| "HEAD".to_string());
                    let mut commit_opts = options;
                    commit_opts.titlebar = Some(TitlebarOptions {
                        title: Some(format!("GitManager Mini · Commit — {repo_name}").into()),
                        ..Default::default()
                    });
                    gpui_kit::open_window(commit_opts, cx, move |window, cx| {
                        gitmanager_ui::icons::apply_native_window_icon();
                        let view = cx.new(|cx| {
                            gitmanager_ui::commit_mini::CommitMiniView::new(
                                repo_name, repo_path, branch, window, cx,
                            )
                        });
                        cx.new(|cx| Root::new(view, window, cx))
                    })
                    .detach_and_log_err(cx);
                } else {
                    gpui_kit::open_window(options, cx, move |window, cx| {
                        gitmanager_ui::icons::apply_native_window_icon();
                        let view = cx.new(|cx| MiniSurface::new_configured(config, window, cx));
                        cx.new(|cx| Root::new(view, window, cx))
                    })
                    .detach_and_log_err(cx);
                }
                }
            } else if needs_first_run_setup {
                gitmanager_ui::setup_mini::open_setup_mini_window_with_mode(force_init, cx);
            } else {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
                    window_min_size: Some(size(px(960.), px(620.))),
                    titlebar: Some(TitlebarOptions { title: Some("GitManager".into()), ..Default::default() }),
                    app_id: Some("gitmanager-main".into()),
                    ..Default::default()
                };
                gpui_kit::open_window(options, cx, |window, cx| {
                    gitmanager_ui::icons::apply_native_window_icon();
                    let view = cx.new(|cx| MainView::new(window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                })
                .detach_and_log_err(cx);
            }
        });

    heartbeat_stop.store(true, Ordering::Release);
    if let Some(thread) = heartbeat_thread {
        let _ = thread.join();
    }
    crash_helper::report_ui_shutdown_from_env();
}
