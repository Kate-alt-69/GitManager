//! VS Code-style compact Windowing TUI hosted inside `gitm.exe` (frontend).
//!
//! Launches when `gitm commit` runs without GitManager UI installed alongside
//! `gitm` (or when `--tui` is passed). All actual Git operations (status, diff,
//! stage/unstage, commit, commit & push) are driven through `core.exe exec-task`.

use std::env;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use crossterm::event::{
	self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
	MouseButton, MouseEventKind,
};
use crossterm::style::{Color, Print, ResetColor, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Debug)]
struct FileEntry {
	path: String,
	code: String,
	staged: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusMode {
	Files,
	Message,
}

struct CommitTuiGuard {
	mouse_enabled: bool,
}

impl CommitTuiGuard {
	fn enter() -> Result<Self, String> {
		terminal::enable_raw_mode()
			.map_err(|error| format!("Could not enable terminal raw mode: {error}"))?;
		let mut stdout = io::stdout();
		let mut mouse_enabled = env::var("TERM").ok().as_deref() != Some("dumb");
		if let Err(error) = execute!(stdout, EnterAlternateScreen, crossterm::cursor::Hide) {
			let _ = terminal::disable_raw_mode();
			return Err(format!("Could not enter Commit TUI screen: {error}"));
		}
		if mouse_enabled && execute!(stdout, EnableMouseCapture).is_err() {
			let _ = execute!(stdout, DisableMouseCapture);
			mouse_enabled = false;
		}
		Ok(Self { mouse_enabled })
	}
}

impl Drop for CommitTuiGuard {
	fn drop(&mut self) {
		let mut stdout = io::stdout();
		if self.mouse_enabled {
			let _ = execute!(stdout, DisableMouseCapture);
		}
		let _ = terminal::disable_raw_mode();
		let _ = execute!(stdout, crossterm::cursor::Show, LeaveAlternateScreen);
	}
}

/// Runs the interactive VS Code-style Commit Windowing TUI in `gitm.exe`,
/// tasking `core.exe` for every repository operation.
pub fn run_commit_tui(repo_root: &Path) -> Result<(), String> {
	let repo_path = repo_root.to_string_lossy().to_string();
	let (repo_name, branch, mut entries) = fetch_worktree_status(&repo_path)?;

	let _guard = CommitTuiGuard::enter()?;

	let mut selected_idx: usize = 0;
	let mut focus = FocusMode::Files;
	let mut message = String::new();
	let mut diff_lines: Vec<String> = Vec::new();
	let mut diff_scroll: usize = 0;
	let mut status =
		String::from("Space: stage/unstage · i/Tab: message · c: commit · p: commit & push · q: quit");

	if let Some(first) = entries.first() {
		diff_lines = fetch_file_diff(&repo_path, &first.path, first.staged);
	}

	loop {
		if selected_idx >= entries.len() && !entries.is_empty() {
			selected_idx = entries.len() - 1;
		}
		let layout = draw_commit_frame(
			&repo_name,
			&branch,
			&entries,
			selected_idx,
			focus,
			&message,
			&diff_lines,
			diff_scroll,
			&status,
		)?;

		if !event::poll(Duration::from_millis(200)).map_err(|e| e.to_string())? {
			continue;
		}

		match event::read().map_err(|e| e.to_string())? {
			Event::Resize(_, _) => continue,
			Event::Mouse(mouse) => match mouse.kind {
				MouseEventKind::ScrollDown => {
					if diff_scroll + 3 < diff_lines.len() {
						diff_scroll += 3;
					}
				}
				MouseEventKind::ScrollUp => {
					diff_scroll = diff_scroll.saturating_sub(3);
				}
				MouseEventKind::Down(MouseButton::Left) => {
					let row = mouse.row as usize;
					let col = mouse.column as usize;
					if row == layout.msg_row {
						focus = FocusMode::Message;
						continue;
					}
					if let Some((idx, clicked_toggle)) = layout.hit_test_file(row, col) {
						focus = FocusMode::Files;
						selected_idx = idx;
						diff_scroll = 0;
						if clicked_toggle {
							if let Some(entry) = entries.get(idx).cloned() {
								match toggle_stage_via_core(&repo_path, &entry) {
									Ok(msg) => {
										status = msg;
										if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
											entries = next;
										}
										if selected_idx >= entries.len() && !entries.is_empty() {
											selected_idx = entries.len() - 1;
										}
									}
									Err(err) => status = err,
								}
							}
						}
						diff_lines = entries
							.get(selected_idx)
							.map(|sel| fetch_file_diff(&repo_path, &sel.path, sel.staged))
							.unwrap_or_default();
					}
				}
				_ => {}
			},
			Event::Key(key) if key.kind == KeyEventKind::Press => {
				if key.modifiers.contains(KeyModifiers::CONTROL)
					&& matches!(key.code, KeyCode::Char('c') | KeyCode::Char('q'))
				{
					break;
				}
				if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Enter {
					match commit_via_core(&repo_path, &message, false) {
						Ok(msg) => {
							message.clear();
							status = msg;
							if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
								entries = next;
							}
							selected_idx = 0;
							diff_scroll = 0;
							diff_lines = entries
								.first()
								.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
								.unwrap_or_default();
						}
						Err(err) => status = err,
					}
					continue;
				}

				match focus {
					FocusMode::Message => match key.code {
						KeyCode::Esc | KeyCode::Tab => {
							focus = FocusMode::Files;
						}
						KeyCode::Backspace => {
							message.pop();
						}
						KeyCode::Enter => match commit_via_core(&repo_path, &message, false) {
							Ok(msg) => {
								message.clear();
								focus = FocusMode::Files;
								status = msg;
								if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
									entries = next;
								}
								selected_idx = 0;
								diff_scroll = 0;
								diff_lines = entries
									.first()
									.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
									.unwrap_or_default();
							}
							Err(err) => status = err,
						},
						KeyCode::Char(ch) => {
							message.push(ch);
						}
						_ => {}
					},
					FocusMode::Files => match key.code {
						KeyCode::Char('q') | KeyCode::Esc => break,
						KeyCode::Tab | KeyCode::Char('i') => {
							focus = FocusMode::Message;
							status =
								String::from("Editing commit message · Enter to commit · Esc/Tab to return");
						}
						KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('w') => {
							if !entries.is_empty() {
								selected_idx = if selected_idx == 0 {
									entries.len() - 1
								} else {
									selected_idx - 1
								};
								diff_scroll = 0;
								if let Some(sel) = entries.get(selected_idx) {
									diff_lines = fetch_file_diff(&repo_path, &sel.path, sel.staged);
								}
							}
						}
						KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('s') => {
							if !entries.is_empty() {
								selected_idx = (selected_idx + 1) % entries.len();
								diff_scroll = 0;
								if let Some(sel) = entries.get(selected_idx) {
									diff_lines = fetch_file_diff(&repo_path, &sel.path, sel.staged);
								}
							}
						}
						KeyCode::PageDown => {
							if diff_scroll + 8 < diff_lines.len() {
								diff_scroll += 8;
							}
						}
						KeyCode::PageUp => {
							diff_scroll = diff_scroll.saturating_sub(8);
						}
						KeyCode::Char(' ') | KeyCode::Enter => {
							if let Some(entry) = entries.get(selected_idx).cloned() {
								match toggle_stage_via_core(&repo_path, &entry) {
									Ok(msg) => {
										status = msg;
										if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
											entries = next;
										}
										if selected_idx >= entries.len() && !entries.is_empty() {
											selected_idx = entries.len() - 1;
										}
										diff_scroll = 0;
										diff_lines = entries
											.get(selected_idx)
											.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
											.unwrap_or_default();
									}
									Err(err) => status = err,
								}
							}
						}
						KeyCode::Char('a') => {
							let req = serde_json::json!({ "action": "stage_all", "repo_path": repo_path });
							match crate::call_core_task(&req) {
								Ok(_) => {
									status = String::from("Staged all changes.");
									if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
										entries = next;
									}
									selected_idx = 0;
									diff_scroll = 0;
									diff_lines = entries
										.first()
										.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
										.unwrap_or_default();
								}
								Err(err) => status = err,
							}
						}
						KeyCode::Char('u') => {
							let req = serde_json::json!({ "action": "unstage_all", "repo_path": repo_path });
							match crate::call_core_task(&req) {
								Ok(_) => {
									status = String::from("Unstaged all changes.");
									if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
										entries = next;
									}
									selected_idx = 0;
									diff_scroll = 0;
									diff_lines = entries
										.first()
										.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
										.unwrap_or_default();
								}
								Err(err) => status = err,
							}
						}
						KeyCode::Char('c') => {
							if message.trim().is_empty() {
								focus = FocusMode::Message;
								status = String::from("Enter a commit message first (press Enter to commit).");
							} else {
								match commit_via_core(&repo_path, &message, false) {
									Ok(msg) => {
										message.clear();
										status = msg;
										if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
											entries = next;
										}
										selected_idx = 0;
										diff_scroll = 0;
										diff_lines = entries
											.first()
											.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
											.unwrap_or_default();
									}
									Err(err) => status = err,
								}
							}
						}
						KeyCode::Char('p') => {
							if message.trim().is_empty() {
								focus = FocusMode::Message;
								status = String::from(
									"Enter a commit message first, then press p to Commit & Push.",
								);
							} else {
								match commit_via_core(&repo_path, &message, true) {
									Ok(msg) => {
										message.clear();
										status = msg;
										if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
											entries = next;
										}
										selected_idx = 0;
										diff_scroll = 0;
										diff_lines = entries
											.first()
											.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
											.unwrap_or_default();
									}
									Err(err) => status = err,
								}
							}
						}
						KeyCode::Char('r') => {
							if let Ok((_, _, next)) = fetch_worktree_status(&repo_path) {
								entries = next;
							}
							if selected_idx >= entries.len() && !entries.is_empty() {
								selected_idx = entries.len() - 1;
							}
							diff_scroll = 0;
							diff_lines = entries
								.get(selected_idx)
								.map(|e| fetch_file_diff(&repo_path, &e.path, e.staged))
								.unwrap_or_default();
							status = String::from("Refreshed working tree status.");
						}
						_ => {}
					},
				}
			}
			_ => {}
		}
	}

	Ok(())
}

