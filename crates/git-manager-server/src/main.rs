// Dedicated background service executable. Supports Windows SCM and the
// per-user crash_helper supervisor. The normal UI launch explicitly selects
// the persistent IPC mode and supplies its process/build identity.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

struct ConnectTarget {
    process_id: u32,
    build_sha: String,
    application_path: PathBuf,
}

fn parse_connect_target(value: &str) -> Result<ConnectTarget, String> {
    let mut parts = value.splitn(3, '-');
    let process_id = parts.next()
        .ok_or_else(|| "The server connect target is missing its process ID.".to_string())?
        .parse::<u32>()
        .map_err(|_| "The server connect target contains an invalid process ID.".to_string())?;
    let build_sha = parts.next()
        .ok_or_else(|| "The server connect target is missing its build SHA.".to_string())?
        .to_string();
    let application_path = parts.next()
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| "The server connect target is missing the main binary path.".to_string())?;

    Ok(ConnectTarget {
        process_id,
        build_sha,
        application_path: PathBuf::from(application_path),
    })
}

fn validate_ipc_arguments(arguments: &[std::ffi::OsString]) -> Result<(), String> {
    let ipc_enabled = arguments.iter().any(|argument| argument == "--ipc");
    let connect_value = arguments.iter().find_map(|argument| {
        argument.to_str()?.strip_prefix("-connect=").map(str::to_string)
    });

    let Some(connect_value) = connect_value else {
        return Ok(());
    };
    if !ipc_enabled {
        return Err("A -connect target requires --ipc.".to_string());
    }

    let target = parse_connect_target(&connect_value)?;
    crash_helper::validate_service_client_identity(
        target.process_id,
        &target.build_sha,
        &target.application_path,
    )
}

fn main() {
    let arguments = std::env::args_os().skip(1).collect::<Vec<_>>();
    if arguments.iter().any(|argument| argument == "--install-user-service") {
        let executable = match std::env::current_exe() {
            Ok(path) => path,
            Err(error) => {
                eprintln!("gitmanager.server: could not resolve executable path: {error}");
                std::process::exit(2);
            }
        };
        if let Err(error) = gitmanager_server::service_registration::install_user_service(&executable) {
            eprintln!("gitmanager.server: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arguments.iter().any(|argument| argument == "--uninstall-user-service") {
        if let Err(error) = gitmanager_server::service_registration::uninstall_user_service() {
            eprintln!("gitmanager.server: {error}");
            std::process::exit(1);
        }
        return;
    }
    if gitmanager_server::try_run_as_windows_service() {
        return;
    }

    if let Err(error) = validate_ipc_arguments(&arguments) {
        eprintln!("gitmanager.server: {error}");
        std::process::exit(2);
    }

    gitmanager_server::run();
}

#[cfg(test)]
mod tests {
    use super::parse_connect_target;
    use std::path::Path;

    #[test]
    fn connect_target_preserves_hyphens_in_the_binary_path() {
        let target = parse_connect_target(
            "4812-0123456789abcdef0123456789abcdef01234567-C:/Program Files/Git-Manager/gitmanager.exe"
        ).expect("parse server connect target");
        assert_eq!(target.process_id, 4812);
        assert_eq!(target.build_sha, "0123456789abcdef0123456789abcdef01234567");
        assert_eq!(
            target.application_path,
            Path::new("C:/Program Files/Git-Manager/gitmanager.exe")
        );
    }

    #[test]
    fn connect_target_rejects_missing_fields() {
        assert!(parse_connect_target("4812-only-pid").is_err());
        assert!(parse_connect_target("not-a-pid-sha-path").is_err());
    }
}
