# GitManager Security Server

**Status:** Planned  
**Scope:** Architecture and implementation plan only. This document does not describe completed functionality.

## Purpose

`gitmanager.security.server` is GitManager's security orchestration process. It owns security policy decisions and coordinates repository scanning, secret detection, background audits, and security-related task state.

The desktop UI must not be the authority for security decisions. A caller must not be able to bypass a required scan by invoking a different commit path, CLI command, or service request.

The design has four parts:

- **`gitmanager.security.server.exe`** — long-lived security process, policy enforcement, scan scheduling, scanner coordination, and security IPC.
- **`gitmanager-security-scanner` Rust crate** — GitManager-owned detection and analysis engine.
- **Gitleaks** — fast secret-detection pass for staged changes and commit-boundary checks.
- **Betterleaks** — optional, low-priority deep/background audit engine, with a strict resource budget.

The existing `gitmanager.service` remains the owner of Git operations, repository state, and task execution. The security server integrates with it through a narrow authenticated interface; it must not become a second Git backend.

## Process responsibilities and boundaries

### `gitmanager.exe` (desktop)

- Presents security status, findings, policy explanations, and user actions.
- Displays scan progress and history supplied by the security server/service.
- Requests scans, configuration changes, and approved exceptions.
- Does not decide whether a commit is allowed.
- Does not receive raw secret values by default.

### `gitmanager.service.exe` (Git/service process)

- Owns repository discovery and Git worktree operations.
- Resolves the exact staged index/tree that will be committed.
- Requests a security decision for that exact commit candidate.
- Enforces the returned decision before creating the commit.
- Publishes durable task records and repository events.
- Rejects commit requests if mandatory security policy cannot be evaluated, unless an explicit administrator/user policy defines a narrowly scoped offline behavior.

### `gitmanager.security.server.exe`

- Loads and validates security policy.
- Authenticates local IPC clients and checks caller permissions.
- Schedules and supervises scanner workers.
- Coordinates Gitleaks, the custom scanner, and Betterleaks.
- Correlates findings across files and scan passes.
- Returns a policy decision bound to the repository, index/tree identity, policy generation, and scan result.
- Persists finding metadata, scan state, audit events, and suppression/exception records.
- Enforces worker resource limits and handles worker failure/restart.

### `gitmanager-security-scanner` crate

This is the owned detection library, not another user-facing executable. It provides bounded parsing, normalization, candidate extraction, correlation, confidence scoring, and finding construction. It must not execute repository code, hooks, build scripts, or arbitrary commands.

### Embedded scanner engines

- **Gitleaks:** fast pass over staged changes and relevant commit content. It is a detector, not the policy authority.
- **Betterleaks:** deep audit engine, run at low priority in the background or on explicit user request. It must be supervised as an untrusted/resource-constrained worker even when embedded or launched as a child process.

The integration should begin with explicit interfaces and worker boundaries. Do not split every scanner into a separate permanent daemon unless a real crash, privilege, or isolation boundary requires it.

## Security decision flow

1. The service resolves the repository and exact staged index/tree to be committed.
2. It creates a stable scan request containing repository identity, worktree identity, candidate tree/index fingerprint, changed paths, and policy generation.
3. The security server validates the request and checks whether a valid result already exists for the exact same candidate and policy generation.
4. It runs the mandatory fast checks: Gitleaks and the custom scanner's commit-boundary rules.
5. The security server evaluates findings against policy and returns one of:
   - `allow`
   - `deny`
   - `needs_review`
   - `unavailable`
6. The decision is bound to the candidate fingerprint and policy generation. A changed index, changed policy, expired result, or changed repository identity invalidates it.
7. The service revalidates that the candidate has not changed, then enforces the decision before creating the commit.
8. The service records the decision and scan operation in durable task/audit history.

A UI-only warning is not enforcement. A caller must not be able to submit an alternate commit request that skips the security decision.

### Failure behavior

- Mandatory scanner unavailable, timed out, crashed, or returned an invalid response: fail closed by default.
- Explicit policy may permit a documented emergency override. It must require an authenticated actor, a reason, a narrow scope, and an audit event.
- Never silently convert scanner errors into an allow decision.
- Do not hold repository locks while waiting on long-running deep scans. The commit-boundary check should operate on a stable candidate snapshot and revalidate immediately before commit.

## Scanner responsibilities

### Fast commit-boundary scan

- Scan staged content, not merely working-tree files.
- Include renamed/copied files and relevant staged metadata.
- Detect common credentials, tokens, private keys, connection strings, cloud credentials, and high-confidence secret formats.
- Respect binary/large-file limits and report skipped content explicitly.
- Return structured findings with rule ID, category, path, line/range where safe, confidence, detector, and evidence fingerprint.
- Avoid returning or logging the complete secret value.

