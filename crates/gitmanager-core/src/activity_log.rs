//! Persistent server-side activity logging (`activity.log` & `activity-detail.log`).
//!
//! Every background Git task, repository operation, scan, or pull-request event
//! gets a unique `activity_id` (`ACT-<epoch_ms>-<seq>`). A concise single-line
//! index is appended to `log/activity.log` while the full structured record is
//! appended as JSONL to `log/activity-detail.log` for drill-down inspection in
//! the Activity view.

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::storage::data_dir;

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_RECENT_LINES: usize = 400;

static ACTIVITY_SEQ: AtomicU64 = AtomicU64::new(1);
static LOG_WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Structured record persisted to `activity-detail.log` and indexed in `activity.log`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityLogRecord {
	pub activity_id: String,
	pub timestamp_ms: u64,
	pub kind: String,
	pub status: String,
	pub repository: String,
	#[serde(default)]
	pub disk_path: Option<String>,
	pub title: String,
	pub summary: String,
	#[serde(default)]
	pub details: Option<String>,
	#[serde(default)]
	pub url: Option<String>,
}

/// Returns the canonical log directory (`.../data/GitManager/log`).
pub fn activity_log_dir() -> Result<PathBuf, String> {
	let dir = data_dir()?.join("log");
	fs::create_dir_all(&dir)
		.map_err(|error| format!("Could not create GitManager log directory: {error}"))?;
	Ok(dir)
}

/// Path to the concise single-line `activity.log`.
pub fn activity_log_path() -> Result<PathBuf, String> {
	Ok(activity_log_dir()?.join("activity.log"))
}

/// Path to the structured JSONL `activity-detail.log`.
pub fn activity_detail_log_path() -> Result<PathBuf, String> {
	Ok(activity_log_dir()?.join("activity-detail.log"))
}

fn now_unix_ms() -> u64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map(|d| d.as_millis() as u64)
		.unwrap_or(0)
}

fn next_activity_id(timestamp_ms: u64) -> String {
	let seq = ACTIVITY_SEQ.fetch_add(1, Ordering::Relaxed);
	format!("ACT-{timestamp_ms}-{seq}")
}

fn sanitize_line(text: &str) -> String {
	text.replace(['\r', '\n'], " ").trim().to_string()
}

fn trim_file_if_oversized(path: &PathBuf) {
	let Ok(meta) = fs::metadata(path) else {
		return;
	};
	if meta.len() <= MAX_LOG_BYTES {
		return;
	}
	let Ok(content) = fs::read_to_string(path) else {
		return;
	};
	let lines: Vec<&str> = content.lines().collect();
	if lines.len() <= KEEP_RECENT_LINES {
		return;
	}
	let kept = lines[lines.len() - KEEP_RECENT_LINES..].join("\n") + "\n";
	let _ = fs::write(path, kept);
}

/// Appends an activity event to both `activity.log` and `activity-detail.log`.
#[allow(clippy::too_many_arguments)]
pub fn record_activity(
	kind: impl Into<String>,
	status: impl Into<String>,
	repository: impl Into<String>,
	disk_path: Option<String>,
	title: impl Into<String>,
	summary: impl Into<String>,
	details: Option<String>,
	url: Option<String>,
) -> Result<ActivityLogRecord, String> {
	let timestamp_ms = now_unix_ms();
	let activity_id = next_activity_id(timestamp_ms);
	let record = ActivityLogRecord {
		activity_id: activity_id.clone(),
		timestamp_ms,
		kind: sanitize_line(&kind.into()),
		status: sanitize_line(&status.into()),
		repository: sanitize_line(&repository.into()),
		disk_path,
		title: sanitize_line(&title.into()),
		summary: sanitize_line(&summary.into()),
		details,
		url,
	};

	let summary_path = activity_log_path()?;
	let detail_path = activity_detail_log_path()?;
	let summary_line = format!(
		"[{}] [{}] [{}] [{}] [{}] {} — {}\n",
		record.timestamp_ms,
		record.activity_id,
		record.kind,
		record.status,
		record.repository,
		record.title,
		record.summary
	);
	let detail_line = serde_json::to_string(&record)
		.map_err(|error| format!("Could not serialize activity detail record: {error}"))?
		+ "\n";

	let _guard = LOG_WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
	trim_file_if_oversized(&summary_path);
	trim_file_if_oversized(&detail_path);

	if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&summary_path) {
		let _ = file.write_all(summary_line.as_bytes());
	}
	let mut detail_file = OpenOptions::new()
		.create(true)
		.append(true)
		.open(&detail_path)
		.map_err(|error| format!("Could not open activity-detail.log: {error}"))?;
	detail_file
		.write_all(detail_line.as_bytes())
		.map_err(|error| format!("Could not write activity-detail.log: {error}"))?;

	Ok(record)
}

/// Loads up to `limit` most recent records from `activity-detail.log` (newest first).
pub fn load_recent_activity(limit: usize) -> Result<Vec<ActivityLogRecord>, String> {
	let path = activity_detail_log_path()?;
	if !path.is_file() {
		return Ok(Vec::new());
	}
	let content = fs::read_to_string(&path)
		.map_err(|error| format!("Could not read activity-detail.log: {error}"))?;
	let mut records: Vec<ActivityLogRecord> = content
		.lines()
		.rev()
		.filter(|line| !line.trim().is_empty())
		.filter_map(|line| serde_json::from_str::<ActivityLogRecord>(line).ok())
		.take(limit)
		.collect();
	records.sort_by(|a, b| b.timestamp_ms.cmp(&a.timestamp_ms));
	Ok(records)
}

/// Looks up a single record by its `activity_id` in `activity-detail.log`.
pub fn load_activity_detail(activity_id: &str) -> Result<Option<ActivityLogRecord>, String> {
	let target = activity_id.trim();
	if target.is_empty() {
		return Ok(None);
	}
	let path = activity_detail_log_path()?;
	if !path.is_file() {
		return Ok(None);
	}
	let content = fs::read_to_string(&path)
		.map_err(|error| format!("Could not read activity-detail.log: {error}"))?;
	for line in content.lines().rev() {
		if let Ok(record) = serde_json::from_str::<ActivityLogRecord>(line) {
			if record.activity_id == target {
				return Ok(Some(record));
			}
		}
	}
	Ok(None)
}
