use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind};
use crossterm::execute;
use crossterm::queue;
use crossterm::style::{Color, Print, ResetColor, SetForegroundColor};
use crossterm::terminal::{
    self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use git2::build::CheckoutBuilder;
use git2::{BranchType, Direction, FetchOptions, Repository, ResetType, Sort, StatusOptions};
use walkdir::WalkDir;
use gitmanager_archive::{
    archive_cloud_storage_info, capture_repository, configure_archive_cloud_storage,
    default_archive_root, disable_archive_cloud_storage, list_repository_archives,
    restore_repository_archive, sync_archive_cloud_storage, ArchiveSnapshot,
};

const MENU: [&str; 7] = [
    "Create Local Archive",
    "Create Remote Archive",
    "Browse Restore Points",
    "Show Archive Location",
    "Cloud Storage Status",
    "Sync Cloud Archives",
    "Exit",
];

fn terminal_width() -> usize {
    let (width, _) = terminal::size().unwrap_or((80, 24));
    usize::from(width.clamp(48, 104))
}

fn two_column_menu(width: usize) -> bool {
    width >= 88
}

fn move_menu_vertical(selected: usize, direction: isize, width: usize) -> usize {
    if !two_column_menu(width) {
        return (selected as isize + direction).rem_euclid(MENU.len() as isize) as usize;
    }
    let left_rows = MENU.len().div_ceil(2);
    let column = usize::from(selected >= left_rows);
    let row = if column == 0 { selected } else { selected - left_rows };
    let column_rows = if column == 0 { left_rows } else { MENU.len() - left_rows };
    let next_row = (row as isize + direction).rem_euclid(column_rows as isize) as usize;
    if column == 0 { next_row } else { left_rows + next_row }
}

fn move_menu_horizontal(selected: usize, right: bool, width: usize) -> usize {
    if !two_column_menu(width) {
        return selected;
    }
    let left_rows = MENU.len().div_ceil(2);
    let right_rows = MENU.len() - left_rows;
    if right && selected < left_rows {
        let row = selected;
        if row < right_rows { left_rows + row } else { selected }
    } else if !right && selected >= left_rows {
        selected - left_rows
    } else {
        selected
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("core: {error}");
        std::process::exit(1);
    }
}

fn has_command_help_flag(args: &[String]) -> bool {
    args.iter().skip(1).any(|value| matches!(value.as_str(), "--help" | "-h"))
}

fn run() -> Result<(), String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() {
        let cwd = env::current_dir().map_err(|error| error.to_string())?;
        if io::stdin().is_terminal() && io::stdout().is_terminal() {
            return run_tui(cwd);
        }
        print_help();
        return Ok(());
    }

    if args[0] == "help" {
        if let Some(command) = args.get(1) {
            print_command_help(command);
        } else {
            print_help();
        }
        return Ok(());
    }
    if has_command_help_flag(&args) {
        match args[0].as_str() {
            "cloud" => command_cloud(&["help".to_string()])?,
            "cleaner" => command_cleaner(&["help".to_string()])?,
            "update" => command_update(&["help".to_string()])?,
            _ => print_command_help(&args[0]),
        }
        return Ok(());
    }

    match args[0].as_str() {
        "--help" | "-h" => {
            print_help();
            Ok(())
        }
        "--version" | "-V" | "version" => {
            println!("gitmanager-core {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "commit" => command_commit(&args[1..]),
        "exec-task" => command_exec_task(&args[1..]),
        "backup" | "snapshot" => command_backup(&args[1..]),
        "backups" | "list" | "history" => command_list(&args[1..]),
        "restore" => command_restore(&args[1..]),
        "scan" => command_scan(&args[1..]),
        "inspect" => command_inspect(&args[1..]),
        "update" => command_update(&args[1..]),
        "status" => command_status(&args[1..]),
        "view" => command_view(&args[1..]),
        "clone" => command_clone(&args[1..]),
        "actions" | "pipelines" => command_actions(&args[1..]),
        "release" | "releases" => command_release(&args[1..]),
        "log" | "history-commits" => command_log(&args[1..]),
        "branch" | "branches" => command_branches(&args[1..]),
        "remote" | "remotes" => command_remotes(&args[1..]),
        "cleaner" => command_cleaner(&args[1..]),
        "cloud" => command_cloud(&args[1..]),
        "tui" => {
            let path = option_value(&args[1..], "--repo")
                .map(PathBuf::from)
                .unwrap_or(env::current_dir().map_err(|error| error.to_string())?);
            run_tui(path)
        }
        other => Err(format!("Unknown command '{other}'. Run 'gitm --help'.")),
    }
}

fn command_backup(args: &[String]) -> Result<(), String> {
    let repo = option_value(args, "--repo")
        .map(str::to_owned)
        .or_else(|| positional(args, 0).map(str::to_owned))
        .unwrap_or(env::current_dir().map_err(|error| error.to_string())?.to_string_lossy().to_string());
    let kind = option_value(args, "--kind").unwrap_or("local");
    let archive_root = option_value(args, "--archive-root");
    let snapshot = capture_repository(&repo, archive_root, kind)?;
    print_snapshot(&snapshot);
    Ok(())
}

fn command_list(args: &[String]) -> Result<(), String> {
    let repo = option_value(args, "--repo")
        .map(str::to_owned)
        .or_else(|| positional(args, 0).map(str::to_owned))
        .unwrap_or(env::current_dir().map_err(|error| error.to_string())?.to_string_lossy().to_string());
    let kind = option_value(args, "--kind");
    let archive_root = option_value(args, "--archive-root");
    let snapshots = list_repository_archives(&repo, archive_root, kind)?;
    if snapshots.is_empty() {
        println!("No GitManager restore points found for {repo}");
        return Ok(());
    }
    println!("GitManager restore points · {repo}");
    for snapshot in snapshots {
        println!(
            "{}  {:<6}  {}  {} files  {}",
            snapshot.id,
            snapshot.kind.as_str(),
            snapshot.branch,
            snapshot.file_count,
            human_bytes(snapshot.stored_bytes)
        );
    }
    Ok(())
}

fn command_restore(args: &[String]) -> Result<(), String> {
    let repo = option_value(args, "--repo")
        .map(str::to_owned)
        .or_else(|| positional(args, 0).map(str::to_owned))
        .unwrap_or(env::current_dir().map_err(|error| error.to_string())?.to_string_lossy().to_string());
    let snapshot_id = option_value(args, "--id")
        .or_else(|| positional(args, 1))
        .ok_or_else(|| "restore requires --id <snapshot-id>.".to_string())?;
    let kind = option_value(args, "--kind").unwrap_or("local");
    let destination = option_value(args, "--to").unwrap_or(&repo);
    let replace = args.iter().any(|value| value == "--yes" || value == "-y");
    if !replace {
        println!("Restore will be previewed and the destination will not be overwritten.");
        println!("Review the restore point with: gitm backups --repo \"{repo}\" --kind {kind}");
        println!("Run again with --yes to confirm replacement of the destination.");
        return Ok(());
    }
    let archive_root = option_value(args, "--archive-root");
    let result = restore_repository_archive(&repo, destination, archive_root, kind, snapshot_id, true)?;
    println!("Restored {} archive to {}", result.snapshot.id, result.destination);
    if let Some(path) = result.preserved_previous_path {
        println!("Previous destination preserved at {}", path);
    }
    Ok(())
}

fn repository_path_arg(args: &[String]) -> Result<PathBuf, String> {
    let value = option_value(args, "--repo")
        .or_else(|| positional(args, 0))
        .map(PathBuf::from)
        .unwrap_or(env::current_dir().map_err(|error| error.to_string())?);
    Ok(value)
}

fn open_repository(args: &[String]) -> Result<(PathBuf, Repository), String> {
    let path = repository_path_arg(args)?;
    let canonical = path.canonicalize()
        .map_err(|error| format!("Could not resolve repository path {}: {error}", path.display()))?;
    let repository = Repository::open(&canonical)
        .map_err(|error| format!("{} is not a readable Git repository: {error}", canonical.display()))?;
    Ok((canonical, repository))
}

fn default_scan_roots() -> Vec<PathBuf> {
    let home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from);
    let Some(home) = home else { return Vec::new(); };
    let candidates = [
        "Projects", "Repos", "Repositories", "Development", "dev", "workspace",
        "src", "code", "GitHub", "GitLab", "source/repos", "Documents/GitHub",
        "Documents/Projects", "Desktop",
    ];
    let roots = candidates.iter()
        .map(|relative| home.join(relative))
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    if roots.is_empty() { vec![home] } else { roots }
}

fn scan_roots(args: &[String]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for index in 0.. {
        match positional(args, index) {
            Some(value) => roots.push(PathBuf::from(value)),
            None => break,
        }
    }
    if roots.is_empty() { default_scan_roots() } else { roots }
}

fn command_scan(args: &[String]) -> Result<(), String> {
    let roots = scan_roots(args);
    if roots.is_empty() {
        return Err("No scan roots were supplied and no common developer folders were found.".to_string());
    }
    let depth = option_value(args, "--depth")
        .map(|value| value.parse::<usize>().map_err(|_| "--depth must be an integer from 1 to 16.".to_string()))
        .transpose()?
        .unwrap_or(8);
    if !(1..=16).contains(&depth) {
        return Err("--depth must be between 1 and 16.".to_string());
    }
    let include_hidden = args.iter().any(|value| value == "--hidden");
    let include_dependencies = args.iter().any(|value| value == "--include-dependencies");
    const IGNORED: &[&str] = &[
        "appdata", "library", "system volume information", "$recycle.bin",
        "windows", "program files", "program files (x86)", "programdata",
        "recovery", "proc", "sys", "dev", "volumes",
    ];
    const DEPENDENCIES: &[&str] = &[
        "node_modules", "target", "vendor", ".cargo", ".rustup", ".npm",
        ".pnpm-store", ".yarn", "venv", ".venv", "env", "site-packages",
        "dist-packages", "__pycache__", ".gradle", ".nuget", "bower_components",
        "pods", "dist", "build", "bin", "obj", "third_party", "third-party",
    ];
    let mut found = std::collections::BTreeMap::<String, Repository>::new();
    for root in roots {
        if !root.is_dir() { continue; }
        let root = root.canonicalize().unwrap_or(root);
        let walker = WalkDir::new(&root)
            .max_depth(depth)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name == ".git" { return true; }
                if name.starts_with('.') && !include_hidden && entry.depth() > 0 {
                    return false;
                }
                if IGNORED.contains(&name.as_str()) { return false; }
                if !include_dependencies && DEPENDENCIES.contains(&name.as_str()) {
                    return false;
                }
                if entry.path().components().any(|component| component.as_os_str() == ".git") {
                    return false;
                }
                true
            });
        for entry in walker.flatten() {
            if entry.file_name() != std::ffi::OsStr::new(".git") { continue; }
            let Some(repo_root) = entry.path().parent() else { continue; };
            let canonical = repo_root.canonicalize().unwrap_or_else(|_| repo_root.to_path_buf());
            let key = canonical.to_string_lossy().to_string();
            if found.contains_key(&key) { continue; }
            if let Ok(repository) = Repository::open(&canonical) {
                found.insert(key, repository);
            }
        }
    }
    println!("GitManager scan · {} local repositories", found.len());
    if found.is_empty() {
        println!("No local Git repositories were found.");
        return Ok(());
    }
    for (path, repository) in found {
        let name = Path::new(&path).file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        let branch = repository.head().ok()
            .and_then(|head| head.shorthand().map(str::to_owned))
            .unwrap_or_else(|| "(detached or unborn)".to_string());
        let remote = repository.find_remote("origin").ok()
            .and_then(|remote| remote.url().map(safe_remote_display))
            .unwrap_or_else(|| "(no origin)".to_string());
        let mut status_options = StatusOptions::new();
        status_options.include_untracked(true).recurse_untracked_dirs(true);
        let changed = repository.statuses(Some(&mut status_options))
            .map(|statuses| statuses.len())
            .unwrap_or(0);
        println!("{name}  [{branch}]  {changed} changed  {remote}");
        println!("  {path}");
    }
    Ok(())
}

fn command_inspect(args: &[String]) -> Result<(), String> {
    let (path, repository) = open_repository(args)?;
    let name = path.file_name().map(|value| value.to_string_lossy().to_string()).unwrap_or_default();
    let head = repository.head().ok();
    let branch = head.as_ref().and_then(|value| value.shorthand()).unwrap_or("(detached or unborn)");
    let head_oid = head.as_ref().and_then(|value| value.target())
        .map(|oid| oid.to_string()).unwrap_or_else(|| "(no commit)".to_string());
    let config = repository.config().ok();
    let author = config.as_ref().and_then(|value| value.get_string("user.name").ok())
        .unwrap_or_else(|| "(not configured)".to_string());
    let email = config.as_ref().and_then(|value| value.get_string("user.email").ok())
        .unwrap_or_else(|| "(not configured)".to_string());
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let statuses = repository.statuses(Some(&mut options))
        .map_err(|error| format!("Could not inspect repository status: {error}"))?;
    println!("Repository: {name}");
    println!("Path:       {}", path.display());
    println!("Branch:     {branch}");
    println!("HEAD:       {}", &head_oid[..head_oid.len().min(12)]);
    println!("Author:     {author} <{email}>");
    println!("Worktree:   {} changed path(s)", statuses.len());
    let branches = repository.branches(None).map_err(|error| error.to_string())?.count();
    let tags = repository.tag_names(None).map_err(|error| error.to_string())?.iter().flatten().count();
    println!("Refs:       {branches} branches · {tags} tags");
    let remotes = repository.remotes().map_err(|error| error.to_string())?;
    println!("Remotes:    {}", remotes.len());
    for remote_name in remotes.iter().flatten() {
        let remote = repository.find_remote(remote_name).map_err(|error| error.to_string())?;
        let url = remote.url().map(safe_remote_display).unwrap_or_else(|| "(no fetch URL)".to_string());
        println!("  {remote_name}: {url}");
    }
    if head_oid != "(no commit)" {
        if let Ok(oid) = git2::Oid::from_str(&head_oid) {
            if let Ok(commit) = repository.find_commit(oid) {
                println!("Last commit: {}", commit.summary().unwrap_or("(no message)"));
                println!("Committed:   {}", commit.time().seconds());
                println!("Author:      {}", commit.author().name().unwrap_or("Unknown author"));
            }
        }
    }
    Ok(())
}

