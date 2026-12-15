//! Activity-gated filesystem watcher for `gitmanager.server`.
//!
//! Unlike `core.exe` (which is strictly a one-shot task executor and never
//! watches directories), `gitmanager.server` owns workspace indexing. To avoid
//! unnecessary filesystem watcher overhead when the developer is doing
//! unrelated work (e.g. watching videos in a browser), this watcher only
//! attaches `notify` handles while an external process is actively using a
//! path under one of the configured workspace roots, and drops the watcher
//! automatically once the workspace goes idle.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const IDLE_COOLDOWN: Duration = Duration::from_secs(90);
const REINDEX_DEBOUNCE: Duration = Duration::from_secs(2);
#[cfg(not(target_os = "linux"))]
const PROCESS_PROBE_INTERVAL: Duration = Duration::from_secs(20);

/// Activity-gated workspace watcher hosted exclusively by `gitmanager.server`.
pub struct ActivityGatedWorkspaceWatcher {
	watcher: Option<RecommendedWatcher>,
	watched_roots: Vec<PathBuf>,
	dirty_flag: Arc<AtomicBool>,
	last_event_at: Arc<Mutex<Option<Instant>>>,
	last_activity_at: Option<Instant>,
	#[cfg(not(target_os = "linux"))]
	last_process_probe: Option<Instant>,
	#[cfg(not(target_os = "linux"))]
	last_process_probe_result: bool,
	known_mtimes: HashSet<(PathBuf, u64)>,
}

impl Default for ActivityGatedWorkspaceWatcher {
	fn default() -> Self {
		Self::new()
	}
}

impl ActivityGatedWorkspaceWatcher {
	pub fn new() -> Self {
		Self {
			watcher: None,
			watched_roots: Vec::new(),
			dirty_flag: Arc::new(AtomicBool::new(false)),
			last_event_at: Arc::new(Mutex::new(None)),
			last_activity_at: None,
			#[cfg(not(target_os = "linux"))]
			last_process_probe: None,
			#[cfg(not(target_os = "linux"))]
			last_process_probe_result: false,
			known_mtimes: HashSet::new(),
		}
	}

	/// Returns true when the OS filesystem watcher is currently attached.
	pub fn is_watching(&self) -> bool {
		self.watcher.is_some()
	}

	/// Stops and drops the underlying OS filesystem watcher immediately.
	pub fn stop(&mut self) {
		if self.watcher.take().is_some() {
			self.watched_roots.clear();
			eprintln!("GitManager core server: workspace watcher paused (no active process using workspace).");
		}
	}

	/// Evaluates whether any external process is currently using files or
	/// directories under `scan_roots`. Attaches the `notify` watcher only while
	/// active, and detaches it once idle beyond `IDLE_COOLDOWN`.
	pub fn sync_activity(&mut self, scan_roots: &[String], repo_paths: &[String]) {
		let roots: Vec<PathBuf> = scan_roots
			.iter()
			.map(PathBuf::from)
			.filter(|p| p.is_dir())
			.map(canonicalize_or_original)
			.collect();

		if roots.is_empty() {
			self.stop();
			return;
		}

		let in_use_by_process = self.detect_external_process_usage(&roots);
		let touched_recently = self.detect_recent_git_metadata_change(&roots, repo_paths);

		if in_use_by_process || touched_recently {
			self.last_activity_at = Some(Instant::now());
			if touched_recently {
				self.dirty_flag.store(true, Ordering::Release);
				if let Ok(mut guard) = self.last_event_at.lock() {
					*guard = Some(Instant::now());
				}
			}
			self.ensure_watching(&roots, repo_paths);
			return;
		}

		// No active process using any root right now. Keep the watcher alive
		// only during the short cooldown after the last observed activity.
		let still_warm = self
			.last_activity_at
			.map(|t| t.elapsed() < IDLE_COOLDOWN)
			.unwrap_or(false);
		if !still_warm {
			self.stop();
		}
	}

	/// Returns true when a debounced filesystem change is ready to trigger a re-index.
	pub fn has_pending_reindex(&self) -> bool {
		if !self.dirty_flag.load(Ordering::Acquire) {
			return false;
		}
		let ready = self
			.last_event_at
			.lock()
			.ok()
			.and_then(|g| *g)
			.map(|t| t.elapsed() >= REINDEX_DEBOUNCE)
			.unwrap_or(true);
		ready
	}

	/// Consumes the pending re-index signal if the debounce window has elapsed.
	pub fn take_pending_reindex(&self) -> bool {
		if !self.has_pending_reindex() {
			return false;
		}
		self.dirty_flag.swap(false, Ordering::AcqRel)
	}

