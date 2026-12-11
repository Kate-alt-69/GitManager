use gitmanager_ui::{main_view::MainView, mini::MiniSurface, mini_config::{MiniLaunchConfig, MiniSize}, server::{WorkspaceHandle, WorkspaceStore}};
use gpui_kit::component::Root;
use gpui_kit::{AppContext as _, *};
use std::ffi::OsString;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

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
            eprintln!("Example: gitmanager-ui.exe --mini --panel=properties --info=properties.open --target=path:D:\\Project_Customs\\example-folder --target-type=folder --fixed-size=589x240 --able-to-maximise=false --spawn-location=middle-of-main");
            std::process::exit(2);
        }
    };
    let mini_mode = mini_config.is_some();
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
            let workspace = cx.new(|_| WorkspaceStore::default());
            cx.set_global(WorkspaceHandle(workspace));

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
                if matches!(config.spawn_location, gitmanager_ui::mini_config::MiniSpawnLocation::MiddleOfMain) {
                    eprintln!("Mini: middle-of-main requested. Standalone launches currently use the active display center until a parent-window handle is supplied.");
                }
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::centered(None, size(px(width as f32), px(height as f32)), cx)),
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