struct RemoteUpdateState {
    branch: String,
    local_oid: git2::Oid,
    remote_oid: git2::Oid,
    ahead: usize,
    behind: usize,
    clean: bool,
}

fn remote_update_state(path: &Path) -> Result<RemoteUpdateState, String> {
    let repository = Repository::open(path)
        .map_err(|error| format!("Could not open repository: {error}"))?;
    let head = repository.head()
        .map_err(|error| format!("Repository has no readable HEAD: {error}"))?;
    if !head.is_branch() {
        return Err("Detached HEAD cannot be checked for a branch update.".to_string());
    }
    let branch = head.shorthand()
        .ok_or_else(|| "Current branch name is not valid UTF-8.".to_string())?
        .to_string();
    let local_oid = head.target()
        .ok_or_else(|| "Current branch has no commit.".to_string())?;
    let mut remote = repository.find_remote("origin")
        .map_err(|_| "No origin remote is configured.".to_string())?;
    remote.connect(Direction::Fetch)
        .map_err(|error| format!("Could not connect to origin: {error}"))?;
    let remote_ref = format!("refs/heads/{branch}");
    let remote_advertised = remote.list()
        .map_err(|error| format!("Could not list origin references: {error}"))?
        .iter()
        .find(|reference| reference.name() == remote_ref)
        .map(|reference| reference.oid())
        .ok_or_else(|| format!("Origin does not advertise branch '{branch}'."))?;
    let _ = remote.disconnect();

    let refspec = format!("{remote_ref}:refs/remotes/origin/{branch}");
    let mut fetch = FetchOptions::new();
    remote.fetch(&[&refspec], Some(&mut fetch), None)
        .map_err(|error| format!("Could not fetch origin/{branch}: {error}"))?;
    let tracking_ref = format!("refs/remotes/origin/{branch}");
    let remote_oid = repository.refname_to_id(&tracking_ref).unwrap_or(remote_advertised);
    let (ahead, behind) = repository.graph_ahead_behind(local_oid, remote_oid)
        .map_err(|error| format!("Could not compare local and origin history: {error}"))?;
    let mut status_options = StatusOptions::new();
    status_options.include_untracked(true).recurse_untracked_dirs(true);
    let clean = repository.statuses(Some(&mut status_options))
        .map(|statuses| statuses.is_empty())
        .map_err(|error| format!("Could not inspect working tree: {error}"))?;
    Ok(RemoteUpdateState { branch, local_oid, remote_oid, ahead, behind, clean })
}

fn perform_fast_forward_update(path: &Path, state: &RemoteUpdateState) -> Result<(), String> {
    if !state.clean {
        return Err("Refusing to update because the worktree is not clean.".to_string());
    }
    if state.ahead > 0 && state.behind > 0 {
        return Err("Refusing to update because local and origin histories have diverged.".to_string());
    }
    if state.behind == 0 {
        return Ok(());
    }
    if state.ahead > 0 {
        return Err("Refusing to update because local commits are not present on origin.".to_string());
    }

    let repository = Repository::open(path)
        .map_err(|error| format!("Could not reopen repository for fast-forward: {error}"))?;
    let target = repository.find_object(state.remote_oid, None)
        .map_err(|error| format!("Fetched origin commit is unavailable locally: {error}"))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe();
    repository.reset(&target, ResetType::Hard, Some(&mut checkout))
        .map_err(|error| format!("Could not fast-forward to origin/{}: {error}", state.branch))
}

fn command_update(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("check");
    let path = repository_path_arg(&args[1..])?;
    let path = path.canonicalize()
        .map_err(|error| format!("Could not resolve repository path: {error}"))?;
    match action {
        "check" | "status" => {
            let state = remote_update_state(&path)?;
            println!("Repository: {}", path.display());
            println!("Branch:     {}", state.branch);
            println!("Local:      {}", &state.local_oid.to_string()[..12]);
            println!("Origin:     {}", &state.remote_oid.to_string()[..12]);
            println!("Ahead:      {} commit(s)", state.ahead);
            println!("Behind:     {} commit(s)", state.behind);
            println!("Worktree:   {}", if state.clean { "clean" } else { "has local changes" });
            if state.behind == 0 {
                println!("Up to date with origin.");
            } else if state.ahead > 0 {
                println!("Branches have diverged; GitManager will not create a merge automatically.");
            } else if !state.clean {
                println!("Fast-forward is available, but local changes must be committed or stashed first.");
            } else {
                println!("Fast-forward update is available. Run gitm update pull to apply it.");
            }
            Ok(())
        }
        "pull" | "apply" => {
            let state = remote_update_state(&path)?;
            if !state.clean {
                return Err("Refusing to pull because the worktree has uncommitted or untracked files. Commit or stash them first.".to_string());
            }
            if state.ahead > 0 && state.behind > 0 {
                return Err("Refusing to pull because local and origin branches have diverged.".to_string());
            }
            if state.behind == 0 {
                println!("Already up to date with origin.");
                return Ok(());
            }
            if state.ahead > 0 {
                return Err("Refusing to pull because local commits are not present on origin.".to_string());
            }
            perform_fast_forward_update(&path, &state)?;
            println!(
                "Fast-forwarded {} to {}.",
                state.branch,
                &state.remote_oid.to_string()[..12]
            );
            Ok(())
        }
        "--help" | "-h" | "help" => {
            println!("gitm update check [PATH]\ngitm update pull [PATH]\n\nChecks origin and compares ahead/behind commits. Pull uses --ff-only, refuses dirty worktrees, and never creates merge commits.");
            Ok(())
        }
        other => Err(format!("Unknown update action '{other}'. Use 'gitm update check' or 'gitm update pull'.")),
    }
}

struct StatusCommitItem {
	short_oid: String,
	summary: String,
	author: String,
	relative_time: String,
}

struct StatusFileItem {
	code: char,
	category: &'static str,
	path: String,
}

struct StatusCardData {
	repo_name: String,
	branch: String,
	upstream: Option<String>,
	head_short: String,
	behind_count: usize,
	ahead_count: usize,
	behind_top: Vec<StatusCommitItem>,
	ahead_top: Vec<StatusCommitItem>,
	staged: Vec<StatusFileItem>,
	modified: Vec<StatusFileItem>,
	untracked: Vec<StatusFileItem>,
}

fn format_relative_epoch(epoch_secs: i64) -> String {
	let now = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map(|d| d.as_secs() as i64)
		.unwrap_or(epoch_secs);
	let delta = (now - epoch_secs).max(0);
	if delta < 60 {
		return "just now".to_string();
	}
	let mins = delta / 60;
	if mins < 60 {
		return format!("{mins}m ago");
	}
	let hours = mins / 60;
	if hours < 24 {
		return format!("{hours}h ago");
	}
	let days = hours / 24;
	format!("{days}d ago")
}

/// Collects up to `limit` commit summaries reachable from `include` while hiding `exclude`.
fn collect_top_commits(
	repository: &Repository,
	include: git2::Oid,
	exclude: git2::Oid,
	limit: usize,
) -> Vec<StatusCommitItem> {
	let mut items = Vec::new();
	let Ok(mut walk) = repository.revwalk() else {
		return items;
	};
	let _ = walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME);
	if walk.push(include).is_err() || walk.hide(exclude).is_err() {
		return items;
	}
	for oid in walk.flatten().take(limit) {
		if let Ok(commit) = repository.find_commit(oid) {
			let full = oid.to_string();
			let short_oid = full[..full.len().min(7)].to_string();
			let summary = commit.summary().unwrap_or("(no message)").to_string();
			let author = commit.author().name().unwrap_or("Unknown").to_string();
			let relative_time = format_relative_epoch(commit.time().seconds());
			items.push(StatusCommitItem {
				short_oid,
				summary,
				author,
				relative_time,
			});
		}
	}
	items
}

/// Builds the StatusCard snapshot (Top 5 Behind, Top 5 Ahead, and cleanly grouped
/// Staged / Modified / Untracked files) for both CLI output and interactive TUI.
fn collect_status_card(path: &Path, repository: &Repository) -> Result<StatusCardData, String> {
	let repo_name = path
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("repository")
		.to_string();
	let head_ref = repository.head().ok();
	let branch = head_ref
		.as_ref()
		.and_then(|head| head.shorthand().map(str::to_owned))
		.unwrap_or_else(|| "(detached HEAD)".to_string());
	let head_oid = head_ref.as_ref().and_then(|head| head.target());
	let head_short = head_oid
		.map(|oid| {
			let s = oid.to_string();
			s[..s.len().min(7)].to_string()
		})
		.unwrap_or_else(|| "unborn".to_string());

	let mut upstream_name = None;
	let mut behind_count = 0usize;
	let mut ahead_count = 0usize;
	let mut behind_top = Vec::new();
	let mut ahead_top = Vec::new();

	if let Some(local_oid) = head_oid {
		if let Ok(local_branch) = repository.find_branch(&branch, BranchType::Local) {
			if let Ok(upstream_branch) = local_branch.upstream() {
				upstream_name = upstream_branch
					.name()
					.ok()
					.flatten()
					.map(str::to_owned);
				if let Some(remote_oid) = upstream_branch.get().target() {
					if let Ok((ahead, behind)) = repository.graph_ahead_behind(local_oid, remote_oid) {
						ahead_count = ahead;
						behind_count = behind;
					}
					if behind_count > 0 {
						behind_top = collect_top_commits(repository, remote_oid, local_oid, 5);
					}
					if ahead_count > 0 {
						ahead_top = collect_top_commits(repository, local_oid, remote_oid, 5);
					}
				}
			}
		}
	}

	let mut options = StatusOptions::new();
	options
		.include_untracked(true)
		.recurse_untracked_dirs(true)
		.include_ignored(false)
		.renames_head_to_index(true)
		.renames_index_to_workdir(true);
	let statuses = repository
		.statuses(Some(&mut options))
		.map_err(|error| format!("Could not read worktree status: {error}"))?;

	let mut staged = Vec::new();
	let mut modified = Vec::new();
	let mut untracked = Vec::new();

	for entry in statuses.iter() {
		let st = entry.status();
		let file = entry.path().unwrap_or("<non-UTF-8 path>").to_string();
		if st.is_index_new()
			|| st.is_index_modified()
			|| st.is_index_deleted()
			|| st.is_index_renamed()
			|| st.is_index_typechange()
		{
			let code = if st.is_index_new() {
				'+'
			} else if st.is_index_deleted() {
				'-'
			} else if st.is_index_renamed() {
				'R'
			} else {
				'~'
			};
			staged.push(StatusFileItem {
				code,
				category: "Staged",
				path: file.clone(),
			});
		}
		if st.is_wt_modified()
			|| st.is_wt_deleted()
			|| st.is_wt_renamed()
			|| st.is_wt_typechange()
		{
			let code = if st.is_wt_deleted() {
				'-'
			} else if st.is_wt_renamed() {
				'R'
			} else {
				'~'
			};
			modified.push(StatusFileItem {
				code,
				category: "Modified",
				path: file.clone(),
			});
		}
		if st.is_wt_new() {
			untracked.push(StatusFileItem {
				code: '?',
				category: "Untracked",
				path: file,
			});
		}
	}

	Ok(StatusCardData {
		repo_name,
		branch,
		upstream: upstream_name,
		head_short,
		behind_count,
		ahead_count,
		behind_top,
		ahead_top,
		staged,
		modified,
		untracked,
	})
}

fn truncate_text(text: &str, max_chars: usize) -> String {
	if text.chars().count() <= max_chars {
		return text.to_string();
	}
	let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
	out.push('…');
	out
}

