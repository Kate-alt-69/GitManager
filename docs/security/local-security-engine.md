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

## Three scan modes

### Commit Guard

Run synchronously against the exact Git index that will be committed:
1. Acquire the existing per-repository operation lock.
2. Capture the index tree OID and staged diff.
3. Scan staged additions, filenames, commit message, author metadata, and supported binary content.
4. Re-check the index tree OID immediately before commit. Abort if it changed.
5. Return allow, warn, or block with structured findings and policy version.
6. Create the commit only if the scanned index still matches and policy permits it.

Enforcement belongs inside the server-side commit operation, not just the GPUI button. Git hooks are useful extra coverage but can be bypassed and are not the security boundary.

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

Never silently rewrite source code. Show safe redacted evidence and let the user edit staged content explicitly. Overrides must be deliberate, scoped to the current finding/commit, and recorded locally.

## Performance and hostile-input safety

- Scan staged deltas first; cache by Git object ID plus scanner/rule version.
- Bound worker count, file size, archive depth/expanded size, timeouts, and cancellation.
- Never execute repository scripts, hooks, build systems, or package managers during an audit.
- Treat archives and binary parsers as hostile input; isolate complex parsers where possible.
- Report skipped scopes. A partial, cancelled, timed-out, or failed scan must never be shown as clean.
- Keep local audit events for scan start/end, policy changes, overrides, and commit decisions without storing secrets.

## UI

### Main: Issues

Summary counts for Blocked, Needs review, Informational, and Last audit. Filters for repository, severity, category, scan scope, and new/existing. Each finding shows path, line, commit, rule, confidence, safe redacted excerpt, why it matched, and remediation. Actions include open file, stage/unstage path, mark reviewed, add narrow suppression, and targeted rescan. Show audit history and skipped-scope disclosures.

### Mini

Only surface actionable high-priority events, such as a blocked commit or new critical finding. Deep-link to the exact finding in Main. Never place secret snippets in notification text.

### Terminal-aware placement

Use Windows UI Automation caret bounds when the terminal exposes them; otherwise anchor to the terminal window's lower edge. If accessibility data is unavailable, use the normal movable Mini. Never steal focus or inject keystrokes.

## Implementation order

1. Define serializable finding, scan request/result, policy, and commit-decision contracts in gitmanager-core.
2. Add deterministic staged-diff and working-tree detectors behind the existing scan-engine feature.
3. Expose authenticated IPC commands through crash_helper; server owns repository locking and index consistency.
4. Gate the existing server-side commit operation. Test that changed indexes invalidate scans and client bypass cannot evade blocks.
5. Add protected local persistence and narrow suppressions.
6. Add full-history and repository-configuration audits with resource limits.
7. Add Main Issues UI and Mini notifications.
8. Consider optional maintained scanner adapters only after pinning versions, verifying checksums/signatures, reviewing licenses, and ensuring they cannot replace the server-side gate.

## Acceptance criteria

- A known test credential staged for commit blocks before a commit object/ref is created.
- The same credential is detected in a private repository.
- An index change between scan and commit aborts the commit.
- Raw secrets never appear in logs, normal database records, notification text, or crash reports.
- Partial scans are never reported as clean.
- History scanning reports exposure without rewriting commits.
- Suppressing one finding does not suppress a changed secret or another occurrence.
- Disabling GPUI or bypassing client-side checks does not bypass server policy.
- Default scanning sends no repository content or findings over the network.