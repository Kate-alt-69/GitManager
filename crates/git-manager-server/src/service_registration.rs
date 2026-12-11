//! Per-user login registration for the standalone GitManager background server.
//!
//! Registration never requires administrator/root privileges. The service is
//! installed for the current account only and uses the platform's native login
//! manager: Task Scheduler, systemd --user, or a macOS LaunchAgent.

use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::PathBuf;
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
use std::process::Command;

#[cfg(windows)]
const WINDOWS_TASK_NAME: &str = "GitManager Core Server";
#[cfg(target_os = "linux")]
const LINUX_UNIT_NAME: &str = "gitmanager-server.service";
#[cfg(target_os = "macos")]
const MACOS_LABEL: &str = "com.kastrick.gitmanager.server";

pub fn install_user_service(executable: &Path) -> Result<(), String> {
    let executable = executable.canonicalize()
        .map_err(|error| format!("Could not resolve gitmanager.server: {error}"))?;
    if !executable.is_file() {
        return Err(format!("The GitManager server binary is missing: {}", executable.display()));
    }

    #[cfg(windows)]
    return install_windows_task(&executable);
    #[cfg(target_os = "linux")]
    return install_linux_user_unit(&executable);
    #[cfg(target_os = "macos")]
    return install_macos_launch_agent(&executable);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = executable;
        Err("Automatic background-server startup is not supported on this operating system.".to_string())
    }
}

pub fn uninstall_user_service() -> Result<(), String> {
    #[cfg(windows)]
    {
        let _ = Command::new("schtasks.exe")
            .args(["/End", "/TN", WINDOWS_TASK_NAME])
            .output();
        let output = Command::new("schtasks.exe")
            .args(["/Delete", "/TN", WINDOWS_TASK_NAME, "/F"])
            .output()
            .map_err(|error| format!("Could not run Task Scheduler: {error}"))?;
        if output.status.success() || String::from_utf8_lossy(&output.stderr).contains("cannot find") {
            return Ok(());
        }
        return Err(command_error("Task Scheduler", &output));
    }
    #[cfg(target_os = "linux")]
    {
        let path = linux_unit_path()?;
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", LINUX_UNIT_NAME])
            .output();
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|error| format!("Could not remove {}: {error}", path.display()))?;
        }
        let reload = Command::new("systemctl").args(["--user", "daemon-reload"]).output()
            .map_err(|error| format!("Could not run systemctl --user daemon-reload: {error}"))?;
        if !reload.status.success() {
            return Err(command_error("systemctl --user daemon-reload", &reload));
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let path = macos_agent_path()?;
        let uid = current_uid()?;
        let domain = format!("gui/{uid}/{MACOS_LABEL}");
        let _ = Command::new("launchctl").args(["bootout", &domain]).output();
        let _ = Command::new("launchctl").args(["disable", &format!("gui/{uid}/{MACOS_LABEL}")]).output();
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|error| format!("Could not remove {}: {error}", path.display()))?;
        }
        return Ok(());
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    Err("Automatic background-server startup is not supported on this operating system.".to_string())
}

#[cfg(windows)]
fn install_windows_task(executable: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let command = format!("\"{}\"", executable.display());
    let output = Command::new("schtasks.exe")
        .args(["/Create", "/TN", WINDOWS_TASK_NAME, "/TR", &command, "/SC", "ONLOGON", "/RL", "LIMITED", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("Could not register the GitManager login task: {error}"))?;
    if !output.status.success() {
        return Err(command_error("Task Scheduler", &output));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn linux_unit_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "Could not resolve the current user's home directory.".to_string())?;
    Ok(home.join(".config").join("systemd").join("user").join(LINUX_UNIT_NAME))
}

#[cfg(target_os = "linux")]
fn install_linux_user_unit(executable: &Path) -> Result<(), String> {
    let path = linux_unit_path()?;
    let parent = path.parent().ok_or_else(|| "The systemd user-unit path has no parent directory.".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create the systemd user-unit directory: {error}"))?;
    let unit = format!(
        "[Unit]\nDescription=GitManager background server\nAfter=default.target\n\n[Service]\nType=simple\nExecStart={}\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=default.target\n",
        systemd_quote(executable),
    );
    std::fs::write(&path, unit)
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    let reload = Command::new("systemctl").args(["--user", "daemon-reload"]).output()
        .map_err(|error| format!("Could not run systemctl --user: {error}"))?;
    if !reload.status.success() {
        return Err(command_error("systemctl --user daemon-reload", &reload));
    }
    let enable = Command::new("systemctl").args(["--user", "enable", LINUX_UNIT_NAME]).output()
        .map_err(|error| format!("Could not enable the GitManager user service: {error}"))?;
    if !enable.status.success() {
        return Err(command_error("systemctl --user enable", &enable));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn systemd_quote(path: &Path) -> String {
    format!("\"{}\"", path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(target_os = "macos")]
fn macos_agent_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "Could not resolve the current user's home directory.".to_string())?;
    Ok(home.join("Library").join("LaunchAgents").join(format!("{MACOS_LABEL}.plist")))
}

#[cfg(target_os = "macos")]
fn current_uid() -> Result<String, String> {
    let output = Command::new("id").arg("-u").output()
        .map_err(|error| format!("Could not determine the current user ID: {error}"))?;
    if !output.status.success() {
        return Err(command_error("id -u", &output));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_string())
        .map_err(|error| format!("The current user ID was not valid UTF-8: {error}"))
}

#[cfg(target_os = "macos")]
fn install_macos_launch_agent(executable: &Path) -> Result<(), String> {
    let path = macos_agent_path()?;
    let parent = path.parent().ok_or_else(|| "The LaunchAgent path has no parent directory.".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create the LaunchAgents directory: {error}"))?;
    let plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key><string>{}</string>\n  <key>ProgramArguments</key><array><string>{}</string></array>\n  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><true/>\n  <key>ProcessType</key><string>Background</string>\n</dict>\n</plist>\n",
        MACOS_LABEL,
        xml_escape(&executable.to_string_lossy()),
    );
    std::fs::write(&path, plist)
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    let uid = current_uid()?;
    let target = format!("gui/{uid}/{MACOS_LABEL}");
    let enable = Command::new("launchctl").args(["enable", &target]).output()
        .map_err(|error| format!("Could not enable the GitManager LaunchAgent: {error}"))?;
    if !enable.status.success() {
        return Err(command_error("launchctl enable", &enable));
    }
    // Bootstrap on the next login. The server already runs for this session
    // under the app's supervisor, so starting a second instance here is wrong.
    Ok(())
}

#[cfg(target_os = "macos")]
fn xml_escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('"', "&quot;").replace('\'', "&apos;")
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn command_error(label: &str, output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    if detail.is_empty() {
        format!("{label} exited with status {}.", output.status)
    } else {
        format!("{label} failed: {detail}")
    }
}