fn fetch_worktree_status(repo_path: &str) -> Result<(String, String, Vec<FileEntry>), String> {
	let req = serde_json::json!({
		"action": "worktree_status",
		"repo_path": repo_path,
	});
	let data = crate::call_core_task(&req)?;
	let repo_name = data
		.get("repo_name")
		.and_then(|v| v.as_str())
		.unwrap_or("repository")
		.to_string();
	let branch = data
		.get("branch")
		.and_then(|v| v.as_str())
		.unwrap_or("HEAD")
		.to_string();
	let mut entries = Vec::new();
	if let Some(arr) = data.get("entries").and_then(|v| v.as_array()) {
		for item in arr {
			let path = item.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
			let code = item.get("code").and_then(|v| v.as_str()).unwrap_or("M").to_string();
			let staged = item.get("staged").and_then(|v| v.as_bool()).unwrap_or(false);
			if !path.is_empty() {
				entries.push(FileEntry { path, code, staged });
			}
		}
	}
	Ok((repo_name, branch, entries))
}

fn fetch_file_diff(repo_path: &str, rel_path: &str, staged: bool) -> Vec<String> {
	let req = serde_json::json!({
		"action": "file_diff",
		"repo_path": repo_path,
		"path": rel_path,
		"staged": staged,
	});
	let Ok(data) = crate::call_core_task(&req) else {
		return Vec::new();
	};
	data.get("lines")
		.and_then(|v| v.as_array())
		.map(|arr| {
			arr.iter()
				.filter_map(|v| v.as_str().map(str::to_string))
				.collect()
		})
		.unwrap_or_default()
}