	fn ensure_watching(&mut self, roots: &[PathBuf], repo_paths: &[String]) {
		let mut desired_targets = roots.to_vec();
		for repo in repo_paths.iter().take(64) {
			let git_dir = Path::new(repo).join(".git");
			if git_dir.is_dir() {
				desired_targets.push(canonicalize_or_original(git_dir));
			}
		}
		desired_targets.sort();
		desired_targets.dedup();

		if self.watcher.is_some() && self.watched_roots == desired_targets {
			return;
		}

		let dirty = Arc::clone(&self.dirty_flag);
		let last_event = Arc::clone(&self.last_event_at);

		let watcher_result = notify::recommended_watcher(move |res: notify::Result<Event>| {
			let Ok(event) = res else {
				return;
			};
			if !is_relevant_workspace_event(&event) {
				return;
			}
			dirty.store(true, Ordering::Release);
			if let Ok(mut guard) = last_event.lock() {
				*guard = Some(Instant::now());
			}
		});

		let Ok(mut watcher) = watcher_result else {
			return;
		};

		let mut attached = Vec::new();
		for target in desired_targets {
			if watcher.watch(&target, RecursiveMode::NonRecursive).is_ok() {
				attached.push(target);
			}
		}

		if attached.is_empty() {
			return;
		}

		if self.watcher.is_none() {
			eprintln!(
				"GitManager core server: workspace watcher active ({} target(s) in use).",
				attached.len()
			);
		}
		self.watcher = Some(watcher);
		self.watched_roots = attached;
	}

	/// Lightweight check of `.git/HEAD`, `.git/index`, and root directory mtimes
	/// to catch external Git CLI or IDE activity with zero OS watcher handles.
	fn detect_recent_git_metadata_change(
		&mut self,
		roots: &[PathBuf],
		repo_paths: &[String],
	) -> bool {
		let mut current_snapshot = HashSet::new();
		for root in roots {
			if let Some(ts) = path_mtime_secs(root) {
				current_snapshot.insert((root.clone(), ts));
			}
		}
		for repo in repo_paths.iter().take(128) {
			let repo_p = Path::new(repo);
			for rel in [".git/HEAD", ".git/index"] {
				let target = repo_p.join(rel);
				if let Some(ts) = path_mtime_secs(&target) {
					current_snapshot.insert((target, ts));
				}
			}
		}

		if self.known_mtimes.is_empty() {
			self.known_mtimes = current_snapshot;
			return false;
		}

		let changed = current_snapshot != self.known_mtimes;
		if changed {
			self.known_mtimes = current_snapshot;
		}
		changed
	}

	fn detect_external_process_usage(&mut self, roots: &[PathBuf]) -> bool {
		#[cfg(target_os = "linux")]
		{
			linux_external_process_uses_roots(roots)
		}
		#[cfg(not(target_os = "linux"))]
		{
			let should_probe = self
				.last_process_probe
				.map(|t| t.elapsed() >= PROCESS_PROBE_INTERVAL)
				.unwrap_or(true);
			if should_probe {
				self.last_process_probe = Some(Instant::now());
				self.last_process_probe_result = non_linux_external_process_uses_roots(roots);
			}
			self.last_process_probe_result
		}
	}
}

fn is_relevant_workspace_event(event: &Event) -> bool {
	matches!(
		event.kind,
		EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
	)
}

fn canonicalize_or_original(path: PathBuf) -> PathBuf {
	fs::canonicalize(&path).unwrap_or(path)
}

fn path_mtime_secs(path: &Path) -> Option<u64> {
	fs::metadata(path)
		.ok()?
		.modified()
		.ok()?
		.duration_since(SystemTime::UNIX_EPOCH)
		.ok()
		.map(|d| d.as_secs())
}

/// On Linux, inspects `/proc/<pid>/cwd` and `/proc/<pid>/fd/*` (excluding this
/// server process) to see if any external process is currently inside or holding
/// an open file handle under `roots`.
#[cfg(target_os = "linux")]
fn linux_external_process_uses_roots(roots: &[PathBuf]) -> bool {
	let self_pid = std::process::id();
	let Ok(proc_entries) = fs::read_dir("/proc") else {
		return false;
	};

	for entry in proc_entries.flatten() {
		let name = entry.file_name();
		let Some(pid_str) = name.to_str() else {
			continue;
		};
		let Ok(pid) = pid_str.parse::<u32>() else {
			continue;
		};
		if pid == self_pid {
			continue;
		}
		let proc_dir = entry.path();
		if let Ok(cwd) = fs::read_link(proc_dir.join("cwd")) {
			if roots.iter().any(|root| cwd.starts_with(root)) {
				return true;
			}
		}
		if let Ok(fds) = fs::read_dir(proc_dir.join("fd")) {
			for fd_entry in fds.flatten().take(48) {
				if let Ok(target) = fs::read_link(fd_entry.path()) {
					if roots.iter().any(|root| target.starts_with(root)) {
						return true;
					}
				}
			}
		}
	}
	false
}

/// On Windows/macOS, checks whether any external process command line references
/// one of the configured workspace roots (without spawning visible windows).
#[cfg(not(target_os = "linux"))]
fn non_linux_external_process_uses_roots(roots: &[PathBuf]) -> bool {
	let self_pid = std::process::id();
	let lower_roots: Vec<String> = roots
		.iter()
		.map(|r| r.to_string_lossy().to_ascii_lowercase())
		.collect();

	#[cfg(windows)]
	{
		let script = format!(
			"$procs = Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {{ $_.ProcessId -ne {self_pid} -and $_.CommandLine }}; foreach ($p in $procs) {{ $p.CommandLine }}"
		);
		let Ok(output) = crate::process_utils::hidden_command("powershell")
			.args(["-NoProfile", "-NonInteractive", "-Command", &script])
			.output()
		else {
			return false;
		};
		if !output.status.success() {
			return false;
		}
		let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
		return lower_roots.iter().any(|root| stdout.contains(root));
	}

	#[cfg(not(windows))]
	{
		let _ = (self_pid, lower_roots);
		false
	}
}