Gitleaks should be configured and invoked through a pinned, controlled integration. Its version, rule configuration, invocation mode, and output schema must be recorded in diagnostics. Do not let repository-local configuration silently weaken GitManager's mandatory rules.

### Custom scanner

The Rust crate should cover cases where simple pattern matching is insufficient:

- Fragmented credentials split across adjacent constants, lines, or files.
- Concatenated strings and common source-level construction patterns.
- Base64, hex, URL-encoded, and other bounded encoding variants.
- Nested JSON, YAML, TOML, dotenv, and configuration structures.
- Private-key material split across related files or generated fragments.
- Connection strings and credential-bearing URLs.
- Related configuration values that become sensitive when correlated.
- Common credential-generation and reconstruction patterns.

Use bounded normalization and correlation. Every transformation needs limits on input size, output expansion, nesting depth, candidate count, and CPU time. Findings must explain the evidence category without exposing secret material in logs or the UI.

Do not claim to find arbitrary zero-days or prove that code is safe. This component is a defensive repository scanner; it must not execute project code or attempt exploit payloads.

### Betterleaks deep audit

- Runs at idle/low priority and yields to foreground work.
- Processes small batches and supports pause, resume, and cancellation.
- Uses incremental state so a small change does not require rescanning every unchanged file.
- Has bounded archive recursion, file sizes, decoding expansion, nesting, and total work.
- Can be started manually for a full repository audit.
- Must not block normal Git operations or the commit-boundary scan.

**Memory budget:** target below 50 MB resident memory for the background Betterleaks worker. This is a hard operational budget, not a best-effort aspiration. On Windows, enforce it with a Job Object process memory limit where the worker is a child process. If it is hosted in-process, isolate it in a separately constrained worker process instead; an in-process estimate is not sufficient enforcement. Record peak working set/private bytes and terminate or pause the worker safely when it exceeds its budget. Use one worker by default, bounded queues, small read buffers, and no whole-repository content cache.

## Resource and concurrency policy

- Separate foreground commit scans from background audits.
- Give commit-boundary scans reserved capacity and bounded deadlines.
- Run at most one Betterleaks deep-scan worker per user session by default.
- Apply per-repository and global queue limits.
- Bound open files, archive expansion, file size, total bytes, parser depth, and findings per file.
- Avoid unbounded task spawning and unbounded result buffers.
- Use cancellation tokens and cooperative checkpoints.
- Keep CPU/disk priority low for background scans; do not rely on thread priority alone for memory safety.
- Persist enough progress to resume safely after a crash without trusting partially written results.

## IPC and trust model

Use authenticated local IPC between the desktop, service, and security server. Reuse the established GitManager service IPC conventions where possible rather than introducing a second unrelated protocol.

Every request should include a protocol version, request ID, caller identity, and bounded payload. The server must authorize operations by caller role; being able to connect to the pipe/socket must not imply permission to change policy or suppress findings.

Suggested operations:

- `security.health`
- `security.capabilities`
- `security.scan.commit-candidate`
- `security.scan.repository`
- `security.scan.status`
- `security.scan.cancel`
- `security.scan.pause` / `security.scan.resume`
- `security.findings.list`
- `security.finding.details`
- `security.policy.get`
- `security.policy.update`
- `security.exception.request`
- `security.audit.query`

Do not expose a general-purpose command execution endpoint. Do not accept arbitrary executable paths or scanner arguments from the UI or repository content.

## Finding and evidence storage

Persist structured metadata, not plaintext secrets.

A finding record should include:

- Stable finding ID and schema version.
- Repository/worktree identity.
- Relative path and safe location metadata.
- Rule ID, detector, category, severity, and confidence.
- First-seen/last-seen timestamps and scan operation ID.
- Candidate tree/index fingerprint and policy generation.
- Status: open, resolved, ignored, or accepted exception.
- Evidence fingerprint sufficient for deduplication without storing the secret.
- Redacted explanation and remediation guidance.

Raw secret values must not be written to logs, task history, crash reports, telemetry, or ordinary database fields. If a detector needs transient secret bytes for comparison, keep them in memory only for the shortest possible period and avoid debug formatting.

Exceptions/suppressions must be scoped to a rule and path or finding, carry an expiry where appropriate, record the actor and reason, and be auditable. A repository file must never be able to add its own trusted suppression for mandatory GitManager rules.

## TaskManager and Mini integration

Security operations should use the existing TaskManager lifecycle rather than inventing a separate UI-only progress system.

Task types:

- Commit security check
- Repository quick scan
- Deep audit
- Scheduled background scan
- Policy refresh / scanner update validation

Each task needs a stable ID, repository identity, state, progress, start/update/end timestamps, cancellation state, result summary, and failure reason. Persist task history. The Mini should display current state and allow safe pause/cancel actions where supported.

Findings should be grouped by repository and scan, with clear severity and remediation. The UI should show file/line context and redacted evidence by default; revealing sensitive evidence should require an explicit action and should never copy it to logs.

