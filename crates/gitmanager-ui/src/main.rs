use gitmanager_ui::{main_view::{ActiveMainWindow, MainView}, mini::MiniSurface, mini_config::{MiniLaunchConfig, MiniSize}, server::{GitManagerServer, WorkspaceHandle, WorkspaceStore}};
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
    let initial_theme_dark = GitManagerServer::load_workspace()
        .map(|snapshot| snapshot.preferences.theme_mode == "dark")
        .unwrap_or(false);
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
                gpui_kit::open_window(options, cx, move |window, cx| {
                    let view = cx.new(|cx| MiniSurface::new_configured(config, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                })
                .detach_and_log_err(cx);
            } else {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::centered(None, size(px(1280.), px(820.)), cx)),
                    window_min_size: Some(size(px(960.), px(620.))),
                    titlebar: Some(TitlebarOptions { title: Some("GitManager".into()), ..Default::default() }),
                    app_id: Some("gitmanager-main".into()),
                    ..Default::default()
                };
                gpui_kit::open_window(options, cx, |window, cx| {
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