/// Prints the clean boxed StatusCard (Top 5 Behind / Top 5 Ahead + grouped files).
fn print_status_card(card: &StatusCardData) {
	let upstream_label = card.upstream.as_deref().unwrap_or("no upstream");
	let sync_summary = if card.upstream.is_none() {
		"local only".to_string()
	} else if card.behind_count == 0 && card.ahead_count == 0 {
		"✓ up to date".to_string()
	} else {
		format!("↓ {} behind  ·  ↑ {} ahead", card.behind_count, card.ahead_count)
	};

	println!("┌────────────────────────────────────────────────────────────────────────────┐");
	println!(
		"│ {:<30} {:<24} {:>18} │",
		truncate_text(&format!("{} ({})", card.repo_name, card.head_short), 30),
		truncate_text(&format!("{} ↔ {}", card.branch, upstream_label), 24),
		truncate_text(&sync_summary, 18),
	);
	println!("├────────────────────────────────────────────────────────────────────────────┤");

	if card.behind_count > 0 || card.ahead_count > 0 {
		println!("│ BEHIND (Top 5 of {})                                                       │", card.behind_count);
		if card.behind_top.is_empty() {
			println!("│   (none)                                                                   │");
		} else {
			for item in &card.behind_top {
				println!(
					"│   ↓ {}  {:<49} {:>12} │",
					item.short_oid,
					truncate_text(&item.summary, 49),
					truncate_text(&item.relative_time, 12),
				);
			}
			if card.behind_count > card.behind_top.len() {
				println!("│   + {} more behind…                                                        │", card.behind_count - card.behind_top.len());
			}
		}

		println!("├────────────────────────────────────────────────────────────────────────────┤");
		println!("│ AHEAD (Top 5 of {})                                                        │", card.ahead_count);
		if card.ahead_top.is_empty() {
			println!("│   (none)                                                                   │");
		} else {
			for item in &card.ahead_top {
				println!(
					"│   ↑ {}  {:<49} {:>12} │",
					item.short_oid,
					truncate_text(&item.summary, 49),
					truncate_text(&item.relative_time, 12),
				);
			}
			if card.ahead_count > card.ahead_top.len() {
				println!("│   + {} more ahead…                                                         │", card.ahead_count - card.ahead_top.len());
			}
		}
		println!("├────────────────────────────────────────────────────────────────────────────┤");
	}

	let total_files = card.staged.len() + card.modified.len() + card.untracked.len();
	println!(
		"│ FILES: {} staged · {} modified · {} untracked                                │",
		card.staged.len(),
		card.modified.len(),
		card.untracked.len(),
	);

	if total_files == 0 {
		println!("│   ✓ Working tree clean — nothing uncommitted.                              │");
	} else {
		for (label, list) in [
			("Staged (ready to commit)", &card.staged),
			("Modified (not staged)", &card.modified),
			("Untracked (new files)", &card.untracked),
		] {
			if !list.is_empty() {
				println!("│   {label}:");
				for file in list {
					println!("│     [{}] {}", file.code, file.path);
				}
			}
		}
	}
	println!("└────────────────────────────────────────────────────────────────────────────┘");
	println!("Tip: Run `gitm status -i` for interactive StatusCard & file viewer, or `gitm view <file>`.");
}

/// Opens a clean, scrollable line-numbered file viewer in the terminal.
/// Press `d` to toggle unified diff vs HEAD, `↑/↓/PgUp/PgDn` to scroll, `q/Esc` to return.
fn run_clean_file_viewer(repo_path: &Path, repository: &Repository, rel_path: &str) -> Result<(), String> {
	let full_path = repo_path.join(rel_path);
	let raw_content = std::fs::read_to_string(&full_path)
		.map_err(|error| format!("Could not read {}: {error}", full_path.display()))?;
	let file_lines: Vec<String> = raw_content.lines().map(str::to_owned).collect();

	// Prepare optional diff lines against HEAD for instant `d` toggle.
	let mut diff_lines: Vec<String> = Vec::new();
	if let Ok(mut diff_opts) = Ok::<git2::DiffOptions, String>(git2::DiffOptions::new()) {
		diff_opts.pathspec(rel_path);
		if let Ok(diff) = repository.diff_index_to_workdir(None, Some(&mut diff_opts)) {
			let _ = diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
				let origin = line.origin();
				let text = String::from_utf8_lossy(line.content()).trim_end_matches(&['\r', '\n'][..]).to_string();
				diff_lines.push(format!("{origin}{text}"));
				true
			});
		}
	}

	let mut stdout = io::stdout();
	terminal::enable_raw_mode().map_err(|e| e.to_string())?;
	let _ = execute!(stdout, EnterAlternateScreen);

	let mut scroll: usize = 0;
	let mut show_diff = false;
	let result: Result<(), String> = (|| {
		loop {
			let (cols, rows) = terminal::size().unwrap_or((100, 30));
			let view_rows = (rows as usize).saturating_sub(4).max(4);
			let active_lines = if show_diff && !diff_lines.is_empty() {
				&diff_lines
			} else {
				&file_lines
			};
			if scroll >= active_lines.len() && !active_lines.is_empty() {
				scroll = active_lines.len().saturating_sub(1);
			}

			let _ = execute!(stdout, Clear(ClearType::All), crossterm::cursor::MoveTo(0, 0));
			let mode_label = if show_diff { "DIFF" } else { "FILE" };
			let _ = queue!(
				stdout,
				SetForegroundColor(Color::DarkYellow),
				Print(format!(
					" [{}] {}  ({} lines)  —  ↑/↓ scroll · d toggle diff · q back\r\n",
					mode_label,
					rel_path,
					active_lines.len()
				)),
				ResetColor,
				Print(format!("{}\r\n", "─".repeat((cols as usize).min(120))))
			);

			for (offset, line) in active_lines.iter().skip(scroll).take(view_rows).enumerate() {
				let line_no = scroll + offset + 1;
				let clipped = truncate_text(line, (cols as usize).saturating_sub(9));
				if show_diff && line.starts_with('+') {
					let _ = queue!(stdout, SetForegroundColor(Color::Green), Print(format!("{:>5} │ {}\r\n", line_no, clipped)), ResetColor);
				} else if show_diff && line.starts_with('-') {
					let _ = queue!(stdout, SetForegroundColor(Color::Red), Print(format!("{:>5} │ {}\r\n", line_no, clipped)), ResetColor);
				} else {
					let _ = queue!(stdout, Print(format!("{:>5} │ {}\r\n", line_no, clipped)));
				}
			}
			let _ = stdout.flush();

			if let Ok(Event::Key(key)) = event::read() {
				if key.kind != KeyEventKind::Press {
					continue;
				}
				match key.code {
					KeyCode::Char('q') | KeyCode::Esc => break,
					KeyCode::Down | KeyCode::Char('j') => {
						if scroll + 1 < active_lines.len() {
							scroll += 1;
						}
					}
					KeyCode::Up | KeyCode::Char('k') => {
						scroll = scroll.saturating_sub(1);
					}
					KeyCode::PageDown => {
						scroll = (scroll + view_rows).min(active_lines.len().saturating_sub(1));
					}
					KeyCode::PageUp => {
						scroll = scroll.saturating_sub(view_rows);
					}
					KeyCode::Char('d') => {
						if !diff_lines.is_empty() {
							show_diff = !show_diff;
							scroll = 0;
						}
					}
					_ => {}
				}
			}
		}
		Ok(())
	})();

	let _ = execute!(stdout, LeaveAlternateScreen);
	let _ = terminal::disable_raw_mode();
	result
}

/// Interactive `crossterm` StatusCard TUI: switch between Behind (Top 5),
/// Ahead (Top 5), and Files (Staged/Modified/Untracked) and press Enter to view.
fn run_interactive_status_card(repo_path: &Path, repository: &Repository, card: &StatusCardData) -> Result<(), String> {
	let all_files: Vec<&StatusFileItem> = card
		.staged
		.iter()
		.chain(card.modified.iter())
		.chain(card.untracked.iter())
		.collect();

	let mut stdout = io::stdout();
	terminal::enable_raw_mode().map_err(|e| e.to_string())?;
	let _ = execute!(stdout, EnterAlternateScreen);

	let mut active_tab: usize = 2; // 0 = Behind, 1 = Ahead, 2 = Files
	let mut selected: usize = 0;
	let mut status_note = String::from("←/→ switch tab · ↑/↓ select · Enter inspect/view · q quit");

	let result: Result<(), String> = (|| {
		loop {
			let list_len = match active_tab {
				0 => card.behind_top.len(),
				1 => card.ahead_top.len(),
				_ => all_files.len(),
			};
			if list_len == 0 {
				selected = 0;
			} else if selected >= list_len {
				selected = list_len - 1;
			}

			let _ = execute!(stdout, Clear(ClearType::All), crossterm::cursor::MoveTo(0, 0));
			let upstream_label = card.upstream.as_deref().unwrap_or("no upstream");
			let _ = queue!(
				stdout,
				SetForegroundColor(Color::DarkYellow),
				Print(format!(
					" GitManager StatusCard — {} ({} ↔ {})  [↓ {} behind · ↑ {} ahead]\r\n",
					card.repo_name, card.branch, upstream_label, card.behind_count, card.ahead_count
				)),
				ResetColor
			);

			let tabs = [
				format!("Behind (Top 5 / {})", card.behind_count),
				format!("Ahead (Top 5 / {})", card.ahead_count),
				format!("Files ({})", all_files.len()),
			];
			let _ = queue!(stdout, Print(" "));
			for (idx, label) in tabs.iter().enumerate() {
				if idx == active_tab {
					let _ = queue!(stdout, SetForegroundColor(Color::Cyan), Print(format!("[{label}]  ")), ResetColor);
				} else {
					let _ = queue!(stdout, Print(format!(" {label}   ")));
				}
			}
			let _ = queue!(stdout, Print("\r\n────────────────────────────────────────────────────────────────────────────\r\n"));

			match active_tab {
				0 => {
					if card.behind_top.is_empty() {
						let _ = queue!(stdout, Print("  ✓ No incoming commits behind upstream.\r\n"));
					} else {
						for (idx, item) in card.behind_top.iter().enumerate() {
							let marker = if idx == selected { "▸" } else { " " };
							let _ = queue!(
								stdout,
								Print(format!(" {marker} ↓ {}  {:<46} {}\r\n", item.short_oid, truncate_text(&item.summary, 46), item.relative_time))
							);
						}
					}
				}
				1 => {
					if card.ahead_top.is_empty() {
						let _ = queue!(stdout, Print("  ✓ No local commits ahead of upstream.\r\n"));
					} else {
						for (idx, item) in card.ahead_top.iter().enumerate() {
							let marker = if idx == selected { "▸" } else { " " };
							let _ = queue!(
								stdout,
								Print(format!(" {marker} ↑ {}  {:<46} {}\r\n", item.short_oid, truncate_text(&item.summary, 46), item.relative_time))
							);
						}
					}
				}
				_ => {
					if all_files.is_empty() {
						let _ = queue!(stdout, Print("  ✓ Working tree clean.\r\n"));
					} else {
						for (idx, file) in all_files.iter().enumerate() {
							let marker = if idx == selected { "▸" } else { " " };
							let color = match file.category {
								"Staged" => Color::Green,
								"Modified" => Color::Yellow,
								_ => Color::Cyan,
							};
							let _ = queue!(
								stdout,
								SetForegroundColor(color),
								Print(format!(" {marker} [{:<9} {}] {}\r\n", file.category, file.code, file.path)),
								ResetColor
							);
						}
					}
				}
			}

			let _ = queue!(
				stdout,
				Print("\r\n────────────────────────────────────────────────────────────────────────────\r\n"),
				Print(format!(" {status_note}\r\n"))
			);
			let _ = stdout.flush();

			if let Ok(Event::Key(key)) = event::read() {
				if key.kind != KeyEventKind::Press {
					continue;
				}
				match key.code {
					KeyCode::Char('q') | KeyCode::Esc => break,
					KeyCode::Right | KeyCode::Tab => {
						active_tab = (active_tab + 1) % 3;
						selected = 0;
					}
					KeyCode::Left => {
						active_tab = (active_tab + 2) % 3;
						selected = 0;
					}
					KeyCode::Down | KeyCode::Char('j') => {
						if list_len > 0 {
							selected = (selected + 1) % list_len;
						}
					}
					KeyCode::Up | KeyCode::Char('k') => {
						if list_len > 0 {
							selected = (selected + list_len - 1) % list_len;
						}
					}
					KeyCode::Enter => {
						if active_tab == 2 {
							if let Some(file) = all_files.get(selected) {
								let _ = execute!(stdout, LeaveAlternateScreen);
								let _ = terminal::disable_raw_mode();
								if let Err(err) = run_clean_file_viewer(repo_path, repository, &file.path) {
									status_note = err;
								}
								let _ = terminal::enable_raw_mode();
								let _ = execute!(stdout, EnterAlternateScreen);
							}
						} else if active_tab == 0 {
							if let Some(c) = card.behind_top.get(selected) {
								status_note = format!("Commit {} by {}: {}", c.short_oid, c.author, c.summary);
							}
						} else if active_tab == 1 {
							if let Some(c) = card.ahead_top.get(selected) {
								status_note = format!("Commit {} by {}: {}", c.short_oid, c.author, c.summary);
							}
						}
					}
					_ => {}
				}
			}
		}
		Ok(())
	})();

	let _ = execute!(stdout, LeaveAlternateScreen);
	let _ = terminal::disable_raw_mode();
	result
}

fn command_status(args: &[String]) -> Result<(), String> {
	let interactive = args.iter().any(|a| a == "-i" || a == "--interactive");
	let filtered_args: Vec<String> = args
		.iter()
		.filter(|a| *a != "-i" && *a != "--interactive")
		.cloned()
		.collect();
	let (path, repository) = open_repository(&filtered_args)?;
	let card = collect_status_card(&path, &repository)?;
	if interactive && io::stdout().is_terminal() {
		run_interactive_status_card(&path, &repository, &card)
	} else {
		print_status_card(&card);
		Ok(())
	}
}

fn command_view(args: &[String]) -> Result<(), String> {
	let Some(rel_path) = args.first() else {
		return Err("Usage: gitm view <RELATIVE_FILE_PATH> [REPO_PATH]".to_string());
	};
	let repo_args = if args.len() > 1 { &args[1..] } else { &[] };
	let (path, repository) = open_repository(repo_args)?;
	if io::stdout().is_terminal() {
		run_clean_file_viewer(&path, &repository, rel_path)
	} else {
		let content = std::fs::read_to_string(path.join(rel_path))
			.map_err(|error| format!("Could not read {rel_path}: {error}"))?;
		for (idx, line) in content.lines().enumerate() {
			println!("{:>5} │ {line}", idx + 1);
		}
		Ok(())
	}
}

