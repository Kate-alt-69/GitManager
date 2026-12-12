use git2::{Direction, FetchOptions, Repository, StatusOptions};
use serde::{Deserialize, Serialize};
use std::path::Path;
use crate::process_utils::hidden_command;
use crate::repository_index::load_persisted_repository_index;
use gitmanager_core::notification_center::AppNotification;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoUpdateNotification {
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: String,
    pub branch: String,
    pub local_oid: String,
    pub remote_oid: String,
    pub commits_behind: usize,
    pub commits_ahead: usize,
    pub working_tree_clean: bool,
    pub prompt_message: String, // "Hay you have <X-REPO_NAME> update do you want to update it?"
}

fn repository_worktree_is_clean(repo: &Repository) -> Result<bool, String> {
    let mut status_options = StatusOptions::new();
    status_options.include_untracked(true).recurse_untracked_dirs(true);
    repo.statuses(Some(&mut status_options))
        .map(|statuses| statuses.is_empty())
        .map_err(|error| format!("Could not inspect repository status: {error}"))
}

pub fn check_single_repo_for_remote_update(repo_path: &Path) -> Option<RepoUpdateNotification> {
    let key = repo_path.to_string_lossy().to_string();
    crash_helper::with_repository_operation_lock(&key, || {
        check_single_repo_for_remote_update_locked(repo_path)
    })
}

fn check_single_repo_for_remote_update_locked(repo_path: &Path) -> Option<RepoUpdateNotification> {
    let repo = Repository::open(repo_path).ok()?;
    let head = repo.head().ok()?;
    if !head.is_branch() {
        return None;
    }

    let branch_name = head.shorthand()?.to_string();
    let local_oid = head.target()?;

    let repo_name = repo_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "Repository".to_string());

    // First try fast `git ls-remote origin refs/heads/<branch>` or `libgit2` remote connection
    let mut remote = repo.find_remote("origin").ok()?;
    let mut remote_oid_opt = None;

    if remote.connect(Direction::Fetch).is_ok() {
        if let Ok(list) = remote.list() {
            let target_ref = format!("refs/heads/{}", branch_name);
            for head_item in list {
                if head_item.name() == target_ref {
                    remote_oid_opt = Some(head_item.oid());
                    break;
                }
            }
        }
        let _ = remote.disconnect();
    }

    let remote_oid = remote_oid_opt?;
    if remote_oid == local_oid {
        return None;
    }

    // Fetch latest objects into refs/remotes/origin/<branch> so we can compute exact ahead/behind count
    let mut fetch_opts = FetchOptions::new();
    let refspec = format!("refs/heads/{0}:refs/remotes/origin/{0}", branch_name);
    let _ = remote.fetch(&[&refspec], Some(&mut fetch_opts), None);

    let (commits_ahead, commits_behind) = match repo.graph_ahead_behind(local_oid, remote_oid) {
        Ok((ahead, behind)) => {
            if behind == 0 {
                return None;
            }
            (ahead, behind)
        }
        // Unknown ancestry is never eligible for automatic updates.
        Err(_) => (usize::MAX, 1),
    };

    let working_tree_clean = repository_worktree_is_clean(&repo).unwrap_or(false);

    let canonical = std::fs::canonicalize(repo_path)
        .unwrap_or_else(|_| repo_path.to_path_buf())
        .to_string_lossy()
        .to_string();

    let ahead_summary = if commits_ahead == usize::MAX {
        "local history comparison unavailable".to_string()
    } else {
        format!("{commits_ahead} local commit(s) ahead")
    };
    let worktree_summary = if working_tree_clean {
        "working tree clean"
    } else {
        "local changes are present"
    };
    let prompt_message = format!(
        "{repo_name} has {commits_behind} new commit(s) on {branch_name} ({ahead_summary}; {worktree_summary}). Review before pulling."
    );

    Some(RepoUpdateNotification {
        repo_id: format!("local::{}", canonical),
        repo_name,
        repo_path: canonical,
        branch: branch_name,
        local_oid: local_oid.to_string(),
        remote_oid: remote_oid.to_string(),
        commits_behind,
        commits_ahead,
        working_tree_clean,
        prompt_message,
    })
}

/// Checks the service-owned repository index for upstream updates.
/// This path deliberately never walks scan roots; repository discovery belongs
/// to gitmanager.server and is refreshed independently of the UI.
pub fn check_all_repos_for_updates(_root_paths: Vec<String>) -> Vec<RepoUpdateNotification> {
    let repositories = match load_persisted_repository_index() {
        Ok(Some(index)) => index.repositories,
        Ok(None) | Err(_) => return Vec::new(),
    };

    let mut updates = Vec::new();
    for repo in repositories.into_iter().filter(|repository| repository.has_remote) {
        if let Some(notification) = check_single_repo_for_remote_update(Path::new(&repo.path)) {
            updates.push(notification);
        }
    }
    updates
}

/// Pulls / fast-forwards the specified local repository from `origin/<branch>` when the user clicks "Update Now".
pub fn apply_repository_update(repo_path: &Path) -> Result<String, String> {
    let key = repo_path.to_string_lossy().to_string();
    crash_helper::with_repository_operation_lock(&key, || {
        apply_repository_update_locked(repo_path)
    })
}

