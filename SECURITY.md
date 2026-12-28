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
- **Agent isolation:** The built-in agent only has `shadow_*` file tools (no shell, network, or commit tools), wraps file contents in `[UNTRUSTED_FILE_DATA]` delimiters, and redacts common secret patterns before writing SQLite event logs.
- **Local web server:** `dryrun web` binds to `127.0.0.1` only, requires a per-session 256-bit token, validates `Host` and `Origin` headers, and sets a strict `Content-Security-Policy`.

## Known design limits

- **POSIX locks are advisory:** On macOS and Linux, `flock` does not prevent non-cooperating processes from modifying files. Dryrun mitigates this with Office/LibreOffice lock-file checks and preflight re-hashing through held file handles.
- **Crash-recoverable, not instantaneous commits:** Multi-file commits are protected by a write-ahead journal (`.dryrun_undo/tx-<id>/tx_journal.json`) and recover on reopen rather than being a single atomic OS syscall.
