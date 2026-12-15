//! Dedicated background service executable for GitManager.
//!
//! Supports Windows SCM, the per-user `crash_helper` supervisor, persistent
//! authenticated IPC mode (`--ipc -connect=...`), and one-shot `--repo="<spec>"`
//! queries against the unified `repo` IPC lane.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::path::PathBuf;

struct ConnectTarget {
	process_id: u32,
	build_sha: String,
	application_path: PathBuf,
}

fn parse_connect_target(value: &str) -> Result<ConnectTarget, String> {
	let mut parts = value.splitn(3, '-');
	let process_id = parts
		.next()
		.ok_or_else(|| "The server connect target is missing its process ID.".to_string())?
		.parse::<u32>()
		.map_err(|_| "The server connect target contains an invalid process ID.".to_string())?;
	let build_sha = parts
		.next()
		.ok_or_else(|| "The server connect target is missing its build SHA.".to_string())?
		.to_string();
	let application_path = parts
		.next()
		.filter(|path| !path.trim().is_empty())
		.ok_or_else(|| "The server connect target is missing the main binary path.".to_string())?;

	Ok(ConnectTarget {
		process_id,
		build_sha,
		application_path: PathBuf::from(application_path),
	})
}

fn validate_ipc_arguments(arguments: &[OsString]) -> Result<(), String> {
	let ipc_enabled = arguments.iter().any(|argument| argument == "--ipc");
	let connect_value = arguments.iter().find_map(|argument| {
		argument
			.to_str()?
			.strip_prefix("-connect=")
			.map(str::to_string)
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

/// Extracts a `--repo=<spec>` or `--repo <spec>` argument if provided.
fn extract_repo_query_spec(arguments: &[OsString]) -> Result<Option<String>, String> {
	let mut index = 0usize;
	while index < arguments.len() {
		let Some(arg) = arguments[index].to_str() else {
			index += 1;
			continue;
		};
		if let Some(value) = arg.strip_prefix("--repo=") {
			return Ok(Some(value.to_string()));
		}
		if arg == "--repo" {
			let next = arguments
				.get(index + 1)
				.and_then(|value| value.to_str())
				.ok_or_else(|| "Missing repository spec value after --repo.".to_string())?;
			return Ok(Some(next.to_string()));
		}
		index += 1;
	}
	Ok(None)
}

/// Executes a one-shot `--repo="<spec>"` query.
///
/// When `--ipc` is passed, requires the live authenticated `gitmanager.server`
/// IPC lane. Otherwise tries the live IPC lane first and falls back to direct
/// local execution so CLI testing works even when the daemon is stopped.
fn run_repo_query_cli(spec: &str, force_ipc: bool) -> Result<String, String> {
	let query = gitmanager_core::repo_ipc::RepoIpcQuery::parse_spec(spec)?;
	let payload = serde_json::to_value(&query)
		.map_err(|error| format!("Could not encode repository IPC query: {error}"))?;

	let response_value = match crash_helper::service_query_repo(payload) {
		Ok(value) => value,
		Err(ipc_error) if force_ipc => return Err(ipc_error),
		Err(_) => {
			// Task core.exe as the operational engine when present, falling back in-process.
			let core_req = serde_json::json!({ "action": "repo_query", "spec": spec });
			match gitmanager_server::core_driver::execute_core_task(&core_req) {
				Ok(value) => value,
				Err(_) => {
					let local_response = gitmanager_core::repo_ipc::execute_repo_ipc_query(&query)?;
					serde_json::to_value(local_response)
						.map_err(|error| format!("Could not serialize repository IPC response: {error}"))?
				}
			}
		}
	};

	serde_json::to_string_pretty(&response_value)
		.map_err(|error| format!("Could not format repository IPC JSON output: {error}"))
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
		if let Err(error) =
			gitmanager_server::service_registration::install_user_service(&executable)
		{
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

	match extract_repo_query_spec(&arguments) {
		Ok(Some(spec)) => {
			let force_ipc = arguments.iter().any(|argument| argument == "--ipc");
			match run_repo_query_cli(&spec, force_ipc) {
				Ok(json) => {
					println!("{json}");
					return;
				}
				Err(error) => {
					eprintln!("gitmanager.server: {error}");
					std::process::exit(1);
				}
			}
		}
		Ok(None) => {}
		Err(error) => {
			eprintln!("gitmanager.server: {error}");
			std::process::exit(2);
		}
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
	use super::{extract_repo_query_spec, parse_connect_target};
	use std::ffi::OsString;
	use std::path::Path;

	#[test]
	fn connect_target_preserves_hyphens_in_the_binary_path() {
		let target = parse_connect_target(
			"4812-0123456789abcdef0123456789abcdef01234567-C:/Program Files/Git-Manager/gitmanager.exe",
		)
		.expect("parse server connect target");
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

	#[test]
	fn extracts_repo_query_spec_from_equals_and_split_forms() {
		let equals = vec![OsString::from(
			"--repo=user_name:kate-alt-69,repo_name:GitManager,get:true(all)",
		)];
		assert_eq!(
			extract_repo_query_spec(&equals).expect("parse equals form"),
			Some("user_name:kate-alt-69,repo_name:GitManager,get:true(all)".to_string())
		);

		let split = vec![
			OsString::from("--repo"),
			OsString::from("repo_path:/tmp/demo,get:(overview,git_settings)"),
		];
		assert_eq!(
			extract_repo_query_spec(&split).expect("parse split form"),
			Some("repo_path:/tmp/demo,get:(overview,git_settings)".to_string())
		);
	}
}
