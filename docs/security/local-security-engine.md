# GitManager Local Security Engine

Status: design proposal for the GPUI + gitmanager.server architecture.

## Goal

Build a local-first security engine that catches credentials and sensitive information before they enter Git history, audits existing repositories, and watches for new risks. “Military grade” is not a certification or measurable guarantee. GitManager should instead publish explicit controls, threat boundaries, test coverage, and known limitations.

## Trust boundaries

- gitmanager.server owns scanning, policy evaluation, finding persistence, and commit authorization.
- GPUI Main, Mini, and terminal surfaces are clients. They display findings; they do not make security decisions.
- Repository content, matched secrets, snippets, and findings stay local by default. No source content is uploaded.
- No automatic credential verification against provider APIs. Any future online verification must be separate, opt-in, and disclose exactly what leaves the machine.
- Public and private repositories receive the same credential scanning. Visibility never disables detection.

## Process and IPC ownership

`gitmanager.server.exe` is the single owner of GitManager's local data plane: repository operations, security policy decisions, scan records, findings, task state, and audit history.

`gitmanager.security.server.exe` is **not a second server** and does not own a separate IPC endpoint or data store. It is an operation executable/worker launched and supervised by `gitmanager.server.exe`. It uses the existing server IPC lane and internal request contract. Its job is to execute security operations (scanner orchestration, parsing, detection, correlation, and bounded deep-audit work) and return structured results to `gitmanager.server`.

Ownership rules:

- `gitmanager.server` owns the IPC listener, authentication, authorization, request IDs, task IDs, durable state, findings database, policy storage, audit records, and all UI-facing responses.
- `gitmanager.security.server` performs the requested operation and returns structured, versioned results. It does not independently publish findings to the UI, create a second TaskManager, or maintain a competing source of truth.
- GPUI Main, Mini, CLI, and other clients communicate with `gitmanager.server` only. They never connect directly to the security operation executable.
- The server validates worker output, persists it, associates it with the originating task/repository/candidate, and then publishes status and findings through the existing IPC lane.
- Worker crashes, timeouts, malformed output, or protocol mismatch are server-managed task failures. They must not crash the main server or silently produce an allow decision.
- The worker receives only the minimum data needed for its operation. It must not be given arbitrary command execution or permission to mutate Git refs/worktrees.

Do not create another long-lived service, listener, socket, named pipe, or UI-facing API for the security worker. Keep the process boundary because it provides fault/resource isolation, not because it is a separate authority.

## Commit Guard

Commit Guard is enforced by `gitmanager.server` inside its existing Git operation path. The UI cannot decide whether a commit is safe.

For a commit:

1. The server resolves the exact Git index/tree that will be committed.
2. It captures the candidate tree/index fingerprint and staged diff.
3. It asks `gitmanager.security.server` to inspect that exact candidate.
4. The worker returns structured findings and a recommendation; the server applies the configured policy.
5. The server re-checks the index fingerprint immediately before creating the commit. If it changed, the result is invalid and the scan must be repeated.
6. The server creates the commit only when policy permits it.

The security worker is an analysis engine, not the final policy authority. The server owns the allow/warn/block decision and must bind it to the exact candidate and policy generation. Git hooks are useful extra coverage but can be bypassed and are not the enforcement boundary.

## Push Guard — enabled by default

When **Settings → Security → Protect Git Push** is enabled (default: on), GitManager must not allow a push to leave the machine until the outgoing commits have been checked. This applies to pushes initiated through GPUI, Mini, CLI, background operations, and any other GitManager push entry point. A client-side warning or hook alone is insufficient.