fn toggle_stage_via_core(repo_path: &str, entry: &FileEntry) -> Result<String, String> {
	let action = if entry.staged { "unstage_file" } else { "stage_file" };
	let req = serde_json::json!({
		"action": action,
		"repo_path": repo_path,
		"path": entry.path,
	});
	crate::call_core_task(&req)?;
	Ok(if entry.staged {
		format!("Unstaged {}", entry.path)
	} else {
		format!("Staged {}", entry.path)
	})
}

fn commit_via_core(repo_path: &str, message: &str, push: bool) -> Result<String, String> {
	let msg = message.trim();
	if msg.is_empty() {
		return Err("Commit message cannot be empty.".to_string());
	}
	let req = serde_json::json!({
		"action": "commit",
		"repo_path": repo_path,
		"message": msg,
		"push": push,
	});
	let data = crate::call_core_task(&req)?;
	let sha = data.get("sha").and_then(|v| v.as_str()).unwrap_or("HEAD");
	let summary = data.get("summary").and_then(|v| v.as_str()).unwrap_or(msg);
	let pushed = data.get("pushed").and_then(|v| v.as_bool()).unwrap_or(false);
	if pushed {
		Ok(format!("Committed {sha} and pushed — {summary}"))
	} else {
		Ok(format!("Committed {sha} — {summary}"))
	}
}

