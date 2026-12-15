//! Periodic, service-owned GitHub pull-request monitoring.
//!
//! The monitor uses the user's GitHub CLI authentication and never stores access
//! tokens. It persists a bounded snapshot and change history for a future UI.

use gitmanager_core::{account_store, storage};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const MAX_REPOSITORIES_PER_CYCLE: usize = 20;
const GH_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PULL_REQUESTS_PER_REPOSITORY: usize = 50;
const MAX_EVENTS: usize = 250;
const MAX_RESPONSE_BYTES: usize = 6 * 1024 * 1024;
const SNAPSHOT_RELATIVE_PATH: &str = "monitoring/github-pull-requests.json";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct MonitorSnapshot {
    schema_version: u32,
    checked_at_unix_ms: u64,
    repositories: Vec<MonitoredRepository>,
    events: Vec<PullRequestEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct MonitoredRepository {
    full_name: String,
    checked_at_unix_ms: u64,
    last_error: Option<String>,
    pull_requests: Vec<MonitoredPullRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct MonitoredPullRequest {
    number: u64,
    title: String,
    state: String,
    draft: bool,
    author: String,
    head_branch: String,
    base_branch: String,
    url: String,
    created_at: String,
    updated_at: String,
    merged_at: Option<String>,
    mergeable: Option<bool>,
    comments: u64,
    review_comments: u64,
    requested_reviewers: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PullRequestEvent {
    kind: String,
    repository: String,
    number: u64,
    title: String,
    url: String,
    occurred_at: String,
}

#[derive(Debug, Default)]
struct RefreshSummary {
    repositories_checked: usize,
    pull_requests_seen: usize,
    changes_detected: usize,
    repositories_failed: usize,
}

pub fn refresh() -> Result<String, String> {
    let accounts = account_store::load_accounts()?;
    let github_accounts = accounts
        .iter()
        .filter(|account| account.metadata.provider.eq_ignore_ascii_case("github"))
        .collect::<Vec<_>>();
    if github_accounts.is_empty() {
        return Ok("Pull-request monitor skipped: no connected GitHub account is cached.".to_string());
    }

    let identity = run_gh_api("user")?;
    let authenticated_login = identity
        .get("login")
        .and_then(Value::as_str)
        .ok_or_else(|| "GitHub CLI did not report its authenticated account.".to_string())?;

    let mut repositories = BTreeSet::new();
    for account in github_accounts {
        if !account.metadata.account_login.eq_ignore_ascii_case(authenticated_login) {
            continue;
        }
        for repository in &account.repositories {
            for remote in &repository.remotes {
                if !remote.provider.eq_ignore_ascii_case("github")
                    || !remote.host.eq_ignore_ascii_case("github.com")
                {
                    continue;
                }
                let (Some(owner), Some(name)) = (remote.owner.as_deref(), remote.repo_slug.as_deref()) else {
                    continue;
                };
                let full_name = format!("{owner}/{name}");
                if valid_repository_name(&full_name) {
                    repositories.insert(full_name);
                }
            }
        }
    }

    if repositories.is_empty() {
        return Ok(format!(
            "Pull-request monitor skipped: GitHub CLI is authenticated as @{authenticated_login}, but no matching GitHub.com repositories are cached."
        ));
    }

    let mut previous = load_snapshot()?;
    let initial_snapshot = previous.checked_at_unix_ms == 0;
    let previous_repositories = previous
        .repositories
        .iter()
        .map(|repository| (repository.full_name.clone(), repository.clone()))
        .collect::<HashMap<_, _>>();
    let mut repositories = repositories.into_iter().collect::<Vec<_>>();
    repositories.sort_by_key(|full_name| {
        previous_repositories
            .get(full_name)
            .map(|repository| repository.checked_at_unix_ms)
            .unwrap_or(0)
    });

    let now = unix_time_ms();
    let mut next_repositories = Vec::new();
    let mut new_events = Vec::new();
    let mut summary = RefreshSummary::default();

    for full_name in repositories.into_iter().take(MAX_REPOSITORIES_PER_CYCLE) {
        let previous_repository = previous_repositories.get(&full_name);
        match fetch_repository_pull_requests(&full_name) {
            Ok(pull_requests) => {
                summary.repositories_checked += 1;
                summary.pull_requests_seen += pull_requests.len();
                if !initial_snapshot {
                    if let Some(previous_repository) = previous_repository {
                        for pull_request in &pull_requests {
                            if let Some(kind) = classify_change(
                                previous_repository.pull_requests.iter().find(|old| old.number == pull_request.number),
                                pull_request,
                            ) {
                                let _ = gitmanager_core::activity_log::record_activity(
                                    "pull_request",
                                    kind,
                                    &full_name,
                                    None,
                                    format!("PR #{}: {}", pull_request.number, pull_request.title),
                                    format!("Pull request {} on {}", kind, full_name),
                                    Some(format!(
                                        "Repository: {}\nPR: #{}\nState: {}\nTitle: {}\nURL: {}\nUpdated: {}",
                                        full_name,
                                        pull_request.number,
                                        kind,
                                        pull_request.title,
                                        pull_request.url,
                                        pull_request.updated_at
                                    )),
                                    Some(pull_request.url.clone()),
                                );
                                new_events.push(PullRequestEvent {
                                    kind: kind.to_string(),
                                    repository: full_name.clone(),
                                    number: pull_request.number,
                                    title: pull_request.title.clone(),
                                    url: pull_request.url.clone(),
                                    occurred_at: pull_request.updated_at.clone(),
                                });
                            }
                        }
                    }
                }

                next_repositories.push(MonitoredRepository {
                    full_name,
                    checked_at_unix_ms: now,
                    last_error: None,
                    pull_requests,
                });
            }
            Err(error) => {
                summary.repositories_failed += 1;
                eprintln!("GitManager pull-request monitor: {full_name}: {error}");
                let mut failed = previous_repository.cloned().unwrap_or_else(|| MonitoredRepository {
                    full_name: full_name.clone(),
                    ..MonitoredRepository::default()
                });
                failed.last_error = Some(error);
                next_repositories.push(failed);
            }
        }
    }

    summary.changes_detected = new_events.len();
    previous.events.extend(new_events);
    previous.events.sort_by(|left, right| right.occurred_at.cmp(&left.occurred_at));
    previous.events.truncate(MAX_EVENTS);
    previous.schema_version = SNAPSHOT_SCHEMA_VERSION;
    previous.checked_at_unix_ms = now;
    previous.repositories = next_repositories;
    save_snapshot(&previous)?;

    Ok(format!(
        "GitHub pull-request monitor checked {} repositories, saw {} pull requests, detected {} changes, and had {} repository errors.",
        summary.repositories_checked,
        summary.pull_requests_seen,
        summary.changes_detected,
        summary.repositories_failed
    ))
}

fn fetch_repository_pull_requests(full_name: &str) -> Result<Vec<MonitoredPullRequest>, String> {
    let endpoint = format!(
        "repos/{full_name}/pulls?state=all&sort=updated&direction=desc&per_page={MAX_PULL_REQUESTS_PER_REPOSITORY}"
    );
    let response = run_gh_api(&endpoint)?;
    let values = response
        .as_array()
        .ok_or_else(|| format!("GitHub returned an invalid pull-request list for {full_name}."))?;

    values
        .iter()
        .map(parse_pull_request)
        .collect::<Result<Vec<_>, _>>()
}

fn parse_pull_request(value: &Value) -> Result<MonitoredPullRequest, String> {
    let string_field = |key: &str| {
        value.get(key).and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("GitHub pull-request response is missing {key}."))
    };
    let number = value.get("number").and_then(Value::as_u64)
        .ok_or_else(|| "GitHub pull-request response has an invalid number.".to_string())?;
    let author = value.get("user").and_then(|user| user.get("login"))
        .and_then(Value::as_str).unwrap_or("unknown").to_string();
    let head_branch = value.get("head").and_then(|head| head.get("ref"))
        .and_then(Value::as_str).unwrap_or("").to_string();
    let base_branch = value.get("base").and_then(|base| base.get("ref"))
        .and_then(Value::as_str).unwrap_or("").to_string();
    let requested_reviewers = value.get("requested_reviewers")
        .and_then(Value::as_array).map(Vec::len).unwrap_or(0);

    Ok(MonitoredPullRequest {
        number,
        title: string_field("title")?,
        state: string_field("state")?,
        draft: value.get("draft").and_then(Value::as_bool).unwrap_or(false),
        author,
        head_branch,
        base_branch,
        url: string_field("html_url")?,
        created_at: string_field("created_at")?,
        updated_at: string_field("updated_at")?,
        merged_at: value.get("merged_at").and_then(Value::as_str).map(str::to_string),
        mergeable: value.get("mergeable").and_then(Value::as_bool),
        comments: value.get("comments").and_then(Value::as_u64).unwrap_or(0),
        review_comments: value.get("review_comments").and_then(Value::as_u64).unwrap_or(0),
        requested_reviewers,
    })
}

fn classify_change(
    previous: Option<&MonitoredPullRequest>,
    current: &MonitoredPullRequest,
) -> Option<&'static str> {
    let Some(previous) = previous else {
        return Some("opened");
    };
    if previous.merged_at.is_none() && current.merged_at.is_some() {
        return Some("merged");
    }
    if previous.state != current.state {
        return Some(if current.state == "open" { "reopened" } else { "closed" });
    }
    if previous.updated_at != current.updated_at {
        return Some("updated");
    }
    None
}

fn valid_repository_name(value: &str) -> bool {
    let mut parts = value.split('/');
    let Some(owner) = parts.next() else { return false };
    let Some(repository) = parts.next() else { return false };
    parts.next().is_none()
        && !owner.is_empty()
        && !repository.is_empty()
        && [owner, repository].iter().all(|part| {
            *part != "."
                && *part != ".."
                && part.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                })
        })
}