fn command_log(args: &[String]) -> Result<(), String> {
    let (path, repository) = open_repository(args)?;
    let limit = option_value(args, "--limit")
        .map(|value| value.parse::<usize>().map_err(|_| "--limit must be an integer from 1 to 500.".to_string()))
        .transpose()?
        .unwrap_or(20);
    if !(1..=500).contains(&limit) {
        return Err("--limit must be between 1 and 500.".to_string());
    }
    let mut walk = repository.revwalk()
        .map_err(|error| format!("Could not create commit history walk: {error}"))?;
    walk.push_head().map_err(|error| format!("Repository has no readable HEAD: {error}"))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|error| format!("Could not sort commit history: {error}"))?;
    println!("Recent commits · {} · {}", path.display(), limit);
    let mut count = 0usize;
    for oid in walk.take(limit) {
        let oid = oid.map_err(|error| format!("Could not read commit reference: {error}"))?;
        let commit = repository.find_commit(oid)
            .map_err(|error| format!("Could not read commit {oid}: {error}"))?;
        let author = commit.author();
        let name = author.name().unwrap_or("Unknown author");
        let email = author.email().unwrap_or("no email");
        let summary = commit.summary().unwrap_or("(no commit message)");
        let timestamp = commit.time().seconds();
        println!("{}  {} <{}>  [{}]", &oid.to_string()[..12], name, email, timestamp);
        println!("    {}", summary.lines().next().unwrap_or(""));
        count += 1;
    }
    if count == 0 {
        println!("No commits yet.");
    }
    Ok(())
}

fn command_branches(args: &[String]) -> Result<(), String> {
    let (path, repository) = open_repository(args)?;
    let mut branches = repository.branches(None)
        .map_err(|error| format!("Could not list repository branches: {error}"))?
        .map(|entry| {
            let (branch, kind) = entry.map_err(|error| error.to_string())?;
            let name = branch.name()
                .map_err(|error| error.to_string())?
                .unwrap_or("<non-UTF-8 branch>")
                .to_string();
            let current = branch.is_head();
            Ok::<_, String>((name, kind, current))
        })
        .collect::<Result<Vec<_>, _>>()?;
    branches.sort_by(|left, right| left.0.cmp(&right.0));
    println!("Branches · {}", path.display());
    if branches.is_empty() {
        println!("No branches found.");
    }
    for (name, kind, current) in branches {
        let kind = match kind {
            BranchType::Local => "local",
            BranchType::Remote => "remote",
        };
        println!("{} {:<7} {}", if current { "*" } else { " " }, kind, name);
    }
    Ok(())
}

fn safe_remote_display(value: &str) -> String {
    // SCP-style SSH remotes can parse as opaque URI schemes (for example
    // "alice:password@host:path"). Normalize them before generic URL parsing.
    if !value.contains("://") {
        if let Some((user, destination)) = value.split_once('@') {
            if destination.contains(':') && !destination.starts_with('/') {
                let safe_user = if user.is_empty() || user.contains(':') { "git" } else { user };
                return format!("{safe_user}@{destination}");
            }
        }
    }
    if let Ok(mut url) = url::Url::parse(value) {
        if url.scheme() != "ssh" {
            let _ = url.set_username("");
        }
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return url.to_string();
    }
    if !value.contains("://") {
        if let Some((user, destination)) = value.split_once('@') {
            if destination.contains(':') && !destination.starts_with('/') {
                let user = if user.is_empty() || user.contains(':') { "git" } else { user };
                return format!("{user}@{destination}");
            }
        }
    }
    if value.contains("://") {
        "<remote URL omitted: unable to safely redact credentials>".to_string()
    } else {
        value.to_string()
    }
}

fn command_remotes(args: &[String]) -> Result<(), String> {
    let (path, repository) = open_repository(args)?;
    let remotes = repository.remotes()
        .map_err(|error| format!("Could not list repository remotes: {error}"))?;
    println!("Remotes · {}", path.display());
    if remotes.is_empty() {
        println!("No remotes configured.");
    }
    for name in remotes.iter().flatten() {
        let remote = repository.find_remote(name)
            .map_err(|error| format!("Could not inspect remote {name}: {error}"))?;
        println!("{name}");
        if let Some(url) = remote.url() {
            println!("  fetch: {}", safe_remote_display(url));
        }
        if let Some(url) = remote.pushurl() {
            println!("  push:  {}", safe_remote_display(url));
        }
    }
    Ok(())
}

fn cleaner_script_path() -> Result<PathBuf, String> {
    let mut bases = Vec::<PathBuf>::new();
    if let Ok(executable) = env::current_exe() {
        if let Some(parent) = executable.parent() {
            bases.extend(parent.ancestors().take(6).map(Path::to_path_buf));
        }
    }
    if let Ok(current) = env::current_dir() {
        bases.extend(current.ancestors().take(4).map(Path::to_path_buf));
    }
    let mut unique = Vec::<PathBuf>::new();
    for base in bases {
        if !unique.contains(&base) {
            unique.push(base);
        }
    }
    for base in unique {
        for relative in [
            Path::new("resources/tools/gitmanager_cleaner.py"),
            Path::new("Resources/tools/gitmanager_cleaner.py"),
            Path::new("tools/gitmanager_cleaner.py"),
            Path::new("../tools/gitmanager_cleaner.py"),
        ] {
            let candidate = base.join(relative);
            if candidate.is_file() {
                return candidate.canonicalize().map_err(|error| error.to_string());
            }
        }
    }
    Err("Could not find the bundled tools/gitmanager_cleaner.py resource. Run gitm from a GitManager installation or source checkout.".to_string())
}

