//! Server-side properties for files and folders inside a Git working tree.
use git2::{ObjectType, Repository, Tree, TreeEntry};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

const MAX_HISTORY_COMMITS: usize = 20_000;
const MAX_FOLDER_FILES: usize = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPoint {
    pub oid: String,
    pub summary: String,
    pub author: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameEvent {
    pub old_path: String,
    pub new_path: String,
    pub commit: HistoryPoint,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryItemProperties {
    pub relative_path: String,
    pub item_type: String,
    pub tracked: bool,
    pub head_object_oid: Option<String>,
    pub head_object_kind: Option<String>,
    pub head_file_mode: Option<u32>,
    pub filesystem_size_bytes: u64,
    pub git_head_size_bytes: Option<u64>,
    pub historical_unique_blob_bytes: Option<u64>,
    pub lfs_object_oid: Option<String>,
    pub lfs_object_size_bytes: Option<u64>,
    pub last_filesystem_modified_unix: Option<i64>,
    pub last_git_commit: Option<HistoryPoint>,
    pub first_git_commit: Option<HistoryPoint>,
    pub history: Vec<HistoryPoint>,
    pub rename_events: Vec<RenameEvent>,
    pub history_truncated: bool,
}

fn safe_relative_path(value: &str) -> Result<PathBuf, String> {
    let normalized = value.replace('\\', "/");
    let path = Path::new(&normalized);
    if path.is_absolute() || path.as_os_str().is_empty() {
        return Err("Select a file or folder inside the repository.".into());
    }
    for component in path.components() {
        match component {
            Component::Normal(part) if !part.to_string_lossy().eq_ignore_ascii_case(".git") => {}
            _ => return Err("The selected path is not a valid repository-relative path.".into()),
        }
    }
    Ok(path.to_path_buf())
}

fn lfs_pointer(bytes: &[u8]) -> Option<(String, u64)> {
    if !bytes.starts_with(b"version https://git-lfs.github.com/spec/v1\n") {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let oid = text.lines().find_map(|line| line.strip_prefix("oid sha256:"))?;
    let size = text.lines().find_map(|line| line.strip_prefix("size "))?.parse().ok()?;
    Some((oid.to_string(), size))
}

fn add_tree_blob_sizes(
    repo: &Repository,
    tree: &Tree<'_>,
    prefix: &str,
    sizes: &mut HashMap<String, u64>,
) -> Result<(), String> {
    for entry in tree.iter() {
        let name = entry.name().unwrap_or_default();
        let path = if prefix.is_empty() { name.to_string() } else { format!("{prefix}/{name}") };
        match entry.kind() {
            Some(ObjectType::Blob) => {
                let blob = repo.find_blob(entry.id())
                    .map_err(|error| format!("Could not inspect historical Git blob: {error}"))?;
                sizes.entry(entry.id().to_string()).or_insert(blob.size() as u64);
            }
            Some(ObjectType::Tree) => {
                let child = entry.to_object(repo)
                    .map_err(|error| format!("Could not inspect historical Git tree: {error}"))?
                    .into_tree()
                    .map_err(|_| "A historical Git tree could not be opened.".to_string())?;
                add_tree_blob_sizes(repo, &child, &path, sizes)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn sum_tree_blob_bytes(repo: &Repository, tree: &Tree<'_>) -> Result<u64, String> {
    let mut total = 0u64;
    for entry in tree.iter() {
        match entry.kind() {
            Some(ObjectType::Blob) => {
                let blob = repo.find_blob(entry.id())
                    .map_err(|error| format!("Could not inspect Git blob: {error}"))?;
                total = total.saturating_add(blob.size() as u64);
            }
            Some(ObjectType::Tree) => {
                let child = entry.to_object(repo)
                    .map_err(|error| format!("Could not inspect Git folder: {error}"))?
                    .into_tree()
                    .map_err(|_| "A Git folder could not be opened.".to_string())?;
                total = total.saturating_add(sum_tree_blob_bytes(repo, &child)?);
            }
            _ => {}
        }
    }
    Ok(total)
}

fn entry_size(repo: &Repository, entry: &TreeEntry<'_>) -> Result<u64, String> {
    match entry.kind() {
        Some(ObjectType::Blob) => Ok(repo.find_blob(entry.id())
            .map_err(|error| format!("Could not inspect Git object: {error}"))?.size() as u64),
        Some(ObjectType::Tree) => {
            let tree = entry.to_object(repo)
                .map_err(|error| format!("Could not open Git folder object: {error}"))?
                .into_tree().map_err(|_| "The selected Git folder is invalid.".to_string())?;
            sum_tree_blob_bytes(repo, &tree)
        }
        _ => Ok(0),
    }
}

fn filesystem_size(path: &Path, is_directory: bool) -> Result<(u64, Option<i64>), String> {
    if !is_directory {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| format!("Could not inspect the selected item: {error}"))?;
        if metadata.file_type().is_symlink() {
            return Ok((metadata.len(), modified_unix(metadata.modified().ok())));
        }
        return Ok((metadata.len(), modified_unix(metadata.modified().ok())));
    }

    let mut total = 0u64;
    let mut latest = None;
    let mut count = 0usize;
    for item in WalkDir::new(path).follow_links(false).into_iter().filter_entry(|entry| {
        entry.depth() == 0 || entry.file_name() != ".git"
    }) {
        let item = item.map_err(|error| format!("Could not inspect folder contents: {error}"))?;
        count += 1;
        if count > MAX_FOLDER_FILES {
            return Err(format!("Folder properties are limited to {MAX_FOLDER_FILES} entries per request."));
        }
        let metadata = fs::symlink_metadata(item.path())
            .map_err(|error| format!("Could not inspect {}: {error}", item.path().display()))?;
        if item.file_type().is_file() {
            total = total.saturating_add(metadata.len());
        }
        if let Some(timestamp) = modified_unix(metadata.modified().ok()) {
            latest = Some(latest.map_or(timestamp, |current: i64| current.max(timestamp)));
        }
    }
    Ok((total, latest))
}

fn modified_unix(value: Option<SystemTime>) -> Option<i64> {
    value.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs() as i64)
}

fn history_point(commit: &git2::Commit<'_>) -> HistoryPoint {
    HistoryPoint {
        oid: commit.id().to_string(),
        summary: commit.summary().unwrap_or("(no commit message)").to_string(),
        author: commit.author().name().unwrap_or("Unknown").to_string(),
        timestamp: commit.time().seconds(),
    }
}

pub fn inspect_repository_item(repo_path: &str, relative_path: &str) -> Result<RepositoryItemProperties, String> {
    let repo = Repository::open(repo_path).map_err(|error| format!("Could not open Git repository: {error}"))?;
    let workdir = repo.workdir().ok_or_else(|| "This repository has no working directory.".to_string())?;
    let root = fs::canonicalize(workdir).map_err(|error| format!("Could not resolve repository directory: {error}"))?;
    let relative = safe_relative_path(relative_path)?;
    let local_path = root.join(&relative);
    let metadata = fs::symlink_metadata(&local_path)
        .map_err(|error| format!("Could not inspect selected repository item: {error}"))?;
    let is_symlink = metadata.file_type().is_symlink();
    let canonical = if is_symlink {
        local_path.clone()
    } else {
        fs::canonicalize(&local_path)
            .map_err(|error| format!("Could not resolve selected repository item: {error}"))?
    };
    if !canonical.starts_with(&root) {
        return Err("The selected item resolves outside the repository.".into());
    }
    let is_directory = metadata.is_dir();
    if !is_directory && !metadata.is_file() && !is_symlink {
        return Err("Properties are available for regular files, folders, and symbolic links only.".into());
    }
    let (filesystem_size_bytes, last_filesystem_modified_unix) = filesystem_size(&canonical, is_directory)?;

    let head_tree = repo.head().ok()
        .and_then(|head| head.peel_to_commit().ok())
        .and_then(|commit| commit.tree().ok());
    let head_entry = head_tree.as_ref().and_then(|tree| tree.get_path(&relative).ok());
    let tracked = head_entry.is_some();
    let mut item_type = if is_directory { "Folder".to_string() } else if is_symlink { "Symbolic link".to_string() } else { "Untracked file".to_string() };
    let mut git_head_size_bytes = None;
    let head_object_oid = head_entry.as_ref().map(|entry| entry.id().to_string());
    let head_object_kind = head_entry.as_ref().map(|entry| match entry.kind() {
        Some(ObjectType::Blob) => "blob",
        Some(ObjectType::Tree) => "tree",
        Some(ObjectType::Commit) => "commit",
        _ => "unknown",
    }.to_string());
    let head_file_mode = head_entry.as_ref().map(|entry| entry.filemode() as u32);
    let mut lfs_object_oid = None;
    let mut lfs_object_size_bytes = None;

    if let Some(entry) = head_entry.as_ref() {
        item_type = match entry.kind() {
            Some(ObjectType::Tree) => "Git tree (folder)".to_string(),
            Some(ObjectType::Commit) => "Git submodule".to_string(),
            Some(ObjectType::Blob) if entry.filemode() == 0o120000 => "Git symlink".to_string(),
            Some(ObjectType::Blob) => "Git blob".to_string(),
            _ => "Git object".to_string(),
        };
        git_head_size_bytes = Some(entry_size(&repo, entry)?);
        if entry.kind() == Some(ObjectType::Blob) && entry.filemode() != 0o120000 {
            let blob = repo.find_blob(entry.id()).map_err(|error| format!("Could not inspect Git blob: {error}"))?;
            if let Some((oid, size)) = lfs_pointer(blob.content()) {
                item_type = "Git LFS pointer".to_string();
                lfs_object_oid = Some(oid);
                lfs_object_size_bytes = Some(size);
            }
        }
    }

    // A staged or untracked LFS pointer is still an LFS pointer even before
    // it appears in HEAD. Only read small regular files; never load large
    // working-tree content just to classify it.
    if lfs_object_oid.is_none() && !is_directory && !is_symlink && metadata.len() <= 1024 {
        if let Ok(bytes) = fs::read(&canonical) {
            if let Some((oid, size)) = lfs_pointer(&bytes) {
                item_type = "Git LFS pointer".to_string();
                lfs_object_oid = Some(oid);
                lfs_object_size_bytes = Some(size);
            }
        }
    }

    let mut historical_sizes = HashMap::new();
    let mut seen_path_objects = HashSet::new();
    let mut history = Vec::new();
    let mut rename_events = Vec::new();
    let mut revwalk = repo.revwalk().map_err(|error| format!("Could not read Git history: {error}"))?;
    revwalk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)
        .map_err(|error| format!("Could not order Git history: {error}"))?;
    if let Ok(head) = repo.head().and_then(|head| head.peel_to_commit()) {
        revwalk.push(head.id()).map_err(|error| format!("Could not start Git history: {error}"))?;
    }
    let mut history_truncated = false;
    for (index, oid) in revwalk.enumerate() {
        if index >= MAX_HISTORY_COMMITS {
            history_truncated = true;
            break;
        }
        let oid = oid.map_err(|error| format!("Could not read Git history: {error}"))?;
        let commit = repo.find_commit(oid).map_err(|error| format!("Could not open historical commit: {error}"))?;
        let tree = commit.tree().map_err(|error| format!("Could not open historical tree: {error}"))?;
        let Ok(entry) = tree.get_path(&relative) else { continue };
        if seen_path_objects.insert(entry.id().to_string()) {
            if entry.kind() == Some(ObjectType::Tree) {
                let folder = entry.to_object(&repo).map_err(|error| error.to_string())?
                    .into_tree().map_err(|_| "Could not open historical folder.".to_string())?;
                add_tree_blob_sizes(&repo, &folder, "", &mut historical_sizes)?;
            } else if entry.kind() == Some(ObjectType::Blob) {
                let blob = repo.find_blob(entry.id()).map_err(|error| error.to_string())?;
                historical_sizes.entry(entry.id().to_string()).or_insert(blob.size() as u64);
            }
        }
        if commit.parent_count() > 0 {
            let parent = commit.parent(0).map_err(|error| format!("Could not inspect parent commit: {error}"))?;
            let parent_tree = parent.tree().map_err(|error| format!("Could not inspect parent tree: {error}"))?;
            let changed = parent_tree.get_path(&relative)
                .map(|previous| previous.id() != entry.id() || previous.filemode() != entry.filemode())
                .unwrap_or(true);
            if changed {
                history.push(history_point(&commit));
                let mut diff = repo.diff_tree_to_tree(Some(&parent_tree), Some(&tree), None)
                    .map_err(|error| format!("Could not compare Git history: {error}"))?;
                let mut find_options = git2::DiffFindOptions::new();
                find_options.renames(true);
                let _ = diff.find_similar(Some(&mut find_options));
                for delta in diff.deltas() {
                    if delta.status() == git2::Delta::Renamed {
                        let old_path = delta.old_file().path().map(|path| path.to_string_lossy().to_string()).unwrap_or_default();
                        let new_path = delta.new_file().path().map(|path| path.to_string_lossy().to_string()).unwrap_or_default();
                        let selected = relative.to_string_lossy().to_string();
                        let relevant = if is_directory {
                            old_path.starts_with(&format!("{selected}/")) || new_path.starts_with(&format!("{selected}/"))
                        } else {
                            old_path == selected || new_path == selected
                        };
                        if relevant {
                            rename_events.push(RenameEvent { old_path, new_path, commit: history_point(&commit) });
                        }
                    }
                }
            }
        } else {
            history.push(history_point(&commit));
        }
    }
    history.reverse();
    rename_events.reverse();
    let first_git_commit = history.first().cloned();
    let last_git_commit = history.last().cloned();
    let historical_unique_blob_bytes = if tracked {
        Some(historical_sizes.values().sum())
    } else {
        None
    };

    Ok(RepositoryItemProperties {
        relative_path: relative.to_string_lossy().replace('\\', "/"),
        item_type,
        tracked,
        head_object_oid,
        head_object_kind,
        head_file_mode,
        filesystem_size_bytes,
        git_head_size_bytes,
        historical_unique_blob_bytes,
        lfs_object_oid,
        lfs_object_size_bytes,
        last_filesystem_modified_unix,
        last_git_commit,
        first_git_commit,
        history,
        rename_events,
        history_truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::lfs_pointer;
    use std::path::Path;

    #[test]
    fn parses_lfs_pointer_size_and_object_id() {
        let pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:0123456789abcdef\nsize 4096\n";
        let (oid, size) = lfs_pointer(pointer).expect("valid LFS pointer");
        assert_eq!(oid, "0123456789abcdef");
        assert_eq!(size, 4096);
    }

    #[test]
    fn rejects_non_pointer_content() {
        assert!(lfs_pointer(b"ordinary file").is_none());
    }

    #[test]
    fn records_commits_and_head_object_for_a_selected_file() {
        use git2::{Repository, Signature};
        use std::fs;
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "gitmanager-properties-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(root.join("docs")).expect("create fixture folder");
        fs::write(root.join("docs/notes.txt"), "first version\n").expect("write first version");

        let result: Result<(), Box<dyn std::error::Error>> = (|| {
            let repo = Repository::init(&root).expect("initialize fixture repository");
            let first_signature = Signature::new(
                "GitManager Test",
                "test@example.invalid",
                &git2::Time::new(1_700_000_000, 0),
            ).expect("create first test signature");
            let mut index = repo.index().expect("open fixture index");
            index.add_path(Path::new("docs/notes.txt")).expect("stage first version");
            index.write().expect("write first index");
            let first_tree_id = index.write_tree().expect("write first tree");
            let first_tree = repo.find_tree(first_tree_id).expect("open first tree");
            repo.commit(Some("HEAD"), &first_signature, &first_signature, "add notes", &first_tree, &[])
                .expect("create first commit");

            fs::write(root.join("docs/notes.txt"), "second version\n").expect("write second version");
            index.add_path(Path::new("docs/notes.txt")).expect("stage second version");
            index.write().expect("write second index");
            let second_tree_id = index.write_tree().expect("write second tree");
            let second_tree = repo.find_tree(second_tree_id).expect("open second tree");
            let parent = repo.head().expect("read HEAD").peel_to_commit().expect("open parent");
            let second_signature = Signature::new(
                "GitManager Test",
                "test@example.invalid",
                &git2::Time::new(1_700_000_060, 0),
            ).expect("create second test signature");
            repo.commit(
                Some("HEAD"),
                &second_signature,
                &second_signature,
                "update notes",
                &second_tree,
                &[&parent],
            )
            .expect("create second commit");

            let properties = super::inspect_repository_item(
                root.to_str().expect("UTF-8 fixture path"),
                "docs/notes.txt",
            )
            .expect("inspect selected file");
            assert_eq!(properties.history.len(), 2);
            assert_eq!(properties.last_git_commit.as_ref().map(|point| point.summary.as_str()), Some("update notes"));
            assert_eq!(properties.head_object_kind.as_deref(), Some("blob"));
            assert_eq!(properties.head_file_mode, Some(0o100644));
            Ok(())
        })();

        let _ = fs::remove_dir_all(&root);
        result.expect("repository properties history test");
    }
}