fn run_gh_api(endpoint: &str) -> Result<Value, String> {
    let mut command = Command::new("gh");
    command
        .args(["api", endpoint])
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "GitHub CLI is unavailable; install gh and authenticate with gh auth login.".to_string()
        } else {
            format!("Could not start GitHub CLI: {error}")
        }
    })?;
    let mut stdout = child.stdout.take().ok_or_else(|| "GitHub CLI stdout was unavailable.".to_string())?;
    let mut stderr = child.stderr.take().ok_or_else(|| "GitHub CLI stderr was unavailable.".to_string())?;
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).map(|_| bytes)
    });

    let deadline = Instant::now() + GH_COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!(
                    "GitHub CLI request timed out after {} seconds.",
                    GH_COMMAND_TIMEOUT.as_secs()
                ));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(format!("Could not monitor GitHub CLI request: {error}"));
            }
        }
    };

    let stdout = stdout_reader.join()
        .map_err(|_| "GitHub CLI stdout reader failed.".to_string())?
        .map_err(|error| format!("Could not read GitHub CLI response: {error}"))?;
    let stderr = stderr_reader.join()
        .map_err(|_| "GitHub CLI stderr reader failed.".to_string())?
        .map_err(|error| format!("Could not read GitHub CLI error output: {error}"))?;

    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if detail.is_empty() {
            format!("GitHub CLI request failed with {status}.")
        } else {
            format!("GitHub CLI request failed: {detail}")
        });
    }
    if stdout.len() > MAX_RESPONSE_BYTES {
        return Err("GitHub API response exceeded the monitor's 6 MiB safety limit.".to_string());
    }
    serde_json::from_slice(&stdout)
        .map_err(|error| format!("GitHub CLI returned invalid JSON: {error}"))
}

