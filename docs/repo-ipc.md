# Unified `repo` IPC Lane

The `repo` JSON IPC endpoint (`"action": "repo"`, protocol v8 / generation 9) exposes comprehensive repository metadata, file browsing, file previews, commit history, authors, pull requests, GitHub repository settings, and local Git configuration through a single authenticated server lane.

## Architecture

- **Models & Execution (`crates/gitmanager-core/src/repo_ipc.rs`)**:
	- Always-compiled request/response structs (`RepoIpcQuery`, `RepoIpcResponse`, `RepoAuthorSummary`, `RepoPullRequestInfo`, `GitHubRepoSettings`, `GitRepoSettings`) and compact spec parser (`RepoIpcQuery::parse_spec`).
	- `git-engine` execution (`execute_repo_ipc_query`) run inside `gitmanager.server`.
- **Wire Protocol (`crates/crash-helper/src/lib.rs`)**:
	- `ServiceCommand::Repo { query }` (`"action": "repo"`), guarded by `with_repository_read_lock` when targeting a local repository path.
	- Client helper: `crash_helper::service_query_repo(query)`.
- **UI Client (`crates/gitmanager-ui/src/server.rs`)**:
	- `GitManagerServer::query_repo(RepoIpcQuery)` and `GitManagerServer::query_repo_spec(&str)`.
- **Server CLI Testing (`crates/git-manager-server/src/main.rs`)**:
	- `gitmanager-server --repo="<spec>"` queries the running IPC server (or falls back to direct local execution when `--ipc` is not forced) and prints formatted JSON.

## Compact `--repo` Spec Format

```text
gitmanager-server --repo="user_name:kate-alt-69,repo_name:GitManager,target:(./src),get:true(all)"
```

Supported parameters:
- `user_name` (aliases: `user`, `owner`): GitHub owner/username.
- `repo_name` (alias: `repo`): Repository name (resolved against the server's persisted Repo Index if `repo_path` is omitted, with remote-only fallback for GitHub CLI sections).
- `repo_path` (alias: `path`): Explicit local repository root path.
- `target`: Repository-relative file or folder path (e.g., `target:(./crates/gitmanager-ui)` or `target:(remote)` to switch source to remote).
- `source`: `local` (default) or `remote`.
- `branch`: Optional branch for commit history or remote tree browsing.
- `commit_limit` / `commit_offset`: Pagination bounds for commits (default 50, max 250).
- `get` (alias: `sections`): `true`, `true(all)`, `true(commits,authors,prs)`, or `(files,file_content,git_settings)`.

## Supported Sections

| Section | Aliases | Source |
| --- | --- | --- |
| `overview` | `info`, `summary` | Local `git2` repository overview |
| `branches` | `branch` | Local branches and active HEAD |
| `commits` | `commit_history`, `history` | Paginated commit history |
| `authors` | `contributors` | Aggregated commit authors and counts |
| `changes` | `status`, `worktree` | Staged, unstaged, untracked, and conflicted paths |
| `files` | `tree`, `folder` | Directory listing at `target` (`local` or `remote`) |
| `file_content` | `file`, `content`, `viewer` | Bounded UTF-8 text preview when `target` points to a file |
| `item_properties` | `properties`, `props` | File/folder Git + filesystem metadata at `target` |
| `pull_requests` | `prs`, `pr`, `pulls` | Pull requests via authenticated `gh pr list` |
| `github_settings` | `repo_settings`, `gh_settings` | GitHub repository settings via `gh api repos/<owner>/<repo>` |
| `git_settings` | `git_config`, `config` | Local `git config --local --list` entries and parsed common keys |
| `repo_preferences` | `preferences`, `prefs` | GitManager per-repository preferences |

Non-fatal per-section failures (such as `gh` not installed or not authenticated) are reported in `sectionErrors` so all other sections still return cleanly.