fn bundled_python_executable() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut bases = Vec::<PathBuf>::new();
        if let Ok(executable) = env::current_exe() {
            if let Some(parent) = executable.parent() {
                bases.extend(parent.ancestors().take(6).map(Path::to_path_buf));
            }
        }
        for base in bases {
            for relative in [
                Path::new("resources/python/python.exe"),
                Path::new("python/python.exe"),
            ] {
                let candidate = base.join(relative);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn run_cleaner_helper(args: &[String]) -> Result<serde_json::Value, String> {
    let script = cleaner_script_path()?;
    let mut interpreters = Vec::<(String, Vec<String>)>::new();
    if let Some(python) = bundled_python_executable() {
        interpreters.push((python.to_string_lossy().to_string(), vec!["-I".to_string()]));
    }
    #[cfg(target_os = "windows")]
    interpreters.extend([
        ("py".to_string(), vec!["-3.10".to_string(), "-I".to_string()]),
        ("py".to_string(), vec!["-3".to_string(), "-I".to_string()]),
        ("python".to_string(), vec!["-I".to_string()]),
    ]);
    #[cfg(not(target_os = "windows"))]
    interpreters.extend([
        ("python3".to_string(), Vec::new()),
        ("python".to_string(), Vec::new()),
    ]);

    let mut last_error = String::new();
    for (executable, prefix) in interpreters {
        let version = std::process::Command::new(&executable)
            .args(&prefix)
            .args(["-c", "import sys; raise SystemExit(0 if sys.version_info >= (3, 10) else 3)"])
            .output();
        match version {
            Ok(output) if output.status.success() => {}
            Ok(_) => {
                last_error = format!("{executable} must be Python 3.10 or newer.");
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                last_error = format!("Could not check {executable}: {error}");
                continue;
            }
        }
        let output = std::process::Command::new(&executable)
            .args(&prefix)
            .arg(&script)
            .args(args)
            .env("PYTHONUTF8", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .output()
            .map_err(|error| format!("Could not start {executable}: {error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return Err(if !stderr.is_empty() { stderr } else if !stdout.is_empty() { stdout } else { format!("Cleaner exited with {}", output.status) });
        }
        return serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("Cleaner returned invalid JSON: {error}"));
    }
    Err(if last_error.is_empty() {
        "No compatible Python 3.10+ runtime was found. The Windows installer includes a private runtime; source checkouts need Python 3.10+ on PATH.".to_string()
    } else { last_error })
}

fn command_cleaner(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("help");
    let tail = &args[1..];
    let mut script_args = Vec::<String>::new();
    match action {
        "preview" | "plan" | "apply" => {
            let scope = option_value(tail, "--scope").unwrap_or("repository");
            let applying = action == "apply";
            if applying && option_value(tail, "--confirm") != Some("YES") {
                return Err("Cleanup is destructive. Supply --confirm YES only after reviewing a preview.".to_string());
            }
            match (scope, applying) {
                ("repository", false) | ("system", false) => {
                    script_args.push("plan".to_string());
                    script_args.extend(["--scope".to_string(), scope.to_string()]);
                }
                ("repository", true) | ("system", true) => {
                    script_args.push("apply".to_string());
                    script_args.extend(["--scope".to_string(), scope.to_string()]);
                    script_args.extend(["--confirm".to_string(), "YES".to_string()]);
                }
                ("remote", false) => script_args.push("remote-plan".to_string()),
                ("remote", true) => {
                    script_args.extend(["remote-clean".to_string(), "--confirm".to_string(), "YES".to_string(), "--push".to_string()]);
                }
                _ => return Err("Cleaner scope must be repository, system, or remote.".to_string()),
            }
            if scope == "repository" {
                let path = option_value(tail, "--path")
                    .or_else(|| positional(tail, 0))
                    .unwrap_or(".");
                script_args.extend(["--path".to_string(), path.to_string()]);
            }
            if scope == "remote" {
                let url = option_value(tail, "--url")
                    .or_else(|| positional(tail, 0))
                    .ok_or_else(|| "Remote cleaner requires --url <HTTPS-or-SSH-URL>.".to_string())?;
                script_args.extend(["--url".to_string(), url.to_string()]);
                if let Some(branch) = option_value(tail, "--branch") {
                    script_args.extend(["--branch".to_string(), branch.to_string()]);
                }
                if !tail.iter().any(|value| value == "--include-dependencies") {
                    script_args.push("--no-dependencies".to_string());
                }
                if tail.iter().any(|value| value == "--include-virtualenvs") {
                    script_args.push("--include-virtualenvs".to_string());
                }
            } else {
                if tail.iter().any(|value| value == "--include-dependencies") {
                    script_args.push("--include-dependencies".to_string());
                }
                if tail.iter().any(|value| value == "--include-virtualenvs") {
                    script_args.push("--include-virtualenvs".to_string());
                }
                if tail.iter().any(|value| value == "--include-windows-junk") {
                    script_args.push("--include-windows-junk".to_string());
                }
                if tail.iter().any(|value| value == "--include-tracked") {
                    script_args.push("--include-tracked".to_string());
                }
                if tail.iter().any(|value| value == "--no-build-caches") {
                    script_args.push("--no-build-caches".to_string());
                }
            }
        }
        "commit-clean" => {
            if !tail.iter().any(|value| value == "--yes") && option_value(tail, "--confirm") != Some("YES") {
                return Err("commit-clean changes the Git index. Review the operation and pass --yes to confirm.".to_string());
            }
            let path = option_value(tail, "--path").or_else(|| positional(tail, 0)).unwrap_or(".");
            script_args.extend(["commit-clean".to_string(), "--path".to_string(), path.to_string()]);
            if tail.iter().any(|value| value == "--no-dependencies") {
                script_args.push("--no-dependencies".to_string());
            }
        }
        "hook" => {
            let mode = tail.first().map(String::as_str).unwrap_or("help");
            let path = option_value(tail, "--path").or_else(|| positional(&tail[1..], 0)).unwrap_or(".");
            script_args.extend(["commit-hook".to_string(), "--path".to_string(), path.to_string()]);
            if matches!(mode, "disable" | "remove" | "uninstall") {
                script_args.push("--disable".to_string());
            } else if matches!(mode, "install" | "enable") {
                let script = cleaner_script_path()?;
                script_args.extend(["--script".to_string(), script.to_string_lossy().to_string()]);
            } else {
                return Err("Use 'gitm cleaner hook install|disable [PATH]'.".to_string());
            }
        }
        "--help" | "-h" | "help" => {
            println!("gitm cleaner preview [--scope repository|system|remote] [--path PATH] [--url URL] [options]\ngitm cleaner apply ... --confirm YES\ngitm cleaner commit-clean [PATH] --yes\ngitm cleaner hook install|disable [PATH]\n\nPreview never deletes. Apply requires the exact YES confirmation. Remote apply pushes a separate cleanup branch.");
            return Ok(());
        }
        other => return Err(format!("Unknown cleaner action '{other}'. Run 'gitm cleaner --help'.")),
    }

    let result = run_cleaner_helper(&script_args)?;
    println!("{}", serde_json::to_string_pretty(&result)
        .unwrap_or_else(|_| result.to_string()));
    Ok(())
}

fn command_cloud(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    let archive_root = option_value(args, "--archive-root");
    match action {
        "status" => {
            let root = archive_root.map(PathBuf::from).unwrap_or(default_archive_root()?);
            let info = archive_cloud_storage_info(&root)?;
            print_cloud_info(&info);
            Ok(())
        },
        "sync" => {
            let result = sync_archive_cloud_storage(archive_root)?;
            println!("Cloud archive synchronization: {result}");
            Ok(())
        }
        "configure" | "config" => {
            let config_path = option_value(args, "--file")
                .or_else(|| positional(args, 1))
                .ok_or_else(|| "cloud configure requires --file <provider.json>.".to_string())?;
            let contents = std::fs::read_to_string(config_path)
                .map_err(|error| format!("Could not read provider config {config_path}: {error}"))?;
            let info = configure_archive_cloud_storage(archive_root, &contents)?;
            print_cloud_info(&info);
            println!("Configuration saved. Run gitm cloud sync to test/publish the archive store.");
            Ok(())
        }
        "disable" => {
            let info = disable_archive_cloud_storage(archive_root)?;
            print_cloud_info(&info);
            Ok(())
        }
        "--help" | "-h" | "help" => {
            print_cloud_help();
            Ok(())
        }
        other => Err(format!("Unknown cloud action '{other}'. Run 'gitm cloud --help'.")),
    }
}

fn cloud_status_summary(root: &Path) -> Result<String, String> {
    let info = archive_cloud_storage_info(root)?;
    if !info.configured {
        return Ok(format!("Cloud storage not configured · {}", info.note));
    }
    let provider = info.provider.as_deref().unwrap_or("unknown");
    let target = info.target.as_deref().unwrap_or("configured");
    let credentials = if info.auth_environment_variables.is_empty() {
        "no credential variables required".to_string()
    } else {
        format!("credential variables: {}", info.auth_environment_variables.join(", "))
    };
    Ok(format!("{provider} · {target} · {credentials} · use Sync Cloud Archives to transfer"))
}

fn print_cloud_info(info: &gitmanager_archive::ArchiveCloudStorageInfo) {
    if !info.configured {
        println!("Cloud archive storage: not configured");
        println!("{}", info.note);
        return;
    }
    println!("Cloud archive storage: configured");
    println!("Provider: {}", info.provider.as_deref().unwrap_or("unknown"));
    println!("Target: {}", info.target.as_deref().unwrap_or("unknown"));
    println!("Namespace: {}", info.namespace.as_deref().unwrap_or("unknown"));
    println!("Bucket: {}", info.bucket.as_deref().unwrap_or("unknown"));
    if info.auth_environment_variables.is_empty() {
        println!("Authentication: no environment variables required");
    } else {
        println!("Required credential environment variables:");
        for name in &info.auth_environment_variables {
            println!("  {name}");
        }
    }
    println!("{}", info.note);
}

fn print_cloud_help() {
    println!(
        "gitm cloud — configure and synchronize archive object storage\n\
         Usage:\n\
           gitm cloud status [--archive-root PATH]\n\
           gitm cloud sync [--archive-root PATH]\n\
           gitm cloud configure --file provider.json [--archive-root PATH]\n\
           gitm cloud disable [--archive-root PATH]\n\
         \n\
         Provider configuration supports Cloud Node providers (S3, Supabase,\n\
         Azure Blob, Google Cloud Storage, and generic HTTPS). The JSON stores\n\
         environment-variable names only; put secret values in your OS environment.\n\
         Google Cloud Storage is not Google Drive. A Drive Desktop-synced folder\n\
         can be selected as the local archive path.\n"
    );
}

fn option_value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter().position(|value| value == key)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
        .or_else(|| args.iter().find_map(|value| value.strip_prefix(&format!("{key}="))))
}

fn positional(args: &[String], index: usize) -> Option<&str> {
    let mut found = 0usize;
    let mut cursor = 0usize;
    while cursor < args.len() {
        let value = &args[cursor];
        if value.starts_with('-') {
            if !value.contains('=') && cursor + 1 < args.len()
                && !args[cursor + 1].starts_with('-')
            {
                cursor += 2;
            } else {
                cursor += 1;
            }
            continue;
        }
        if found == index {
            return Some(value.as_str());
        }
        found += 1;
        cursor += 1;
    }
    None
}

fn command_help(command: &str) -> &'static str {
    match command {
        "backup" | "snapshot" => concat!(
            "gitm backup [PATH] --kind local|remote [--archive-root PATH]\n",
            "Save a complete Local or Remote repository restore point.\n",
            "Local includes working-tree changes; Remote also includes reachable Git history.\n",
        ),
        "backups" | "list" | "history" => concat!(
            "gitm backups [PATH] [--kind local|remote] [--archive-root PATH]\n",
            "List retained restore points (up to five per repository and archive type).\n",
        ),
        "restore" => concat!(
            "gitm restore [PATH] --id ID [--kind local|remote] [--to PATH] [--archive-root PATH] --yes\n",
            "Verify and restore a selected point. Existing destinations are preserved before replacement.\n",
            "Without --yes, no destination changes are made.\n",
        ),
        "scan" => concat!(
            "gitm scan [ROOT...] [--depth N] [--hidden] [--include-dependencies]\n",
            "Discover local repositories under supplied roots or common developer folders.\n",
        ),
        "inspect" => concat!(
            "gitm inspect [PATH]\n",
            "Show repository identity, author, refs, remotes and worktree state.\n",
        ),
        "update" => concat!(
            "gitm update check|pull [PATH]\n",
            "Check origin ahead/behind counts or fast-forward a clean worktree.\n",
            "Pull refuses dirty or diverged branches and never creates merge commits.\n",
        ),
        "status" => concat!(
            "gitm status [PATH]\n",
            "Show the current branch, HEAD and working-tree changes.\n",
        ),
        "log" | "history-commits" => concat!(
            "gitm log [PATH] [--limit N]\n",
            "Show recent commits (default 20, maximum 500).\n",
        ),
        "branch" | "branches" => concat!(
            "gitm branches [PATH]\n",
            "List local and remote branches and mark the current branch.\n",
        ),
        "remote" | "remotes" => concat!(
            "gitm remotes [PATH]\n",
            "Inspect remote names and credential-redacted fetch/push URLs.\n",
        ),
        "cleaner" => concat!(
            "gitm cleaner preview|apply|commit-clean|hook [options]\n",
            "Preview is read-only. Apply requires --confirm YES.\n",
            "Uses the packaged Python runtime when available and the same cleaner rules as the desktop.\n",
        ),
        "cloud" => concat!(
            "gitm cloud status|sync|configure|disable [options]\n",
            "Use status to inspect configuration, sync for an explicit network transfer,\n",
            "configure --file provider.json to set a provider, or disable to stop syncing.\n",
        ),
        "tui" => concat!(
            "gitm tui [--repo PATH]\n",
            "Open the keyboard-driven archive dashboard. Use arrows/WASD, Enter, Esc/Q,\n",
            "left/right in wide terminals, or click when SGR mouse is supported.\n",
        ),
        _ => "Unknown command. Run gitm --help to list supported commands.\n",
    }
}

fn print_command_help(command: &str) {
    println!("{}", command_help(command));
}

fn print_help() {
    println!("{}", concat!(
        "GitManager · gitm — native repository and archive toolkit\n",
        "Usage:\n",
        "  gitm                         Open the interactive TUI\n",
        "  gitm backup [PATH] --kind local|remote [--archive-root PATH]\n",
        "  gitm backups [PATH] [--kind local|remote] [--archive-root PATH]\n",
        "  gitm restore [PATH] --id ID [--kind local|remote] [--to PATH] [--archive-root PATH] --yes\n",
        "  gitm scan [ROOT...] [--depth N] [--hidden] [--include-dependencies]\n",
        "  gitm inspect [PATH]\n",
        "  gitm update check|pull [PATH]\n",
        "  gitm status [PATH]\n",
        "  gitm log [PATH] [--limit N]\n",
        "  gitm branches [PATH]\n",
        "  gitm remotes [PATH]\n",
        "  gitm cleaner preview|apply|commit-clean|hook [options]\n",
        "  gitm cloud status|sync|configure|disable [options]\n",
        "  gitm tui [--repo PATH]\n",
        "  gitm --help | --version\n\n",
        "Local Archive stores working files without .git. Remote Archive stores\n",
        "the Git repository metadata and working files. Secrets are excluded by\n",
        "default. Restore requires --yes before replacing an existing destination.\n",
    ));
}

fn run_tui(repository: PathBuf) -> Result<(), String> {
    let repository = repository.canonicalize()
        .map_err(|error| format!("Could not resolve repository directory: {error}"))?;
    let mut terminal = TerminalSession::enter()?;
    let mut screen = Screen::Menu;
    let mut selected = 0usize;
    let mut snapshots = Vec::<ArchiveSnapshot>::new();
    let mut status = "Ready · choose an archive action".to_string();
    let mut pending_restore: Option<ArchiveSnapshot> = None;

    draw(&mut terminal, &repository, screen, selected, &snapshots, &status, pending_restore.as_ref())?;
    loop {
        if !event::poll(Duration::from_millis(250)).map_err(|error| error.to_string())? {
            continue;
        }
        let incoming = event::read().map_err(|error| error.to_string())?;
        let key = match incoming {
            Event::Mouse(mouse) => {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    let width = terminal_width();
                    let row = usize::from(mouse.row);
                    match screen {
                        Screen::Menu => {
                            if two_column_menu(width) && (7..11).contains(&row) {
                                let item_row = row - 7;
                                let left_rows = MENU.len().div_ceil(2);
                                let right_column = usize::from(mouse.column) >= width / 2;
                                let candidate = if right_column { left_rows + item_row } else { item_row };
                                if candidate < MENU.len() {
                                    selected = candidate;
                                    status = format!("Selected {} · press Enter", MENU[selected]);
                                }
                            } else if !two_column_menu(width) && (7..14).contains(&row) {
                                selected = row - 7;
                                status = format!("Selected {} · press Enter", MENU[selected]);
                            }
                        }
                        Screen::Snapshots => {
                            let item_row = row.saturating_sub(7);
                            if row >= 7 && item_row < snapshots.len() {
                                selected = item_row;
                                status = format!("Selected restore point {} · press Enter or R", snapshots[selected].id);
                            }
                        }
                        Screen::ConfirmRestore => {}
                    }
                }
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    draw(&mut terminal, &repository, screen, selected, &snapshots, &status, pending_restore.as_ref())?;
                }
                continue;
            }
            Event::Key(key) => key,
            Event::Resize(_, _) => {
                draw(&mut terminal, &repository, screen, selected, &snapshots, &status, pending_restore.as_ref())?;
                continue;
            }
            _ => continue,
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match screen {
            Screen::Menu => match key.code {
                KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('W') => {
                    selected = move_menu_vertical(selected, -1, terminal_width());
                }
                KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('S') => {
                    selected = move_menu_vertical(selected, 1, terminal_width());
                }
                KeyCode::Left | KeyCode::Char('a') | KeyCode::Char('A') => {
                    selected = move_menu_horizontal(selected, false, terminal_width());
                }
                KeyCode::Right | KeyCode::Char('d') | KeyCode::Char('D') => {
                    selected = move_menu_horizontal(selected, true, terminal_width());
                }
                KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => break,
                KeyCode::Enter => match selected {
                    0 | 1 => {
                        let kind = if selected == 0 { "local" } else { "remote" };
                        status = format!("Capturing {kind} archive…");
                        draw(&mut terminal, &repository, screen, selected, &snapshots, &status, None)?;
                        match capture_repository(&repository.to_string_lossy(), None, kind) {
                            Ok(snapshot) => status = format!(
                                "Saved {} · {} files · {}",
                                snapshot.id, snapshot.file_count, human_bytes(snapshot.stored_bytes)
                            ),
                            Err(error) => status = format!("Capture failed: {error}"),
                        }
                    }
                    2 => {
                        snapshots = list_repository_archives(&repository.to_string_lossy(), None, None)?;
                        screen = Screen::Snapshots;
                        selected = 0;
                        status = if snapshots.is_empty() {
                            "No restore points yet. Create an archive first.".to_string()
                        } else {
                            format!("{} restore point(s) · Enter to inspect, R to restore", snapshots.len())
                        };
                    }
                    3 => status = format!("Archive store: {}", default_archive_root()?.display()),
                    4 => {
                        let root = default_archive_root()?;
                        status = match cloud_status_summary(&root) {
                            Ok(summary) => summary,
                            Err(error) => format!("Cloud status failed: {error}"),
                        };
                    }
                    5 => {
                        let root = default_archive_root()?;
                        status = match sync_archive_cloud_storage(Some(&root.to_string_lossy())) {
                            Ok(result) => format!("Cloud synchronization: {result}"),
                            Err(error) => format!("Cloud synchronization failed: {error}"),
                        };
                    }
                    _ => break,
                },
                _ => {}
            },
            Screen::Snapshots => match key.code {
                KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('W') if !snapshots.is_empty() => {
                    selected = (selected + snapshots.len() - 1) % snapshots.len();
                }
                KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('S') if !snapshots.is_empty() => {
                    selected = (selected + 1) % snapshots.len();
                }
                KeyCode::Enter | KeyCode::Char('r') | KeyCode::Char('R') if !snapshots.is_empty() => {
                    pending_restore = Some(snapshots[selected].clone());
                    screen = Screen::ConfirmRestore;
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    screen = Screen::Menu;
                    selected = 2;
                    pending_restore = None;
                }
                _ => {}
            },
            Screen::ConfirmRestore => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    if let Some(snapshot) = pending_restore.take() {
                        let kind = snapshot.kind.as_str();
                        status = format!("Restoring {}…", snapshot.id);
                        draw(&mut terminal, &repository, Screen::Menu, 2, &snapshots, &status, None)?;
                        match restore_repository_archive(
                            &repository.to_string_lossy(),
                            &repository.to_string_lossy(),
                            None,
                            kind,
                            &snapshot.id,
                            true,
                        ) {
                            Ok(result) => {
                                status = format!("Restored {} · previous copy: {}", result.snapshot.id,
                                    result.preserved_previous_path.unwrap_or_else(|| "not needed".to_string()));
                            }
                            Err(error) => status = format!("Restore failed: {error}"),
                        }
                    }
                    screen = Screen::Menu;
                    selected = 2;
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    pending_restore = None;
                    screen = Screen::Snapshots;
                }
                _ => {}
            },
        }
        draw(&mut terminal, &repository, screen, selected, &snapshots, &status, pending_restore.as_ref())?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Screen {
    Menu,
    Snapshots,
    ConfirmRestore,
}

