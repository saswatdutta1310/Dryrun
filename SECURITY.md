# Security Policy

## Reporting a vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, report them privately using GitHub Security Advisories:

- <https://github.com/saswatdutta1310/Dryrun/security/advisories/new>

Please include:

- A clear description of the issue and the affected crate or binary (`dryrun`, `dryrun-mcp`, `dryrun-core`, `dryrun-agent`, `dryrun-web`, etc.)
- Steps to reproduce or a minimal proof of concept
- Potential impact (for example, escaping the workspace root jail, bypassing sensitive-path blocks, or leaking session tokens)

## Security boundaries

Dryrun is designed around the following tested boundaries:

- **No `unsafe` Rust:** The workspace sets `unsafe_code = "forbid"` in `Cargo.toml`.
- **Workspace root jail:** Path resolution blocks traversal (`..`), absolute paths, and symlinks or junctions that escape the workspace root.
- **Sensitive-path policy:** Access to `.env`, `.ssh`, `.vscode`, `.dryrun`, `.dryrun_stage`, `.dryrun_undo`, and `.git/hooks` (case-insensitive) is blocked.
- **Agent isolation:** The built-in agent only has `shadow_*` file tools (no shell, network, or commit tools), wraps file contents in `[UNTRUSTED_FILE_DATA]` delimiters, and redacts matched secret patterns (`PEM` private keys, `sk-`/`ghp_`/`gho_`/`github_pat_`/`AKIA` tokens, `Bearer` tokens, and secret key-value lines) before writing SQLite event logs. Review cards flag likely secrets without exposing values, rather than blocking arbitrary secrets from being written or committed.
- **Local web server:** `dryrun web` binds to `127.0.0.1` only, requires a per-session 256-bit token, validates `Host` and `Origin` headers, and sets a strict `Content-Security-Policy`.

## Known design limits

- **Only Dryrun tool edits are protected:** Dryrun isolates file operations made through `dryrun-mcp` or `dryrun` CLI commands. Direct filesystem edits made outside Dryrun tools are not intercepted.
- **Advisory POSIX locks and Windows move gap:** On macOS and Linux, `flock` does not prevent non-cooperating processes from modifying files. On POSIX, tests cover `flock` contention, Office/LibreOffice lock-file checks, and preflight re-hashing through held file handles. On Windows, external lock contention is not covered by automated tests, and the file lock is released just before the file is moved, so another program could change it in that moment.
- **Crash-recoverable, not instantaneous commits:** Multi-file commits are protected by a write-ahead journal (`.dryrun_undo/tx-<id>/tx_journal.json`) and recover on reopen rather than being a single atomic OS syscall.
- **Local staging and undo folders:** Dryrun leaves `.dryrun_stage` and `.dryrun_undo` folders inside the working folder, and undo copies can contain private data. Add both `.dryrun_stage/` and `.dryrun_undo/` to `.gitignore` so they are not accidentally committed.
