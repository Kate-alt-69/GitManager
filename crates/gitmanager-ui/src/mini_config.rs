use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiniTarget {
    Path(PathBuf),
    Repository(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiniTargetType {
    File,
    Folder,
    Commit(String),
    PullRequest(String),
    Action(String),
    Other { kind: String, value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniSize {
    Fixed { width: u32, height: u32 },
    Resizable { width: u32, height: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniSpawnLocation {
    MiddleOfMain,
    CenterScreen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiniLaunchConfig {
    pub panel: String,
    pub info: Option<String>,
    pub target: MiniTarget,
    pub target_type: Option<MiniTargetType>,
    pub size: MiniSize,
    pub able_to_maximise: bool,
    pub spawn_location: MiniSpawnLocation,
}

impl MiniLaunchConfig {
    pub fn parse(args: &[OsString]) -> Result<Option<Self>, String> {
        let values = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>();
        if !values.iter().any(|arg| arg == "--mini") {
            return Ok(None);
        }

        let mut panel = None;
        let mut info = None;
        let mut target = None;
        let mut target_type = None;
        let mut size = MiniSize::Fixed { width: 420, height: 540 };
        let mut able_to_maximise = true;
        let mut spawn_location = MiniSpawnLocation::MiddleOfMain;
        let mut saw_fixed_size = false;
        let mut saw_set_size = false;

        for arg in values.iter().filter(|arg| arg.starts_with("--")) {
            let Some((key, value)) = arg.split_once('=') else {
                continue;
            };
            match key {
                "--panel" => panel = Some(non_empty(value, "panel")?),
                "--info" => info = Some(non_empty(value, "info")?),
                "--target" => target = Some(parse_target(value)?),
                "--target-type" => target_type = Some(parse_target_type(value)?),
                "--fixed-size" => {
                    if saw_set_size { return Err("--fixed-size and --set-size cannot be used together".into()); }
                    saw_fixed_size = true;
                    let (width, height) = parse_size(value)?;
                    size = MiniSize::Fixed { width, height };
                }
                "--set-size" => {
                    if saw_fixed_size { return Err("--fixed-size and --set-size cannot be used together".into()); }
                    saw_set_size = true;
                    let (width, height) = parse_size(value)?;
                    size = MiniSize::Resizable { width, height };
                }
                "--able-to-maximise" => {
                    able_to_maximise = parse_bool(value, "able-to-maximise")?;
                }
                "--spawn-location" => {
                    spawn_location = match value {
                        "middle-of-main" => MiniSpawnLocation::MiddleOfMain,
                        "center-screen" => MiniSpawnLocation::CenterScreen,
                        other => return Err(format!("Unsupported Mini spawn location '{other}'. Supported: middle-of-main, center-screen.")),
                    };
                }
                _ => return Err(format!("Unknown Mini launch option '{key}'. Check docs/mini-launch.md for supported arguments.")),
            }
        }

        let panel = panel.ok_or_else(|| "Mini launch requires --panel=<panel-name>".to_string())?;
        let target = target.ok_or_else(|| "Mini launch requires --target=path:<path> or --target=repo:<owner/name>".to_string())?;
        if panel != "properties" && panel != "file" && panel != "commit-viewer-mini" && panel != "commit" && panel != "commit-tool" && panel != "account-token" && panel != "action-run" && panel != "git-gitignore-setting" && panel != "git-submodules-setting" && panel != "action-notif" {
            return Err(format!("Mini panel '{panel}' is not registered yet. Available panels: properties, file, commit-viewer-mini, commit-tool, account-token, action-run, git-gitignore-setting, git-submodules-setting, action-notif."));
        }
        if let Some(info_name) = &info {
            if info_name != "properties.open" {
                return Err(format!("Mini info provider '{info_name}' is not registered for the properties panel."));
            }
        }
        if panel == "file" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 780, height: 580 };
        } else if panel == "account-token" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Fixed { width: 480, height: 410 };
        } else if panel == "git-gitignore-setting" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 560, height: 520 };
        } else if panel == "git-submodules-setting" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 600, height: 520 };
        } else if panel == "action-notif" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 540, height: 430 };
        } else if panel == "action-run" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 560, height: 540 };
        } else if panel == "commit-tool" && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 860, height: 560 };
        } else if (panel == "commit-viewer-mini" || panel == "commit") && !saw_fixed_size && !saw_set_size {
            size = MiniSize::Resizable { width: 560, height: 440 };
        }
        if let (MiniTarget::Repository(_), Some(MiniTargetType::File | MiniTargetType::Folder)) = (&target, &target_type) {
            return Err("file/folder target types require a path: target, not a repository target.".into());
        }

        Ok(Some(Self { panel, info, target, target_type, size, able_to_maximise, spawn_location }))
    }
}

fn non_empty(value: &str, name: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() { Err(format!("--{name} cannot be empty")) } else { Ok(value.to_string()) }
}

fn parse_bool(value: &str, name: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("--{name} must be true or false")),
    }
}