struct HitLayout {
	msg_row: usize,
	file_rows: Vec<(usize, usize, usize)>,
}

impl HitLayout {
	fn hit_test_file(&self, row: usize, col: usize) -> Option<(usize, bool)> {
		for &(r, idx, toggle_col) in &self.file_rows {
			if r == row {
				return Some((idx, col >= toggle_col && col <= toggle_col + 3));
			}
		}
		None
	}
}

#[allow(clippy::too_many_arguments)]
fn draw_commit_frame(
	repo_name: &str,
	branch: &str,
	entries: &[FileEntry],
	selected_idx: usize,
	focus: FocusMode,
	message: &str,
	diff_lines: &[String],
	diff_scroll: usize,
	status: &str,
) -> Result<HitLayout, String> {
	let (term_w, term_h) = terminal::size().unwrap_or((100, 28));
	let width = usize::from(term_w.clamp(60, 132));
	let height = usize::from(term_h.clamp(16, 44));
	let unicode = env::var("GITM_ASCII").ok().as_deref() != Some("1")
		&& env::var("TERM").ok().as_deref() != Some("dumb");
	let use_color = env::var_os("NO_COLOR").is_none()
		&& env::var("GITM_COLOR").ok().as_deref() != Some("0")
		&& env::var("TERM").ok().as_deref() != Some("dumb");

	let tl = if unicode { "╭" } else { "+" };
	let tr = if unicode { "╮" } else { "+" };
	let bl = if unicode { "╰" } else { "+" };
	let br = if unicode { "╯" } else { "+" };
	let h = if unicode { "─" } else { "-" };
	let v = if unicode { "│" } else { "|" };
	let inner = width.saturating_sub(2);

	let staged_count = entries.iter().filter(|e| e.staged).count();
	let unstaged_count = entries.len().saturating_sub(staged_count);

	let mut stdout = io::stdout();
	queue!(stdout, crossterm::cursor::MoveTo(0, 0), Clear(ClearType::All))
		.map_err(|e| e.to_string())?;

	let title = format!(" GitManager · Commit — {repo_name} ({branch}) ");
	let top_fill = inner.saturating_sub(title.chars().count() + 1);
	write_colored(
		&mut stdout,
		use_color,
		Color::DarkGrey,
		&format!("{tl}{h}{title}{}{tr}\r\n", h.repeat(top_fill)),
	)?;

	let summary = format!(
		" Staged: {staged_count}   Changes: {unstaged_count}   {}",
		if focus == FocusMode::Message {
			"[MESSAGE INPUT ACTIVE]"
		} else {
			"[SOURCE CONTROL]"
		}
	);
	write_box_row(&mut stdout, use_color, v, Color::Cyan, &summary, inner)?;

	let msg_row = 2usize;
	let msg_display = if message.is_empty() {
		if focus == FocusMode::Message {
			" Message: ▌ (type commit summary, Enter to commit)".to_string()
		} else {
			" Message: (press i or Tab to enter commit message)".to_string()
		}
	} else if focus == FocusMode::Message {
		format!(" Message: {message}▌")
	} else {
		format!(" Message: {message}")
	};
	let msg_color = if focus == FocusMode::Message {
		Color::Yellow
	} else {
		Color::White
	};
	write_box_row(&mut stdout, use_color, v, msg_color, &msg_display, inner)?;

	write_colored(
		&mut stdout,
		use_color,
		Color::DarkGrey,
		&format!("{v}{}{v}\r\n", h.repeat(inner)),
	)?;

	let body_rows = height.saturating_sub(7).max(6);
	let left_w = (inner * 44 / 100).clamp(24, 48);
	let right_w = inner.saturating_sub(left_w + 3);

	let mut left_lines: Vec<(String, Color, Option<(usize, usize)>)> = Vec::new();
	left_lines.push((
		format!("STAGED CHANGES ({staged_count})  [u: -All]"),
		Color::Green,
		None,
	));
	for (idx, entry) in entries.iter().enumerate() {
		if !entry.staged {
			continue;
		}
		let marker = if idx == selected_idx {
			if unicode { "❯" } else { ">" }
		} else {
			" "
		};
		let max_path = left_w.saturating_sub(10);
		let clipped = clip_str(&entry.path, max_path);
		let line = format!("{marker} [−] {} {clipped}", entry.code);
		left_lines.push((
			line,
			if idx == selected_idx {
				Color::Yellow
			} else {
				status_color(&entry.code)
			},
			Some((idx, 4)),
		));
	}
	if staged_count == 0 {
		left_lines.push(("  (none staged)".to_string(), Color::DarkGrey, None));
	}

	left_lines.push((String::new(), Color::DarkGrey, None));
	left_lines.push((
		format!("CHANGES ({unstaged_count})  [a: +All]"),
		Color::Yellow,
		None,
	));
	for (idx, entry) in entries.iter().enumerate() {
		if entry.staged {
			continue;
		}
		let marker = if idx == selected_idx {
			if unicode { "❯" } else { ">" }
		} else {
			" "
		};
		let max_path = left_w.saturating_sub(10);
		let clipped = clip_str(&entry.path, max_path);
		let line = format!("{marker} [+] {} {clipped}", entry.code);
		left_lines.push((
			line,
			if idx == selected_idx {
				Color::Yellow
			} else {
				status_color(&entry.code)
			},
			Some((idx, 4)),
		));
	}
	if unstaged_count == 0 {
		left_lines.push(("  (working tree clean)".to_string(), Color::DarkGrey, None));
	}

	let mut right_lines: Vec<(String, Color)> = Vec::new();
	if let Some(sel) = entries.get(selected_idx) {
		let label = if sel.staged { "Staged Diff" } else { "Working Diff" };
		right_lines.push((format!("{label}: {}", sel.path), Color::Cyan));
		if diff_lines.is_empty() {
			right_lines.push(("(No diff output)".to_string(), Color::DarkGrey));
		} else {
			for line in diff_lines.iter().skip(diff_scroll).take(body_rows.saturating_sub(1)) {
				let color = if line.starts_with("+++") || line.starts_with("---") {
					Color::DarkGrey
				} else if line.starts_with('+') {
					Color::Green
				} else if line.starts_with('-') {
					Color::Red
				} else if line.starts_with("@@") {
					Color::Cyan
				} else {
					Color::White
				};
				right_lines.push((line.clone(), color));
			}
		}
	} else {
		right_lines.push((
			"Working tree is clean — nothing to commit.".to_string(),
			Color::Green,
		));
	}

	let mut file_rows = Vec::new();
	for row_idx in 0..body_rows {
		let screen_row = 4 + row_idx;
		let (l_text, l_col, hit) = left_lines
			.get(row_idx)
			.cloned()
			.unwrap_or_else(|| (String::new(), Color::White, None));
		if let Some((entry_idx, toggle_col)) = hit {
			file_rows.push((screen_row, entry_idx, toggle_col));
		}
		let (r_text, r_col) = right_lines
			.get(row_idx)
			.cloned()
			.unwrap_or_else(|| (String::new(), Color::White));

		write_colored(&mut stdout, use_color, Color::DarkGrey, &format!("{v} "))?;
		write_colored(
			&mut stdout,
			use_color,
			l_col,
			&pad_str(&clip_str(&l_text, left_w), left_w),
		)?;
		write_colored(&mut stdout, use_color, Color::DarkGrey, &format!(" {v} "))?;
		write_colored(
			&mut stdout,
			use_color,
			r_col,
			&pad_str(&clip_str(&r_text, right_w), right_w),
		)?;
		write_colored(&mut stdout, use_color, Color::DarkGrey, &format!("{v}\r\n"))?;
	}

	write_colored(
		&mut stdout,
		use_color,
		Color::DarkGrey,
		&format!("{v}{}{v}\r\n", h.repeat(inner)),
	)?;
	write_box_row(&mut stdout, use_color, v, Color::White, &format!(" {status}"), inner)?;
	write_box_row(
		&mut stdout,
		use_color,
		v,
		Color::DarkGrey,
		" Space: +/- File · a: +All · u: -All · i/Tab: Message · c: Commit · p: Commit & Push · q: Quit",
		inner,
	)?;
	write_colored(
		&mut stdout,
		use_color,
		Color::DarkGrey,
		&format!("{bl}{}{br}", h.repeat(inner)),
	)?;
	stdout.flush().map_err(|e| e.to_string())?;

	Ok(HitLayout { msg_row, file_rows })
}