## Updates, integrity, and configuration

- Pin scanner engine versions and verify update artifacts before activation.
- Do not download and execute arbitrary rule bundles.
- Treat rule/config updates as versioned, validated data with rollback.
- Keep mandatory baseline rules separate from user-custom rules.
- Record scanner engine versions and rule-set hashes in every scan result.
- Reject malformed, oversized, or unknown configuration fields safely.
- Protect policy and state files with per-user filesystem permissions and atomic writes.
- Do not store provider credentials or repository secrets in scanner configuration.

## Observability and audit trail

Expose a machine-readable health snapshot:

- Process PID, version, uptime, restart count.
- IPC status and protocol version.
- Scanner engine availability and versions.
- Queue depth and active worker count.
- Last successful commit scan and deep audit.
- Current resource use and configured limits.
- Worker crashes, timeouts, and budget violations.
- Policy generation and last policy update.

Audit security-sensitive events: policy changes, engine/rule updates, allow/deny decisions, exceptions, scan cancellations, worker termination, and override use. Redact credentials and secret values.

## Proposed repository layout

The exact crate boundaries should be confirmed against the current workspace before implementation. Proposed shape:

```text
crates/
  gitmanager-security-scanner/
    Cargo.toml
    src/
      lib.rs
      model/
      rules/
      normalize/
      correlate/
      parsers/
      limits/
      tests/
  gitmanager-security-server/
    Cargo.toml
    src/
      main.rs
      ipc/
      policy/
      scheduler/
      workers/
      persistence/
      audit/
      supervisor/
docs/
  gitmanager-security-server.md
```

The scanner crate owns analysis primitives and deterministic tests. The server owns process lifecycle, IPC, policy, persistence, and worker supervision. Git operations remain in `gitmanager.service`.

## Delivery order

1. **Contract and threat model:** define process ownership, IPC authorization, commit-candidate identity, decision semantics, and failure behavior.
2. **Server skeleton:** add the security server process, health endpoint, authenticated IPC, version negotiation, and supervised startup/shutdown.
3. **Policy gate:** connect the service's commit path to a candidate-bound security decision; add bypass-resistance tests before enabling enforcement by default.
4. **Fast scanning:** integrate pinned Gitleaks and basic custom scanner rules for staged content.
5. **Custom analysis:** add bounded normalization, parsing, fragmentation detection, and cross-file correlation.
6. **Durable findings/tasks:** persist scan state, finding metadata, task history, and audit events.
7. **Deep audit worker:** integrate Betterleaks with enforced memory/CPU/I/O limits, pause/resume, incremental scanning, and crash recovery.
8. **UI and Mini:** expose health, findings, task progress, exceptions, and policy status.
9. **Hardening and release:** fuzz parsers/protocol boundaries, test resource ceilings, verify upgrade/rollback, and exercise crash/restart behavior.

Do not enable mandatory commit blocking until the service integration, candidate binding, and bypass tests are complete.

## Required tests

### Enforcement and race tests

- Alternate commit entry points cannot bypass the security gate.
- A scan result for one index/tree cannot authorize a different candidate.
- Index changes between scan and commit invalidate the decision.
- Policy changes invalidate cached decisions.
- Scanner timeout/crash/malformed output never silently allows a commit.
- Emergency override requires authorization and creates a durable audit event.

### Scanner tests

- Known test credentials are detected without exposing values in logs.
- Fragmented and encoded test credentials are detected within configured bounds.
- False-positive fixtures are tracked and regression-tested.
- Binary, huge, deeply nested, malformed, and adversarial inputs terminate within limits.
- Archive bombs and expansion attacks are stopped by byte/depth/entry budgets.
- Repository-controlled configuration cannot disable mandatory rules.

### Resource and lifecycle tests

- Betterleaks stays within the enforced memory limit under large-repository stress.
- Background scans yield to foreground commit scans.
- Pause, resume, cancel, process restart, and interrupted batches preserve consistent task state.
- Queue saturation returns a bounded, explicit response.
- Worker crashes do not crash the service or desktop.
- Shutdown drains or checkpoints work without corrupting persistence.

### Privacy tests

- Secret values do not appear in logs, telemetry, crash reports, IPC diagnostics, or task history.
- Finding evidence is redacted by default.
- Exception and policy changes are attributable and auditable.

## Open decisions before implementation

- Whether the security server is always started by `crash_helper` or lazily started by the service.
- Exact IPC transport and protocol versioning, reusing current GitManager conventions.
- Persistence backend and retention policy for findings/audit events.
- Whether Betterleaks is embedded as a library or supervised as a child process. The memory requirement favors a separately constrained worker process.
- Policy defaults for unavailable scanners and emergency override authority.
- Whether scan scheduling is per repository, per worktree, or per user session.