fn parse_size(value: &str) -> Result<(u32, u32), String> {
    let (width, height) = value.split_once('x')
        .ok_or_else(|| format!("Invalid size '{value}'. Expected WIDTHxHEIGHT, for example 589x240."))?;
    let width = width.parse::<u32>().map_err(|_| format!("Invalid width in size '{value}'"))?;
    let height = height.parse::<u32>().map_err(|_| format!("Invalid height in size '{value}'"))?;
    if !(160..=8192).contains(&width) || !(120..=8192).contains(&height) {
        return Err("Mini dimensions must be between 160x120 and 8192x8192.".into());
    }
    Ok((width, height))
}

fn parse_target(value: &str) -> Result<MiniTarget, String> {
    if let Some(path) = value.strip_prefix("path:") {
        let path = non_empty(path, "target path")?;
        return Ok(MiniTarget::Path(PathBuf::from(path)));
    }
    if let Some(repository) = value.strip_prefix("repo:") {
        let repository = non_empty(repository, "target repository")?;
        if !repository.contains('/') || repository.starts_with('/') || repository.ends_with('/') {
            return Err("Repository targets must use owner/name format, e.g. repo:kate-alt-69/mycoolrepo.".into());
        }
        return Ok(MiniTarget::Repository(repository));
    }
    Err("--target must use a typed value: path:<filesystem-path> or repo:<owner/name>".into())
}

fn parse_target_type(value: &str) -> Result<MiniTargetType, String> {
    let (kind, raw_value) = value.split_once(':').unwrap_or((value, ""));
    let kind = kind.trim().to_ascii_lowercase();
    let raw_value = raw_value.trim();
    match kind.as_str() {
        "file" if raw_value.is_empty() => Ok(MiniTargetType::File),
        "folder" if raw_value.is_empty() => Ok(MiniTargetType::Folder),
        "commit" => {
            if raw_value.len() < 7 || !raw_value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("--target-type=commit:<sha> requires at least 7 hexadecimal SHA characters.".into());
            }
            Ok(MiniTargetType::Commit(raw_value.to_ascii_lowercase()))
        }
        "pr" | "pull-request" => {
            let number = raw_value.trim_start_matches('#');
            if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("--target-type=pr:<number> requires a numeric pull-request number.".into());
            }
            Ok(MiniTargetType::PullRequest(number.to_string()))
        }
        "action" | "workflow" => {
            if raw_value.is_empty() {
                return Err("--target-type=action:<workflow-file> requires a workflow file name (e.g. ci.yml).".into());
            }
            Ok(MiniTargetType::Action(raw_value.to_string()))
        }
        "" => Err("--target-type cannot be empty.".into()),
        _ => Ok(MiniTargetType::Other { kind, value: raw_value.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::{MiniLaunchConfig, MiniSize, MiniSpawnLocation, MiniTarget, MiniTargetType};
    use std::{ffi::OsString, path::PathBuf};

    fn parse(args: &[&str]) -> Result<Option<MiniLaunchConfig>, String> {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        MiniLaunchConfig::parse(&args)
    }

    #[test]
    fn parses_a_fixed_properties_path_target() {
        let config = parse(&[
            "--mini", "--panel=properties", "--info=properties.open",
            "--target=path:D:\\Project_Customs\\example-folder",
            "--target-type=folder", "--fixed-size=589x240",
            "--able-to-maximise=false", "--spawn-location=middle-of-main",
        ]).unwrap().unwrap();
        assert_eq!(config.target, MiniTarget::Path(PathBuf::from("D:\\Project_Customs\\example-folder")));
        assert_eq!(config.target_type, Some(MiniTargetType::Folder));
        assert_eq!(config.size, MiniSize::Fixed { width: 589, height: 240 });
        assert!(!config.able_to_maximise);
        assert_eq!(config.spawn_location, MiniSpawnLocation::MiddleOfMain);
    }

    #[test]
    fn parses_repository_commit_targets_without_claiming_a_panel_exists() {
        let config = parse(&[
            "--mini", "--panel=properties", "--target=repo:kate-alt-69/mycoolrepo",
            "--target-type=commit:deadbee",
        ]).unwrap().unwrap();
        assert_eq!(config.target, MiniTarget::Repository("kate-alt-69/mycoolrepo".into()));
        assert_eq!(config.target_type, Some(MiniTargetType::Commit("deadbee".into())));
    }

    #[test]
    fn rejects_conflicting_size_modes_and_invalid_values() {
        assert!(parse(&["--mini", "--panel=properties", "--target=path:C:\\repo", "--fixed-size=589x240", "--set-size=589x240"]).is_err());
        assert!(parse(&["--mini", "--panel=properties", "--target=path:C:\\repo", "--able-to-maximise=yes"]).is_err());
    }

    #[test]
    fn parses_future_pull_request_target_type() {
        let config = parse(&[
            "--mini", "--panel=properties", "--target=repo:kate-alt-69/mycoolrepo",
            "--target-type=pr:#10",
        ]).unwrap().unwrap();
        assert_eq!(config.target_type, Some(MiniTargetType::PullRequest("10".into())));
    }
}