The server resolves the exact outgoing commit set for the selected remote and ref update (the commits reachable from the local update that are not already reachable from the remote's advertised target). It scans those commits before invoking the network push. The scan result is bound to the remote/ref update and the outgoing commit-set fingerprint; if the branch, remote advertisement, or outgoing set changes, the result is invalidated and recalculated.

### Fast path

A push containing exactly one outgoing commit with at most 100 combined line additions and deletions uses the fast diagnostic path. The count is:

`additions + deletions`

This is a combined threshold, not 100 additions plus another 100 deletions. The fast path still checks the outgoing commit's changed content for secrets and applies mandatory rules. “Small” must never mean “skip security checks”.

### Deep path

Use the deeper, more comprehensive diagnostic path if **either** condition is true:

- The push contains more than one outgoing commit; **or**
- The single outgoing commit has more than 100 combined additions and deletions.

The deep path can include broader content/context analysis and cross-file correlation. It must remain bounded, cancellable, and report partial results honestly. A push stays queued locally while the required check runs; GitManager must not start the network push until the server has an allow decision for that exact outgoing set.

### Push failure and override behavior

- A block finding prevents the push. The server returns the finding IDs and safe remediation details.
- Scanner unavailable, timeout, crash, malformed output, or incomplete mandatory checks must not be treated as clean. Default behavior is to stop the push and report the reason.
- If the user explicitly disables Protect Git Push in Settings → Security, GitManager may permit pushes without this gate, but must show the security state clearly and record the setting change in local audit history. The setting must not be silently changed by repository configuration.
- Any emergency one-time override must be explicit, scoped to one push, require a reason, and be recorded by `gitmanager.server`. It must not silently disable protection globally.
- A scan result for one remote/ref update must never authorize a different push.

GitManager cannot intercept a push performed outside GitManager (for example, a separately opened Git executable or another application) unless an optional Git hook is installed. The default guarantee applies to GitManager-owned push paths. Settings should explain this boundary accurately.

## Three scan modes

### Repository Audit

Offer independently selectable scopes:
- Working tree, optionally including ignored files.
- Git index and staged changes.
- Reachable history across local refs; advanced forensic mode can include reflogs and unreachable objects.
- Repository configuration: remotes, hooks, attributes, submodules, LFS pointers, credential helpers, URL schemes, and include directives.
- Sensitive-file inventory: private keys, dotenv files, cloud credentials, database dumps, backups, certificates, and local configuration.
- Risky repository content: accidental archives, oversized files, generated artifacts, suspicious symlinks, and unexpected executable files.

History scanning reports commit and path when known. It never rewrites history automatically.

### Continuous Watch

Use the existing server-owned watcher to debounce filesystem and index events, prioritize staged changes, and schedule incremental scans. Avoid scans during active Git operations. Full audits should be explicit or policy-scheduled, not continuous crawls.

## Detection layers

1. Versioned provider credential formats and token families.
2. Private-key and certificate formats, including OpenSSH and PEM/PKCS variants.
3. Entropy as supporting evidence only, never as proof by itself.
4. Context rules for password/token/secret assignments, connection strings, dotenv files, cloud configuration, and CI files.
5. Personal/private data rules: email, phone, payment-card patterns with checksum validation, configured national identifiers, internal hostnames/IP ranges, and user-defined sensitive terms. These normally warn unless stronger context exists.
6. Repository policy: forbidden paths, file types, oversized artifacts, and custom rules.
7. Fragmented and reconstructed values: bounded checks for secrets split across lines/files, concatenated constants, encoded forms (Base64, hex, URL encoding), nested JSON/YAML/TOML, connection strings, and related configuration values. Correlation must be bounded by candidate count, depth, expansion, bytes, and time.

Do not claim a credential is live based on its shape. Active verification is a separate opt-in capability and must not run during normal local scanning.

## Findings and secret storage

Persist only: stable finding ID, rule ID/version, category, confidence, severity, repository/path/line/commit, scan scope, and a keyed one-way fingerprint for deduplication. Store redacted context only. Never put raw matched credentials in normal database records, logs, notifications, or crash reports.

Protect the fingerprint key with Windows DPAPI, macOS Keychain, or Linux Secret Service. If protected storage is unavailable, disable cross-scan secret fingerprint persistence instead of falling back to plaintext.

Suppressions must be narrow (rule + path + fingerprint or bounded context), include a reason and timestamp, and must not suppress changed values or new occurrences. Never add a global ignore-secrets switch.

## Default policy

| Finding | Default |
|---|---|
| Private key or known provider credential format | Block |
| High-confidence token assignment with strong format match | Block |
| High entropy alone / possible credential | Warn |
| Personal data in source or commit message | Warn |
| Private key, credential export, or database dump file | Block or explicit review |
| Existing unchanged baseline finding | Report, do not newly block |
| New finding in a private repository | Same decision as public |

Never silently rewrite source code. Show safe redacted evidence and let the user edit staged content explicitly. Overrides must be deliberate, scoped to the current finding/commit/push, and recorded locally.

## Settings → Security

Expose the security controls in one dedicated settings page:

- **Security engine:** enabled by default; shows worker availability/version and last successful operation.
- **Protect Git Commit:** enabled by default; mandatory staged-candidate scan before GitManager creates a commit.
- **Protect Git Push:** enabled by default; mandatory outgoing-commit scan before GitManager starts a network push.
- **Push deep-scan threshold:** fixed safe default of more than one outgoing commit OR more than 100 combined additions/deletions. Advanced configuration may make this stricter; it must not silently weaken the default.
- **Repository Audit:** manual full audit and optional schedule.
- **Background deep scan:** enable/disable Betterleaks-style low-priority work, with visible resource limits and pause/resume.
- **Exceptions:** narrow, expiring, auditable finding exceptions.
- **Diagnostics:** worker status, scan queue, last errors, resource use, and redacted logs.

Disabling the engine or a protection gate requires a clear warning and an audit event. Repository-controlled config must never turn protection off.

## Performance and hostile-input safety

- Scan staged/outgoing deltas first; cache by Git object ID plus scanner/rule version and policy generation.
- Bind push cache entries to the outgoing commit-set fingerprint and remote/ref update.
- Bound worker count, file size, archive depth/expanded size, timeouts, and cancellation.
- Never execute repository scripts, hooks, build systems, or package managers during an audit.
- Treat archives and binary parsers as hostile input; isolate complex parsers where possible.
- Report skipped scopes. A partial, cancelled, timed-out, or failed mandatory scan must never be shown as clean.
- Keep local audit events for scan start/end, policy changes, overrides, and commit/push decisions without storing secrets.
- Betterleaks/deep background worker target: under 50 MB resident memory. Enforce this at the OS process boundary (Windows Job Object memory limit, and equivalent OS controls where available), rather than relying on estimates. Use one low-priority worker, bounded batches/buffers, and pause or terminate safely when the budget is exceeded.

## UI

### Main: Issues

Summary counts for Blocked, Needs review, Informational, and Last audit. Filters for repository, severity, category, scan scope, and new/existing. Each finding shows path, line, commit, rule, confidence, safe redacted excerpt, why it matched, and remediation. Actions include open file, stage/unstage path, mark reviewed, add narrow suppression, and targeted rescan. Show audit history and skipped-scope disclosures.

### Settings → Security

Show the engine state, Commit Guard, Push Guard, thresholds, background scan resource limits, exceptions, and recent security decisions. Clearly distinguish “security worker unavailable” from “no findings”. Push blocks must link to the exact outgoing commits and findings.

### Mini

Only surface actionable high-priority events, such as a blocked commit/push or new critical finding. Deep-link to the exact finding in Main. Never place secret snippets in notification text.

### Terminal-aware placement

Use Windows UI Automation caret bounds when the terminal exposes them; otherwise anchor to the terminal window's lower edge. If accessibility data is unavailable, use the normal movable Mini. Never steal focus or inject keystrokes.

## Implementation order

1. Define serializable scan request/result, finding, policy, and commit/push-decision contracts in gitmanager-core.
2. Add the supervised `gitmanager.security.server` operation executable under `gitmanager.server`; reuse the existing IPC lane and server-owned TaskManager/data persistence.
3. Gate the existing server-side commit operation. Test that changed indexes invalidate scans and client bypass cannot evade blocks.
4. Add Push Guard to every GitManager push entry point. Resolve outgoing commits, implement the one-commit/100-line fast path and the multi-commit/over-100-line deep path, and block before network transmission until allowed.
5. Add deterministic staged/outgoing-diff detectors and pinned scanner adapters behind the worker contract.
6. Add protected local persistence and narrow suppressions in `gitmanager.server`.
7. Add full-history and repository-configuration audits with resource limits.
8. Add Settings → Security, Main Issues UI, and Mini notifications using data returned by `gitmanager.server`.
9. Add deep background scanning with OS-enforced memory limits, pause/resume, cancellation, and crash recovery.
10. Fuzz parser/protocol boundaries and test bypasses, race conditions, push ref changes, resource ceilings, and worker restarts.

## Acceptance criteria

- A known test credential staged for commit blocks before a commit object/ref is created.
- The same credential is detected in a private repository.
- An index change between scan and commit aborts the commit.
- With default settings, every GitManager push path checks the exact outgoing commit set before network transmission.
- A single outgoing commit with at most 100 combined additions/deletions uses the fast path but still receives mandatory secret checks.
- More than one outgoing commit OR more than 100 combined additions/deletions uses the deep path.
- A changed remote/ref update or outgoing commit set invalidates the cached push decision.
- A block, timeout, unavailable worker, malformed result, or incomplete mandatory scan prevents the push by default.
- Disabling Push Guard requires an explicit Settings action and creates a durable audit event.
- Raw secrets never appear in logs, normal database records, notification text, or crash reports.
- Partial scans are never reported as clean.
- History scanning reports exposure without rewriting commits.
- Suppressing one finding does not suppress a changed secret or another occurrence.
- Disabling GPUI or bypassing client-side checks does not bypass server policy.
- Default scanning sends no repository content or findings over the network.


## Settings UI and diagnostics

Settings exposes the server-enforced **Protect Git Push** preference, defaulting to enabled. The preference is persisted in the existing server-owned AppPreferences record; repository configuration cannot override it.

The GPUI control is disabled when the sibling `gitmanager.security.server` executable is absent. Presence is only an installation check: before enabling the control in production, the server must expose a worker health/capability state over the existing authenticated IPC session. A present-but-crashed, incompatible, or unhealthy worker is unavailable and the server must report that state. The UI must never infer health solely from the file existing.

### Troubleshoot view

Provide a dedicated Troubleshoot section with three independently selectable sources:

- **App** — GPUI application logs.
- **Server** — `gitmanager.server` logs.
- **CloudNode** — logs only when CloudNode is configured and reachable.

The log viewer contract:

- Stream new entries while the view is open; show a clear disconnected/stale indicator if streaming stops.
- Search message text and structured fields; support source, severity, time range, and component filters.
- Preserve timestamps, severity, component, process/session identity, and correlation/task ID.
- Keep source selection and filters independent so an App error can be correlated with the matching Server/CloudNode entries.
- Clear logs per source, with a confirmation step. Clearing the viewer must not delete audit/security records or affect files outside the selected log store.
- Bound retained and streamed data; support pause/resume and copy selected entries.
- Redact credentials, tokens, private keys, and secret match contents before persistence or display.
- The App and Server log streams must be available without CloudNode. CloudNode is hidden/disabled until configured; it must not be represented as connected merely because an address is saved.

This requires a server-owned log-stream IPC operation plus an App-local log source and optional CloudNode forwarding. Do not fabricate sample log rows or ship inert search/filter/clear controls while those data sources are not connected.