fn snapshot_path() -> Result<std::path::PathBuf, String> {
    Ok(storage::data_dir()?.join(SNAPSHOT_RELATIVE_PATH))
}

fn load_snapshot() -> Result<MonitorSnapshot, String> {
    let path = snapshot_path()?;
    match fs::read(&path) {
        Ok(bytes) => {
            if bytes.len() > MAX_RESPONSE_BYTES {
                return Err("Saved GitHub pull-request monitor snapshot exceeds 6 MiB.".to_string());
            }
            let snapshot: MonitorSnapshot = serde_json::from_slice(&bytes)
                .map_err(|error| format!("Saved GitHub pull-request monitor snapshot is invalid: {error}"))?;
            if snapshot.schema_version != SNAPSHOT_SCHEMA_VERSION {
                return Err(format!(
                    "Saved GitHub pull-request monitor schema {} is unsupported.",
                    snapshot.schema_version
                ));
            }
            Ok(snapshot)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(MonitorSnapshot::default()),
        Err(error) => Err(format!("Could not read GitHub pull-request monitor snapshot: {error}")),
    }
}

fn save_snapshot(snapshot: &MonitorSnapshot) -> Result<(), String> {
    let path = snapshot_path()?;
    let parent = path.parent()
        .ok_or_else(|| "GitHub pull-request monitor path has no parent directory.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create GitHub pull-request monitor directory: {error}"))?;

    let bytes = serde_json::to_vec(snapshot)
        .map_err(|error| format!("Could not encode GitHub pull-request monitor snapshot: {error}"))?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("GitHub pull-request monitor snapshot exceeds 6 MiB.".to_string());
    }

    let temporary = parent.join(format!("github-pull-requests.{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| format!("Could not create GitHub pull-request monitor snapshot: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("Could not restrict GitHub pull-request monitor snapshot permissions: {error}"))?;
    }
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| format!("Could not write GitHub pull-request monitor snapshot: {error}"))?;
    drop(file);

    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(&path)
            .map_err(|error| format!("Could not replace GitHub pull-request monitor snapshot: {error}"))?;
    }
    fs::rename(&temporary, &path)
        .map_err(|error| format!("Could not publish GitHub pull-request monitor snapshot: {error}"))
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull_request(state: &str, updated_at: &str, merged_at: Option<&str>) -> MonitoredPullRequest {
        MonitoredPullRequest {
            number: 7,
            title: "Monitor tests".to_string(),
            state: state.to_string(),
            draft: false,
            author: "octocat".to_string(),
            head_branch: "feature".to_string(),
            base_branch: "main".to_string(),
            url: "https://github.com/octo/repo/pull/7".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: updated_at.to_string(),
            merged_at: merged_at.map(str::to_string),
            mergeable: Some(true),
            comments: 0,
            review_comments: 0,
            requested_reviewers: 0,
        }
    }

    #[test]
    fn classifies_pull_request_lifecycle_changes() {
        let open = pull_request("open", "2026-01-01T00:00:00Z", None);
        assert_eq!(
            classify_change(Some(&open), &pull_request("closed", "2026-01-02T00:00:00Z", Some("2026-01-02T00:00:00Z"))),
            Some("merged")
        );
        assert_eq!(
            classify_change(Some(&open), &pull_request("closed", "2026-01-02T00:00:00Z", None)),
            Some("closed")
        );
        let closed = pull_request("closed", "2026-01-02T00:00:00Z", None);
        assert_eq!(
            classify_change(Some(&closed), &pull_request("open", "2026-01-03T00:00:00Z", None)),
            Some("reopened")
        );
        assert_eq!(
            classify_change(Some(&open), &pull_request("open", "2026-01-04T00:00:00Z", None)),
            Some("updated")
        );
        assert_eq!(classify_change(None, &open), Some("opened"));
        assert_eq!(classify_change(Some(&open), &open), None);
    }

    #[test]
    fn parses_pull_request_metadata_without_credentials() {
        let value = serde_json::json!({
            "number": 42,
            "title": "Add monitoring",
            "state": "open",
            "draft": true,
            "user": {"login": "octocat"},
            "head": {"ref": "feature/monitor"},
            "base": {"ref": "main"},
            "html_url": "https://github.com/octo/repo/pull/42",
            "created_at": "2026-12-01T10:00:00Z",
            "updated_at": "2026-12-02T10:00:00Z",
            "merged_at": null,
            "mergeable": true,
            "comments": 3,
            "review_comments": 2,
            "requested_reviewers": [{"login": "reviewer"}]
        });
        let parsed = parse_pull_request(&value).expect("parse pull request");
        assert_eq!(parsed.number, 42);
        assert_eq!(parsed.head_branch, "feature/monitor");
        assert_eq!(parsed.base_branch, "main");
        assert!(parsed.draft);
        assert_eq!(parsed.requested_reviewers, 1);
        assert_eq!(parsed.comments, 3);
        assert_eq!(parsed.review_comments, 2);
    }

    #[test]
    fn repository_names_reject_paths_and_argument_injection() {
        assert!(valid_repository_name("octocat/hello-world"));
        assert!(valid_repository_name("team.name/repo_name"));
        assert!(!valid_repository_name("../repo"));
        assert!(!valid_repository_name("./repo"));
        assert!(!valid_repository_name("owner/.."));
        assert!(!valid_repository_name("owner/repo/extra"));
        assert!(!valid_repository_name("owner;gh auth logout/repo"));
    }
}