fn apply_repository_update_locked(repo_path: &Path) -> Result<String, String> {
    let repo = Repository::open(repo_path).map_err(|error| error.to_string())?;
    let head = repo.head().map_err(|error| error.to_string())?;
    if !head.is_branch() {
        return Err("Detached HEAD cannot be automatically updated.".to_string());
    }
    if !repository_worktree_is_clean(&repo)? {
        return Err("GitManager did not update this repository because it has uncommitted or untracked files. Commit or stash them first.".to_string());
    }

    // Prefer Git's explicit fast-forward-only pull. It must never create a merge commit.
    let output = hidden_command("git")
        .arg("-C")
        .arg(repo_path)
        .arg("pull")
        .arg("--ff-only")
        .output();

    if let Ok(out) = output {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok(if stdout.is_empty() {
                "Repository updated to latest remote commit.".to_string()
            } else {
                stdout
            });
        }
    }

    // Fallback using libgit2 fast-forward merge
    let repo = Repository::open(repo_path).map_err(|e| e.to_string())?;
    let head = repo.head().map_err(|e| e.to_string())?;
    let branch_name = head
        .shorthand()
        .ok_or_else(|| "Detached HEAD cannot be fast-forwarded".to_string())?
        .to_string();

    let mut remote = repo.find_remote("origin").map_err(|e| e.to_string())?;
    let mut fetch_opts = FetchOptions::new();
    let refspec = format!("refs/heads/{0}:refs/remotes/origin/{0}", branch_name);
    remote
        .fetch(&[&refspec], Some(&mut fetch_opts), None)
        .map_err(|e| format!("Fetch failed: {}", e))?;

    let fetch_head_ref = format!("refs/remotes/origin/{}", branch_name);
    let fetch_commit_oid = repo
        .refname_to_id(&fetch_head_ref)
        .map_err(|e| format!("Could not resolve {}: {}", fetch_head_ref, e))?;
    let fetch_commit = repo.find_object(fetch_commit_oid, None).map_err(|e| e.to_string())?;
    let local_oid = repo.head().map_err(|error| error.to_string())?
        .target().ok_or_else(|| "Current branch has no commit.".to_string())?;
    let (ahead, behind) = repo.graph_ahead_behind(local_oid, fetch_commit_oid)
        .map_err(|error| format!("Could not verify fast-forward ancestry: {error}"))?;
    if ahead > 0 {
        return Err("GitManager refused to update because the local branch contains commits that are not on origin.".to_string());
    }
    if behind == 0 {
        return Ok("Repository is already up to date.".to_string());
    }

    repo.checkout_tree(&fetch_commit, None)
        .map_err(|e| format!("Checkout conflict during update: {}", e))?;

    let mut head_ref = repo.head().map_err(|e| e.to_string())?;
    head_ref
        .set_target(fetch_commit_oid, "GitManager background server fast-forward update")
        .map_err(|e| e.to_string())?;

    Ok(format!(
        "Updated {} ({}) to {}",
        repo_path.display(),
        branch_name,
        &fetch_commit_oid.to_string()[..7]
    ))
}

#[allow(dead_code)]
fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

#[cfg(target_os = "macos")]
fn escape_applescript_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', " ")
        .replace('\n', " ")
}

/// Deliver the same persisted notification record used by the in-app panel.
pub fn send_os_desktop_notification(notification: &AppNotification) {
    let title = &notification.title;
    let body = &notification.body;

    #[cfg(target_os = "windows")]
    {
        // Embed only hex data in the PowerShell source. User-controlled text is
        // decoded at runtime and never parsed as PowerShell syntax.
        let title_hex = hex_encode(title.as_bytes());
        let body_hex = hex_encode(body.as_bytes());
        let ps_script = format!(
            "$titleHex = '{title_hex}'; \
             $bodyHex = '{body_hex}'; \
             $titleBytes = for ($i = 0; $i -lt $titleHex.Length; $i += 2) {{ [Convert]::ToByte($titleHex.Substring($i, 2), 16) }}; \
             $bodyBytes = for ($i = 0; $i -lt $bodyHex.Length; $i += 2) {{ [Convert]::ToByte($bodyHex.Substring($i, 2), 16) }}; \
             $titleText = [Text.Encoding]::UTF8.GetString([byte[]]$titleBytes); \
             $bodyText = [Text.Encoding]::UTF8.GetString([byte[]]$bodyBytes); \
             [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
             $template = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $textNodes = $template.GetElementsByTagName('text'); \
             $textNodes.Item(0).AppendChild($template.CreateTextNode($titleText)) > $null; \
             $textNodes.Item(1).AppendChild($template.CreateTextNode($bodyText)) > $null; \
             $toast = [Windows.UI.Notifications.ToastNotification]::new($template); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('GitManager').Show($toast);"
        );
        let _ = hidden_command("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps_script])
            .spawn();
    }

    #[cfg(target_os = "linux")]
    {
        let _ = hidden_command("notify-send")
            .args(["--app-name=GitManager", "--urgency=normal", "--expire-time=10000", title, body])
            .spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let apple_script = format!(
            "display notification \"{}\" with title \"{}\"",
            escape_applescript_string(body),
            escape_applescript_string(title),
        );
        let _ = hidden_command("osascript").args(["-e", &apple_script]).spawn();
    }
}

#[cfg(test)]
mod os_notification_tests {
    use super::hex_encode;

    #[test]
    fn notification_text_is_encoded_as_data_before_entering_powershell() {
        let text = "Hello 'world'; $env:PATH unicode 雪";
        let encoded = hex_encode(text.as_bytes());
        assert!(!encoded.contains('$'));
        assert!(!encoded.contains('\''));
        assert_eq!(encoded.len(), text.as_bytes().len() * 2);
        assert!(encoded.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}