struct TerminalSession {
    mouse_enabled: bool,
}

impl TerminalSession {
    fn enter() -> Result<Self, String> {
        terminal::enable_raw_mode().map_err(|error| format!("Could not enable terminal input: {error}"))?;
        let mut stdout = io::stdout();
        let mut mouse_enabled = env::var("TERM").ok().as_deref() != Some("dumb");
        if let Err(error) = execute!(stdout, EnterAlternateScreen, crossterm::cursor::Hide) {
            let _ = terminal::disable_raw_mode();
            return Err(format!("Could not enter TUI screen: {error}"));
        }
        if mouse_enabled && execute!(stdout, EnableMouseCapture).is_err() {
            // Mouse input is an enhancement, not a startup requirement. Some
            // legacy terminals reject SGR mouse mode while still supporting keys.
            let _ = execute!(stdout, DisableMouseCapture);
            mouse_enabled = false;
        }
        Ok(Self { mouse_enabled })
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        if self.mouse_enabled {
            let _ = execute!(stdout, DisableMouseCapture);
        }
        let _ = terminal::disable_raw_mode();
        let _ = execute!(stdout, crossterm::cursor::Show, LeaveAlternateScreen);
    }
}

fn draw(
    _terminal: &mut TerminalSession,
    repository: &Path,
    screen: Screen,
    selected: usize,
    snapshots: &[ArchiveSnapshot],
    status: &str,
    pending: Option<&ArchiveSnapshot>,
) -> Result<(), String> {
    let width = terminal_width();
    let unicode = env::var("GITM_ASCII").ok().as_deref() != Some("1")
        && env::var("TERM").ok().as_deref() != Some("dumb");
    let color = env::var_os("NO_COLOR").is_none()
        && env::var("FORCE_COLOR").ok().as_deref() != Some("0")
        && env::var("GITM_COLOR").ok().as_deref() != Some("0")
        && env::var("TERM").ok().as_deref() != Some("dumb");
    let left = if unicode { "╭" } else { "+" };
    let right = if unicode { "╮" } else { "+" };
    let bottom_left = if unicode { "╰" } else { "+" };
    let bottom_right = if unicode { "╯" } else { "+" };
    let horizontal = if unicode { "─" } else { "-" };
    let vertical = if unicode { "│" } else { "|" };
    let inner = width.saturating_sub(4);
    let mut rows = Vec::<String>::new();
    rows.push("GitManager · gitm".to_string());
    rows.push("Repository archive & recovery".to_string());
    rows.push(String::new());
    rows.push(format!("Repository: {}", repository.display()));
    rows.push(String::new());

    match screen {
        Screen::Menu => {
            rows.push("Choose an action".to_string());
            if two_column_menu(width) {
                let column_width = (inner.saturating_sub(2)) / 2;
                let left_rows = MENU.len().div_ceil(2);
                for row in 0..left_rows {
                    let left_index = row;
                    let right_index = row + left_rows;
                    let left = format!(
                        "{} [{}] {}",
                        if left_index == selected { if unicode { "❯" } else { ">" } } else { " " },
                        left_index + 1,
                        MENU[left_index],
                    );
                    let right = if right_index < MENU.len() {
                        format!(
                            "{} [{}] {}",
                            if right_index == selected { if unicode { "❯" } else { ">" } } else { " " },
                            right_index + 1,
                            MENU[right_index],
                        )
                    } else {
                        String::new()
                    };
                    rows.push(format!("{}  {}", pad_to_width(&clip(&left, column_width), column_width), clip(&right, column_width)));
                }
            } else {
                for (index, label) in MENU.iter().enumerate() {
                    rows.push(format!("{} [{}] {}", if index == selected { if unicode { "❯" } else { ">" } } else { " " }, index + 1, label));
                }
            }
        }
        Screen::Snapshots => {
            rows.push("Restore points · ↑/↓ move · Enter/R restore · Esc back".to_string());
            if snapshots.is_empty() {
                rows.push("No saved archives found.".to_string());
            } else {
                for (index, snapshot) in snapshots.iter().enumerate() {
                    rows.push(format!(
                        "{} {}  {:<6}  {}  {} files  {}",
                        if index == selected { if unicode { "❯" } else { ">" } } else { " " },
                        snapshot.id,
                        snapshot.kind.as_str(),
                        snapshot.branch,
                        snapshot.file_count,
                        human_bytes(snapshot.stored_bytes)
                    ));
                }
            }
        }
        Screen::ConfirmRestore => {
            rows.push("CONFIRM RESTORE".to_string());
            if let Some(snapshot) = pending {
                rows.push(format!("Archive: {} ({})", snapshot.id, snapshot.kind.as_str()));
                rows.push(format!("Destination: {}", repository.display()));
                rows.push("The current directory will be moved aside before restore.".to_string());
                rows.push(format!("Excluded secrets: {}", snapshot.excluded_paths.len()));
                rows.push(String::new());
                rows.push("Press Y to confirm replacement, N/Esc to cancel.".to_string());
            }
        }
    }
    rows.push(String::new());
    rows.push(format!("Status: {status}"));
    rows.push(if two_column_menu(width) {
        "Keys: ↑/↓ or W/S · ←/→ or A/D · Enter · Esc/Q · Click to select".to_string()
    } else {
        "Keys: ↑/↓ or W/S · Enter · Esc/Q · Click to select".to_string()
    });

    let mut stdout = io::stdout();
    queue!(stdout, crossterm::cursor::MoveTo(0, 0), Clear(ClearType::All))
        .map_err(|error| error.to_string())?;
    let top_title = " GitManager ";
    let top_fill = width.saturating_sub(top_title.len() + 2);
    let top = format!("{left}{horizontal}{top_title}{}{right}", horizontal.repeat(top_fill));
    if color {
        queue!(stdout, SetForegroundColor(Color::DarkGrey)).map_err(|error| error.to_string())?;
    }
    queue!(stdout, Print(top), Print("\r\n")).map_err(|error| error.to_string())?;
    if color {
        queue!(stdout, ResetColor).map_err(|error| error.to_string())?;
    }
    for row in rows {
        let clipped = clip(&row, inner);
        let padded = format!("{clipped:<inner$}");
        if color && (row.starts_with("Status:") || row == "CONFIRM RESTORE") {
            queue!(stdout, SetForegroundColor(Color::Cyan)).map_err(|error| error.to_string())?;
        } else if color && row.contains("❯") {
            queue!(stdout, SetForegroundColor(Color::Yellow)).map_err(|error| error.to_string())?;
        }
        queue!(stdout, Print(format!("{vertical} {padded} {vertical}\r\n")))
            .map_err(|error| error.to_string())?;
        if color {
            queue!(stdout, ResetColor).map_err(|error| error.to_string())?;
        }
    }
    let bottom = format!("{bottom_left}{}{bottom_right}", horizontal.repeat(width.saturating_sub(2)));
    if color {
        queue!(stdout, SetForegroundColor(Color::DarkGrey)).map_err(|error| error.to_string())?;
    }
    queue!(stdout, Print(bottom)).map_err(|error| error.to_string())?;
    if color {
        queue!(stdout, ResetColor).map_err(|error| error.to_string())?;
    }
    stdout.flush().map_err(|error| error.to_string())
}

fn clip(value: &str, max: usize) -> String {
    if UnicodeWidthStr::width(value) <= max {
        return value.to_string();
    }
    if max < 4 {
        let mut output = String::new();
        let mut width = 0usize;
        for character in value.chars() {
            let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
            if width + character_width > max {
                break;
            }
            output.push(character);
            width += character_width;
        }
        return output;
    }
    let limit = max - 3;
    let mut output = String::new();
    let mut width = 0usize;
    for character in value.chars() {
        let character_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + character_width > limit {
            break;
        }
        output.push(character);
        width += character_width;
    }
    output + "..."
}

fn pad_to_width(value: &str, width: usize) -> String {
    format!("{value}{}", " ".repeat(width.saturating_sub(UnicodeWidthStr::width(value))))
}