fn write_box_row(
	stdout: &mut io::Stdout,
	use_color: bool,
	border: &str,
	color: Color,
	content: &str,
	inner: usize,
) -> Result<(), String> {
	write_colored(stdout, use_color, Color::DarkGrey, border)?;
	write_colored(stdout, use_color, color, &pad_str(&clip_str(content, inner), inner))?;
	write_colored(stdout, use_color, Color::DarkGrey, &format!("{border}\r\n"))
}

fn write_colored(
	stdout: &mut io::Stdout,
	use_color: bool,
	color: Color,
	text: &str,
) -> Result<(), String> {
	if use_color {
		queue!(stdout, SetForegroundColor(color), Print(text), ResetColor)
			.map_err(|e| e.to_string())
	} else {
		queue!(stdout, Print(text)).map_err(|e| e.to_string())
	}
}

fn status_color(code: &str) -> Color {
	match code {
		"A" | "U" => Color::Green,
		"D" => Color::Red,
		"R" => Color::Cyan,
		_ => Color::Yellow,
	}
}

fn clip_str(text: &str, max_width: usize) -> String {
	let mut out = String::new();
	let mut used = 0usize;
	for ch in text.chars() {
		let w = ch.width().unwrap_or(0);
		if used + w > max_width {
			break;
		}
		out.push(ch);
		used += w;
	}
	out
}

fn pad_str(text: &str, target: usize) -> String {
	let used: usize = text.chars().map(|c| c.width().unwrap_or(0)).sum();
	if used >= target {
		text.to_string()
	} else {
		format!("{text}{}", " ".repeat(target - used))
	}
}