fn print_snapshot(snapshot: &ArchiveSnapshot) {
    println!("Saved {} archive {}", snapshot.kind.as_str(), snapshot.id);
    println!("Repository: {}", snapshot.repository_path);
    println!("Branch: {}", snapshot.branch);
    println!("Files: {} · source: {} · new blob bytes: {}",
        snapshot.file_count, human_bytes(snapshot.source_bytes), human_bytes(snapshot.stored_bytes));
    println!("SHA-256: {}", snapshot.manifest_sha256);
    println!("Location: {}", snapshot.manifest_logical_path);
    if !snapshot.excluded_paths.is_empty() {
        println!("Excluded secret/special paths: {}", snapshot.excluded_paths.len());
        for path in snapshot.excluded_paths.iter().take(12) {
            println!("  - {path}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{perform_fast_forward_update, positional, RemoteUpdateState};
    use git2::Repository;
    use std::path::Path;

    #[test]
    fn nested_help_flags_are_detected_before_command_execution() {
        assert!(super::has_command_help_flag(&[
            "update".to_string(), "pull".to_string(), "--help".to_string()
        ]));
        assert!(super::has_command_help_flag(&[
            "cloud".to_string(), "disable".to_string(), "-h".to_string()
        ]));
        assert!(super::has_command_help_flag(&[
            "cleaner".to_string(), "apply".to_string(), "--help".to_string()
        ]));
        assert!(!super::has_command_help_flag(&["backup".to_string(), ".".to_string()]));
    }

    #[test]
    fn command_help_uses_clean_line_breaks_for_all_commands() {
        for command in [
            "backup", "backups", "restore", "scan", "inspect", "update",
            "status", "log", "branches", "remotes", "cleaner", "cloud", "tui",
        ] {
            let help = super::command_help(command);
            assert!(!help.contains("\\\n"), "command help for {command} has a stray continuation slash");
            assert!(!help.is_empty());
        }
        assert!(super::command_help("update").contains("fast-forward"));
        assert!(super::command_help("cleaner").contains("Preview is read-only"));
    }

    #[test]
    fn native_fast_forward_moves_clean_worktree_to_fetched_commit() {
        let unique = format!(
            "gitm-fast-forward-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&root).unwrap();
        let repository = Repository::init(&root).unwrap();
        let signature = git2::Signature::now("GitManager Test", "gitm-test@example.invalid").unwrap();

        std::fs::write(root.join("README.md"), "first\n").unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("README.md")).unwrap();
        let first_tree_id = index.write_tree().unwrap();
        let first_tree = repository.find_tree(first_tree_id).unwrap();
        let first = repository.commit(
            Some("HEAD"), &signature, &signature, "first", &first_tree, &[]
        ).unwrap();
        drop(first_tree);

        std::fs::write(root.join("README.md"), "second\n").unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("README.md")).unwrap();
        let second_tree_id = index.write_tree().unwrap();
        let second_tree = repository.find_tree(second_tree_id).unwrap();
        let first_commit = repository.find_commit(first).unwrap();
        let second = repository.commit(
            Some("HEAD"), &signature, &signature, "second", &second_tree, &[&first_commit]
        ).unwrap();
        drop(first_commit);
        drop(second_tree);

        let state = RemoteUpdateState {
            branch: repository.head().unwrap().shorthand().unwrap().to_string(),
            local_oid: first,
            remote_oid: second,
            ahead: 0,
            behind: 1,
            clean: true,
        };
        perform_fast_forward_update(&root, &state).unwrap();
        assert_eq!(repository.head().unwrap().target(), Some(second));
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).unwrap().replace("\r\n", "\n"),
            "second\n"
        );
        drop(repository);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn native_fast_forward_refuses_dirty_or_diverged_state() {
        let unique = format!(
            "gitm-fast-forward-guard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&root).unwrap();
        let repository = Repository::init(&root).unwrap();
        let signature = git2::Signature::now("GitManager Test", "gitm-test@example.invalid").unwrap();
        let tree_id = repository.index().unwrap().write_tree().unwrap();
        let tree = repository.find_tree(tree_id).unwrap();
        let head = repository.commit(
            Some("HEAD"), &signature, &signature, "initial", &tree, &[]
        ).unwrap();
        drop(tree);
        let state = RemoteUpdateState {
            branch: repository.head().unwrap().shorthand().unwrap().to_string(),
            local_oid: head,
            remote_oid: head,
            ahead: 0,
            behind: 1,
            clean: false,
        };
        assert!(perform_fast_forward_update(&root, &state).is_err());
        let diverged = RemoteUpdateState { clean: true, ahead: 1, behind: 1, ..state };
        assert!(perform_fast_forward_update(&root, &diverged).is_err());
        assert_eq!(repository.head().unwrap().target(), Some(head));
        drop(repository);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn update_pull_help_promises_only_safe_fast_forward_behavior() {
        let help = super::command_help("update");
        assert!(help.contains("fast-forward"));
        assert!(help.contains("never creates merge commits"));
    }

    #[test]
    fn command_specific_help_documents_safe_restore_and_cloud_actions() {
        assert!(super::command_help("restore").contains("Without --yes"));
        assert!(super::command_help("cloud").contains("explicit network transfer"));
        assert!(super::command_help("backup").contains("reachable Git history"));
        assert!(super::command_help("scan").contains("Discover local repositories"));
        assert!(super::command_help("inspect").contains("repository identity"));
        assert!(super::command_help("update").contains("never creates merge commits"));
        assert!(super::command_help("cleaner").contains("Preview is read-only"));
        assert!(super::command_help("not-a-command").contains("Unknown command"));
    }

    #[test]
    fn terminal_clip_uses_display_width_for_wide_unicode() {
        assert_eq!(super::clip("界A", 3), "界A");
        assert_eq!(super::clip("界ABCD", 5), "界...");
        assert_eq!(super::pad_to_width("界A", 4), "界A ");
    }

    #[test]
    fn menu_moves_vertically_by_column_and_horizontally_by_row() {
        assert_eq!(super::move_menu_vertical(0, 1, 104), 1);
        assert_eq!(super::move_menu_vertical(1, -1, 104), 0);
        assert_eq!(super::move_menu_vertical(4, -1, 104), 6);
        assert_eq!(super::move_menu_horizontal(1, true, 104), 5);
        assert_eq!(super::move_menu_horizontal(3, true, 104), 3);
        assert_eq!(super::move_menu_horizontal(5, false, 104), 1);
    }

    #[test]
    fn remote_display_redacts_embedded_credentials_and_query_tokens() {
        assert_eq!(
            super::safe_remote_display("https://alice:secret@example.com/org/repo.git?token=hidden#frag"),
            "https://example.com/org/repo.git"
        );
        assert_eq!(
            super::safe_remote_display("alice@example.com:org/repo.git"),
            "alice@example.com:org/repo.git"
        );
        assert_eq!(
            super::safe_remote_display("alice:password@example.com:org/repo.git"),
            "git@example.com:org/repo.git"
        );
        assert_eq!(
            super::safe_remote_display("ssh://alice:password@example.com/org/repo.git"),
            "ssh://alice@example.com/org/repo.git"
        );
    }

    #[test]
    fn unknown_remote_schemes_do_not_echo_possible_credentials() {
        assert_eq!(
            super::safe_remote_display("custom://user:pass@example.com/path?token=hidden"),
            "custom://example.com/path"
        );
    }

    #[test]
    fn positional_arguments_skip_option_values() {
        let args = vec![
            "--kind".to_string(), "remote".to_string(),
            "--archive-root".to_string(), "D:/Backups".to_string(),
            "D:/Projects/App".to_string(),
        ];
        assert_eq!(positional(&args, 0), Some("D:/Projects/App"));
        assert_eq!(positional(&args, 1), None);
    }

    #[test]
    fn positional_arguments_keep_multiple_paths() {
        let args = vec!["source".to_string(), "--id".to_string(), "snapshot".to_string(), "destination".to_string()];
        assert_eq!(positional(&args, 0), Some("source"));
        assert_eq!(positional(&args, 1), Some("destination"));
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn detect_cli_provider(repo_path: &Path) -> &'static str {
	let output = std::process::Command::new("git")
		.args(["remote", "get-url", "origin"])
		.current_dir(repo_path)
		.output();
	if let Ok(out) = output {
		if out.status.success() {
			let url = String::from_utf8_lossy(&out.stdout).to_lowercase();
			if url.contains("gitlab") {
				return "gitlab";
			}
		}
	}
	if repo_path.join(".gitlab-ci.yml").is_file() {
		"gitlab"
	} else {
		"github"
	}
}

fn passthrough_cli(binary: &str, args: &[String], cwd: &Path) -> Result<(), String> {
	let status = std::process::Command::new(binary)
		.args(args)
		.current_dir(cwd)
		.status()
		.map_err(|err| format!("Could not run `{binary}` (is it installed on PATH?): {err}"))?;
	if status.success() {
		Ok(())
	} else {
		Err(format!("`{binary}` exited with status {status}."))
	}
}

/// Manages GitHub Actions (`gh`) or GitLab CI (`glab`) runs from the `gitm` CLI.
fn command_actions(args: &[String]) -> Result<(), String> {
	let cwd = env::current_dir().map_err(|err| err.to_string())?;
	let provider = detect_cli_provider(&cwd);
	let sub = args.first().map(String::as_str).unwrap_or("list");
	match sub {
		"--help" | "-h" | "help" => {
			println!("gitm actions [list | run <workflow> | logs <run-id>]");
			println!("Wraps `gh` (GitHub Actions) or `glab` (GitLab CI) for the current repository.");
			Ok(())
		}
		"list" => {
			if provider == "gitlab" {
				passthrough_cli("glab", &["ci".into(), "list".into()], &cwd)
			} else {
				passthrough_cli("gh", &["run".into(), "list".into(), "--limit".into(), "15".into()], &cwd)
			}
		}
		"run" => {
			let Some(target) = args.get(1) else {
				return Err("Usage: gitm actions run <workflow-file-or-branch>".to_string());
			};
			if provider == "gitlab" {
				passthrough_cli("glab", &["ci".into(), "run".into(), "--branch".into(), target.clone()], &cwd)
			} else {
				passthrough_cli("gh", &["workflow".into(), "run".into(), target.clone()], &cwd)
			}
		}
		"logs" => {
			let Some(run_id) = args.get(1) else {
				return Err("Usage: gitm actions logs <run-id>".to_string());
			};
			if provider == "gitlab" {
				passthrough_cli("glab", &["ci".into(), "get".into(), "-p".into(), run_id.clone()], &cwd)
			} else {
				passthrough_cli("gh", &["run".into(), "view".into(), run_id.clone(), "--log".into()], &cwd)
			}
		}
		other => Err(format!("Unknown actions subcommand '{other}'. Use list, run, or logs.")),
	}
}

/// Lists or creates GitHub/GitLab releases from the `gitm` CLI.
fn command_release(args: &[String]) -> Result<(), String> {
	let cwd = env::current_dir().map_err(|err| err.to_string())?;
	let provider = detect_cli_provider(&cwd);
	let sub = args.first().map(String::as_str).unwrap_or("list");
	match sub {
		"--help" | "-h" | "help" => {
			println!("gitm release [list | create <tag> [--title TITLE] [--notes NOTES]]");
			Ok(())
		}
		"list" => {
			if provider == "gitlab" {
				passthrough_cli("glab", &["release".into(), "list".into()], &cwd)
			} else {
				passthrough_cli("gh", &["release".into(), "list".into(), "--limit".into(), "15".into()], &cwd)
			}
		}
		"create" => {
			let Some(tag) = args.get(1) else {
				return Err("Usage: gitm release create <tag> [--title TITLE] [--notes NOTES]".to_string());
			};
			let title = option_value(&args[2..], "--title")
				.map(str::to_owned)
				.unwrap_or_else(|| tag.clone());
			let notes = option_value(&args[2..], "--notes")
				.map(str::to_owned)
				.unwrap_or_else(|| format!("Release {tag}"));
			if provider == "gitlab" {
				passthrough_cli(
					"glab",
					&["release".into(), "create".into(), tag.clone(), "--name".into(), title, "--notes".into(), notes],
					&cwd,
				)
			} else {
				passthrough_cli(
					"gh",
					&["release".into(), "create".into(), tag.clone(), "--title".into(), title, "--notes".into(), notes],
					&cwd,
				)
			}
		}
		other => Err(format!("Unknown release subcommand '{other}'. Use list or create.")),
	}
}

/// Clones a repository with live Git progress output.
/// Supports `github:owner/repo` and `gitlab:owner/repo` shorthands.
fn command_clone(args: &[String]) -> Result<(), String> {
	let Some(raw_target) = args.first() else {
		return Err("Usage: gitm clone <url|github:owner/repo|gitlab:owner/repo> [dest]".to_string());
	};
	if raw_target == "--help" || raw_target == "-h" {
		println!("gitm clone <url|github:owner/repo|gitlab:owner/repo> [dest]");
		return Ok(());
	}
	let url = if let Some(slug) = raw_target.strip_prefix("github:") {
		format!("https://github.com/{}.git", slug.trim().trim_end_matches(".git"))
	} else if let Some(slug) = raw_target.strip_prefix("gitlab:") {
		format!("https://gitlab.com/{}.git", slug.trim().trim_end_matches(".git"))
	} else {
		raw_target.clone()
	};
	let mut cmd_args = vec!["clone".to_string(), "--progress".to_string(), url];
	if let Some(dest) = args.get(1) {
		cmd_args.push(dest.clone());
	}
	let cwd = env::current_dir().map_err(|err| err.to_string())?;
	passthrough_cli("git", &cmd_args, &cwd)
}


/// Executes a CLI commit against a local Git repository (used by `gitm commit --cli`
/// or when GitManager UI is not installed alongside `gitm`).
fn command_commit(args: &[String]) -> Result<(), String> {
	let repo_path = option_value(args, "--repo")
		.map(str::to_owned)
		.unwrap_or_else(|| {
			env::current_dir()
				.map(|p| p.to_string_lossy().to_string())
				.unwrap_or_else(|_| ".".to_string())
		});
	let message = option_value(args, "-m")
		.or_else(|| option_value(args, "--message"))
		.map(str::trim)
		.filter(|m| !m.is_empty())
		.map(str::to_owned);
	let stage_all = args.iter().any(|a| a == "--all" || a == "-a");

	let repo = Repository::discover(&repo_path)
		.map_err(|error| format!("Could not open Git repository at '{repo_path}': {error}"))?;
	let workdir = repo
		.workdir()
		.map(|p| p.to_string_lossy().to_string())
		.unwrap_or_else(|| repo_path.clone());
	let repo_name = Path::new(&workdir)
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("repository")
		.to_string();

	if stage_all {
		let mut index = repo.index().map_err(|e| format!("Could not open Git index: {e}"))?;
		index
			.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
			.map_err(|e| format!("Could not stage modified files: {e}"))?;
		index.write().map_err(|e| format!("Could not write Git index: {e}"))?;
	}

	let Some(msg) = message else {
		let mut opts = StatusOptions::new();
		opts.include_untracked(true).recurse_untracked_dirs(true);
		let statuses = repo
			.statuses(Some(&mut opts))
			.map_err(|e| format!("Could not inspect repository status: {e}"))?;
		let mut staged = 0usize;
		let mut unstaged = 0usize;
		for entry in statuses.iter() {
			let st = entry.status();
			if st.is_index_new() || st.is_index_modified() || st.is_index_deleted() || st.is_index_renamed() {
				staged += 1;
			}
			if st.is_wt_new() || st.is_wt_modified() || st.is_wt_deleted() || st.is_wt_renamed() {
				unstaged += 1;
			}
		}
		println!("Repository: {repo_name} ({workdir})");
		println!("Staged: {staged} file(s) · Unstaged/Untracked: {unstaged} file(s)");
		println!("Tip: Pass `-m \"your message\"` (and optionally `-a` to stage all), or install GitManager UI alongside gitm to open the visual Commit Mini tool.");
		return Ok(());
	};

	let mut index = repo.index().map_err(|e| format!("Could not open Git index: {e}"))?;
	let tree_id = index.write_tree().map_err(|e| format!("Could not write tree from index: {e}"))?;
	let tree = repo.find_tree(tree_id).map_err(|e| format!("Could not load commit tree: {e}"))?;
	let sig = repo
		.signature()
		.or_else(|_| git2::Signature::now("GitManager", "gitmanager@local"))
		.map_err(|e| format!("Could not resolve Git author signature: {e}"))?;

	let parent_commits: Vec<git2::Commit<'_>> = match repo.head() {
		Ok(head) => match head.peel_to_commit() {
			Ok(commit) => vec![commit],
			Err(_) => Vec::new(),
		},
		Err(_) => Vec::new(),
	};
	let parent_refs: Vec<&git2::Commit<'_>> = parent_commits.iter().collect();

	let oid = repo
		.commit(Some("HEAD"), &sig, &sig, &msg, &tree, &parent_refs)
		.map_err(|e| format!("Could not create commit: {e}"))?;
	let short_sha: String = oid.to_string().chars().take(8).collect();
	let summary = msg.lines().next().unwrap_or(&msg).to_string();

	let _ = gitmanager_core::activity_log::record_activity(
		"commit",
		"completed",
		repo_name.clone(),
		Some(workdir.clone()),
		format!("Committed {short_sha} in {repo_name}"),
		summary.clone(),
		None,
		None,
	);

	println!("Committed {short_sha} — {summary}");
	Ok(())
}

/// Structured operational engine entry point invoked by `gitmanager.server`
/// (or external tools) so `core.exe` acts as the single HEAD of operation.
///
/// Reads a JSON task request either from `--stdin` or as the first positional argument
/// and emits a JSON response (`{"ok": true, ...}` or `{"ok": false, "error": "..."}`).
fn command_exec_task(args: &[String]) -> Result<(), String> {
	let raw_json = if args.iter().any(|a| a == "--stdin") {
		use std::io::Read;
		let mut buf = String::new();
		io::stdin()
			.read_to_string(&mut buf)
			.map_err(|e| format!("Could not read task JSON from stdin: {e}"))?;
		buf
	} else if let Some(val) = option_value(args, "--json") {
		val.to_string()
	} else if let Some(pos) = positional(args, 0) {
		pos.to_string()
	} else {
		return Err("Usage: core exec-task --stdin | --json '<payload>'".to_string());
	};

	let payload: serde_json::Value = serde_json::from_str(&raw_json)
		.map_err(|e| format!("Invalid task JSON payload: {e}"))?;
	let action = payload
		.get("action")
		.and_then(|v| v.as_str())
		.ok_or_else(|| "Task payload is missing required string field 'action'.".to_string())?;

	let outcome: Result<serde_json::Value, String> = match action {
		"ping" => Ok(serde_json::json!({
			"engine": "gitmanager-core",
			"version": env!("CARGO_PKG_VERSION"),
		})),
		"repo_query" => {
			let spec = payload
				.get("spec")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_query requires 'spec'.".to_string())?;
			let query = gitmanager_core::repo_ipc::RepoIpcQuery::parse_spec(spec)?;
			let resp = gitmanager_core::repo_ipc::execute_repo_ipc_query(&query)?;
			serde_json::to_value(resp).map_err(|e| e.to_string())
		}
		"archive_capture" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "archive_capture requires 'repo_path'.".to_string())?;
			let kind = payload.get("kind").and_then(|v| v.as_str()).unwrap_or("local");
			let archive_root = payload.get("archive_root").and_then(|v| v.as_str());
			let snapshot = capture_repository(repo_path, archive_root, kind)?;
			serde_json::to_value(snapshot).map_err(|e| e.to_string())
		}
		"git_op" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "git_op requires 'repo_path'.".to_string())?;
			let op = payload
				.get("op")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "git_op requires 'op' (fetch|pull|push).".to_string())?;
			let git_args: Vec<&str> = match op {
				"fetch" => vec!["fetch", "--all", "--prune"],
				"pull" => vec!["pull", "--ff-only"],
				"push" => vec!["push"],
				other => return Err(format!("Unsupported git_op '{other}'.")),
			};
			let output = std::process::Command::new("git")
				.current_dir(repo_path)
				.args(&git_args)
				.output()
				.map_err(|e| format!("Failed to run git {op}: {e}"))?;
			let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
			let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
			if !output.status.success() {
				Err(if stderr.is_empty() { format!("git {op} failed") } else { stderr })
			} else {
				Ok(serde_json::json!({
					"op": op,
					"repo_path": repo_path,
					"stdout": stdout,
					"stderr": stderr,
				}))
			}
		}
		"switch_branch" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "switch_branch requires 'repo_path'.".to_string())?;
			let branch = payload
				.get("branch")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "switch_branch requires 'branch'.".to_string())?;
			let output = std::process::Command::new("git")
				.current_dir(repo_path)
				.args(["checkout", branch])
				.output()
				.map_err(|e| format!("Failed to switch branch: {e}"))?;
			if !output.status.success() {
				let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
				Err(if stderr.is_empty() { format!("git checkout {branch} failed") } else { stderr })
			} else {
				Ok(serde_json::json!({
					"repo_path": repo_path,
					"branch": branch,
				}))
			}
		}
		"worktree_status" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "worktree_status requires 'repo_path'.".to_string())?;
			let repo = Repository::discover(repo_path)
				.map_err(|e| format!("Could not open Git repository: {e}"))?;
			let workdir = repo
				.workdir()
				.map(|p| p.to_path_buf())
				.unwrap_or_else(|| PathBuf::from(repo_path));
			let repo_name = workdir
				.file_name()
				.and_then(|n| n.to_str())
				.unwrap_or("repository")
				.to_string();
			let branch = std::process::Command::new("git")
				.current_dir(&workdir)
				.args(["rev-parse", "--abbrev-ref", "HEAD"])
				.output()
				.ok()
				.filter(|o| o.status.success())
				.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
				.filter(|s| !s.is_empty())
				.unwrap_or_else(|| "HEAD".to_string());

			let mut opts = StatusOptions::new();
			opts.include_untracked(true)
				.recurse_untracked_dirs(true)
				.renames_head_to_index(true);
			let statuses = repo
				.statuses(Some(&mut opts))
				.map_err(|e| format!("Could not read repository status: {e}"))?;

			let mut staged_entries = Vec::new();
			let mut unstaged_entries = Vec::new();
			for entry in statuses.iter() {
				let Some(path) = entry.path().map(str::to_string) else {
					continue;
				};
				let st = entry.status();
				if st.is_index_new() || st.is_index_modified() || st.is_index_deleted() || st.is_index_renamed() {
					let code = if st.is_index_new() { "A" } else if st.is_index_deleted() { "D" } else if st.is_index_renamed() { "R" } else { "M" };
					staged_entries.push(serde_json::json!({ "path": path, "code": code, "staged": true }));
				}
				if st.is_wt_new() || st.is_wt_modified() || st.is_wt_deleted() || st.is_wt_renamed() {
					let code = if st.is_wt_new() { "U" } else if st.is_wt_deleted() { "D" } else if st.is_wt_renamed() { "R" } else { "M" };
					unstaged_entries.push(serde_json::json!({ "path": path, "code": code, "staged": false }));
				}
			}
			staged_entries.extend(unstaged_entries);
			Ok(serde_json::json!({
				"repo_name": repo_name,
				"branch": branch,
				"entries": staged_entries,
			}))
		}
		"file_diff" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "file_diff requires 'repo_path'.".to_string())?;
			let rel_path = payload
				.get("path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "file_diff requires 'path'.".to_string())?;
			let staged = payload.get("staged").and_then(|v| v.as_bool()).unwrap_or(false);
			let mut git_args = vec!["diff"];
			if staged {
				git_args.push("--cached");
			}
			git_args.push("--");
			git_args.push(rel_path);
			let mut lines: Vec<String> = Vec::new();
			if let Ok(output) = std::process::Command::new("git")
				.current_dir(repo_path)
				.args(&git_args)
				.output()
			{
				let text = String::from_utf8_lossy(&output.stdout);
				if !text.trim().is_empty() {
					lines = text.lines().take(200).map(str::to_string).collect();
				}
			}
			if lines.is_empty() {
				let full = Path::new(repo_path).join(rel_path);
				if let Ok(content) = std::fs::read_to_string(&full) {
					lines = content.lines().take(120).map(|l| format!("+{l}")).collect();
				}
			}
			Ok(serde_json::json!({ "lines": lines }))
		}
		"stage_file" | "unstage_file" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "stage/unstage requires 'repo_path'.".to_string())?;
			let rel_path = payload
				.get("path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "stage/unstage requires 'path'.".to_string())?;
			let output = if action == "stage_file" {
				std::process::Command::new("git")
					.current_dir(repo_path)
					.args(["add", "--", rel_path])
					.output()
			} else {
				std::process::Command::new("git")
					.current_dir(repo_path)
					.args(["reset", "HEAD", "--", rel_path])
					.output()
			}
			.map_err(|e| format!("Failed running git: {e}"))?;
			if !output.status.success() {
				let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
				Err(if stderr.is_empty() { format!("{action} failed for {rel_path}") } else { stderr })
			} else {
				Ok(serde_json::json!({ "path": rel_path, "action": action }))
			}
		}
		"stage_all" | "unstage_all" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "stage_all/unstage_all requires 'repo_path'.".to_string())?;
			let output = if action == "stage_all" {
				std::process::Command::new("git")
					.current_dir(repo_path)
					.args(["add", "-A"])
					.output()
			} else {
				std::process::Command::new("git")
					.current_dir(repo_path)
					.args(["reset", "HEAD"])
					.output()
			}
			.map_err(|e| format!("Failed running git: {e}"))?;
			if !output.status.success() {
				let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
				Err(if stderr.is_empty() { format!("{action} failed") } else { stderr })
			} else {
				Ok(serde_json::json!({ "action": action }))
			}
		}
		"commit" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "commit requires 'repo_path'.".to_string())?;
			let message = payload
				.get("message")
				.and_then(|v| v.as_str())
				.map(str::trim)
				.filter(|m| !m.is_empty())
				.ok_or_else(|| "Commit message cannot be empty.".to_string())?;
			let push = payload.get("push").and_then(|v| v.as_bool()).unwrap_or(false);
			let output = std::process::Command::new("git")
				.current_dir(repo_path)
				.args(["commit", "-m", message])
				.output()
				.map_err(|e| format!("Failed running git commit: {e}"))?;
			if !output.status.success() {
				let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
				let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
				return Err(if !stderr.is_empty() { stderr } else { stdout });
			}
			let short_sha = std::process::Command::new("git")
				.current_dir(repo_path)
				.args(["rev-parse", "--short=8", "HEAD"])
				.output()
				.ok()
				.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
				.filter(|s| !s.is_empty())
				.unwrap_or_else(|| "HEAD".to_string());
			let summary = message.lines().next().unwrap_or(message).to_string();
			let repo_name = Path::new(repo_path)
				.file_name()
				.and_then(|n| n.to_str())
				.unwrap_or("repository")
				.to_string();
			let _ = gitmanager_core::activity_log::record_activity(
				"commit",
				"completed",
				repo_name.clone(),
				Some(repo_path.to_string()),
				format!("Committed {short_sha} in {repo_name}"),
				summary.clone(),
				None,
				None,
			);
			let mut pushed = false;
			if push {
				let push_out = std::process::Command::new("git")
					.current_dir(repo_path)
					.args(["push"])
					.output()
					.map_err(|e| format!("Committed {short_sha}, but push failed: {e}"))?;
				if !push_out.status.success() {
					let stderr = String::from_utf8_lossy(&push_out.stderr).trim().to_string();
					return Err(format!("Committed {short_sha}, push failed: {stderr}"));
				}
				pushed = true;
			}
			Ok(serde_json::json!({
				"sha": short_sha,
				"summary": summary,
				"pushed": pushed,
			}))
		}
		"accounts_snapshot" => {
			let hosts: Vec<String> = payload
				.get("hosts")
				.and_then(|v| v.as_array())
				.map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
				.unwrap_or_default();
			let snap = gitmanager_core::provider_access::probe_accounts_environment(&hosts);
			serde_json::to_value(snap).map_err(|e| e.to_string())
		}
		"accounts_install_cli" => {
			let tool = payload
				.get("tool")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "accounts_install_cli requires 'tool' (gh|glab).".to_string())?;
			let msg = gitmanager_core::provider_access::install_provider_cli(tool)?;
			Ok(serde_json::json!({ "message": msg }))
		}
		"accounts_install_linux_keyring" => {
			let msg = gitmanager_core::provider_access::install_linux_secret_service()?;
			Ok(serde_json::json!({ "message": msg }))
		}
		"accounts_save_token" => {
			let provider = payload.get("provider").and_then(|v| v.as_str()).unwrap_or("");
			let host = payload.get("host").and_then(|v| v.as_str()).unwrap_or("");
			let username = payload.get("username").and_then(|v| v.as_str()).unwrap_or("");
			let token = payload.get("token").and_then(|v| v.as_str()).unwrap_or("");
			let policies = gitmanager_core::provider_access::connect_token_account(
				provider, host, username, token,
			)?;
			serde_json::to_value(policies).map_err(|e| e.to_string())
		}
		"accounts_delete_token" => {
			let provider = payload.get("provider").and_then(|v| v.as_str()).unwrap_or("");
			let host = payload.get("host").and_then(|v| v.as_str()).unwrap_or("");
			let policies = gitmanager_core::provider_access::remove_access_policy(provider, host)?;
			serde_json::to_value(policies).map_err(|e| e.to_string())
		}
		"repo_actions_snapshot" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_actions_snapshot requires 'repo_path'.".to_string())?;
			let snap = gitmanager_core::repo_actions::load_repo_actions(repo_path);
			serde_json::to_value(snap).map_err(|e| e.to_string())
		}
		"repo_dispatch_workflow" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_dispatch_workflow requires 'repo_path'.".to_string())?;
			let workflow = payload
				.get("workflow")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_dispatch_workflow requires 'workflow'.".to_string())?;
			let git_ref = payload.get("ref").and_then(|v| v.as_str());
			let inputs: Vec<(String, String)> = payload
				.get("inputs")
				.and_then(|v| v.as_object())
				.map(|obj| {
					obj.iter()
						.map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
						.collect()
				})
				.unwrap_or_default();
			let msg = gitmanager_core::repo_actions::dispatch_workflow(repo_path, workflow, git_ref, &inputs)?;
			Ok(serde_json::json!({ "message": msg }))
		}
		"repo_rerun_workflow" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_rerun_workflow requires 'repo_path'.".to_string())?;
			let run_id = payload
				.get("run_id")
				.and_then(|v| v.as_u64())
				.ok_or_else(|| "repo_rerun_workflow requires numeric 'run_id'.".to_string())?;
			let failed_only = payload.get("failed_only").and_then(|v| v.as_bool()).unwrap_or(false);
			let msg = gitmanager_core::repo_actions::rerun_workflow_run(repo_path, run_id, failed_only)?;
			Ok(serde_json::json!({ "message": msg }))
		}
		"repo_update_remote_settings" => {
			let repo_path = payload
				.get("repo_path")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_update_remote_settings requires 'repo_path'.".to_string())?;
			let full_name = payload
				.get("full_name")
				.and_then(|v| v.as_str())
				.ok_or_else(|| "repo_update_remote_settings requires 'full_name'.".to_string())?;
			let patch: gitmanager_core::repo_actions::RemoteRepoSettingsPatch = payload
				.get("patch")
				.cloned()
				.ok_or_else(|| "repo_update_remote_settings requires 'patch'.".to_string())
				.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))?;
			let msg = gitmanager_core::repo_actions::update_github_repo_settings(repo_path, full_name, &patch)?;
			Ok(serde_json::json!({ "message": msg }))
		}
		other => Err(format!("Unknown core exec-task action '{other}'.")),
	};

	match outcome {
		Ok(data) => {
			let out = serde_json::json!({ "ok": true, "data": data });
			println!("{out}");
			Ok(())
		}
		Err(err) => {
			let out = serde_json::json!({ "ok": false, "error": err });
			println!("{out}");
			Err(err)
		}
	}
}
