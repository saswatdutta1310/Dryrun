# Dryrun

**Preview every AI file edit before it touches your real folder.**

[![CI](https://github.com/saswatdutta1310/Dryrun/actions/workflows/ci.yml/badge.svg)](https://github.com/saswatdutta1310/Dryrun/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Dryrun lets its built-in AI agent, an MCP client, or explicit `dryrun` file commands edit an isolated **shadow copy** of your folder first. You inspect a review card with every changed text line, spreadsheet cell/formula, PDF page, and automatic safety warning. Nothing in your real folder changes until you explicitly approve it, and any committed change can be undone.

---

## Contents

- [One-line install](#one-line-install)
- [60-second demo](#60-second-demo)
- [Using Dryrun](#using-dryrun)
  - [AI provider setup](#ai-provider-setup)
  - [Terminal TUI & CLI](#terminal-tui--cli)
  - [Local web interface](#local-web-interface)
  - [MCP server](#mcp-server)
- [Architecture](#architecture)
  - [Workspace layout](#workspace-layout)
  - [Transaction lifecycle & crash recovery](#transaction-lifecycle--crash-recovery)
- [Safety guarantees](#safety-guarantees)
- [Honest limits](#honest-limits)
- [Security & contributing](#security--contributing)
- [License](#license)

---

## One-line install

**macOS & Linux** (no administrator password needed):

```sh
curl -fsSL https://raw.githubusercontent.com/saswatdutta1310/Dryrun/main/install.sh | sh
```

**Windows (PowerShell)**:

```powershell
irm https://raw.githubusercontent.com/saswatdutta1310/Dryrun/main/install.ps1 | iex
```

Both installers download the matching release archive from GitHub Releases, verify its SHA-256 checksum against `SHA256SUMS.txt`, and install `dryrun` and `dryrun-mcp` into your user directory (`~/.local/bin` on macOS/Linux, `%LOCALAPPDATA%\Programs\Dryrun\bin` on Windows).

<details>
<summary>Build from source (requires Rust 1.92+)</summary>

```sh
git clone https://github.com/saswatdutta1310/Dryrun.git
cd Dryrun
cargo build --release
```

Compiled binaries are placed at `target/release/dryrun` and `target/release/dryrun-mcp`.

</details>

---

## 60-second demo

Try Dryrun right now in a practice folder—no AI API key required:

1. **Create a practice folder with one file:**

   ```sh
   mkdir dryrun-demo && cd dryrun-demo
   echo "Budget: $100" > notes.txt
   ```

2. **Start a shadow transaction and stage an edit:**

   ```sh
   dryrun begin
   dryrun write notes.txt "Budget: $250"
   ```

3. **Verify your real file is still untouched:**

   ```sh
   cat notes.txt
   # Output: Budget: $100
   ```

4. **Preview the review card:**

   ```sh
   dryrun preview
   ```

   Dryrun prints the exact diff (`-Budget: $100` / `+Budget: $250`), summary counts, and any risk flags.

5. **Approve (commit) the change, then undo it:**

   ```sh
   dryrun commit --yes
   cat notes.txt
   # Output: Budget: $250

   dryrun undo tx-1 --yes
   cat notes.txt
   # Output: Budget: $100
   ```

---

## Using Dryrun

### AI provider setup

Dryrun works with OpenAI or any OpenAI-compatible local model server (such as Ollama, LM Studio, or vLLM).

```sh
# Option A: OpenAI
export OPENAI_API_KEY="sk-..."

# Option B: Local OpenAI-compatible server (no API key required)
export DRYRUN_BASE_URL="http://localhost:11434/v1"
export DRYRUN_MODEL="llama3.2"
```

Environment variables:

| Variable | Purpose | Default |
| :--- | :--- | :--- |
| `OPENAI_API_KEY` | API key for OpenAI or compatible hosted endpoints | — |
| `DRYRUN_BASE_URL` / `OPENAI_BASE_URL` | Base URL for an OpenAI-compatible server | OpenAI hosted API |
| `DRYRUN_MODEL` / `OPENAI_MODEL` | Model identifier (overridden by `--model`) | `gpt-4o-mini` |
| `NO_COLOR` | Disable ANSI colors in terminal output | Unset |

### Terminal TUI & CLI

- **Interactive TUI:** Run `dryrun` with no arguments inside any folder. Type a task, watch live progress, press `Space` to select or deselect files, `c` to commit, or `r` to rewind.
- **One-shot task:** Run an AI task directly from the command line. Execution always stops at `preview` without touching your real folder:

  ```sh
  dryrun run "reconcile Q1_Expenses.xlsx and summarize changes"
  dryrun preview
  dryrun commit --tx tx-1 --only Q1_Expenses.xlsx
  ```

- **CLI commands:** `run "<task>"`, `web`, `begin`, `status`, `write`, `rm`, `mv`, `preview`, `commit`, `resolve`, `rollback`, `undo`, `history`
- **Common flags:** `--root <dir>`, `--data-dir <dir>`, `--model <name>`, `--tx <id>`, `--only <path>`, `--exclude <path>`, `--keep-mine`, `--keep-agent`, `--keep-both`, `--yes` (`-y`), `--json`, `--no-color`, `--help`, `--version`

### Local web interface

Start the embedded local web UI:

```sh
dryrun web
```

Dryrun binds to `127.0.0.1` on an available port and opens `http://127.0.0.1:<port>/?token=...` in your browser. From the web UI you can submit tasks, inspect diffs and risk flags, commit selected files, roll back, or undo previous transactions.

- `--port <n>`: Bind a specific localhost port
- `--no-open`: Print a one-time authenticated link to the terminal (never to logs) without launching a browser

### MCP server

Connect MCP-compatible AI clients over stdio using `dryrun-mcp`:

```sh
dryrun-mcp --root /path/to/folder
```

The MCP server exposes shadow-only tools (`shadow_begin`, `shadow_read`, `shadow_write`, `shadow_delete`, `shadow_rename`, `shadow_preview`, `shadow_undo`) and intentionally omits commit and conflict-resolution tools so a human must review and approve changes.

---

## Architecture

Dryrun separates **untrusted AI/tool execution** from **filesystem commit and recovery**. Every interface—TUI, CLI, Web UI, and MCP—drives the same core transaction engine (`ShadowEngine` implemented by `WorkspaceEngine`).

```mermaid
flowchart LR
    subgraph Interfaces
        CLI["dryrun CLI / TUI"]
        WEB["dryrun web (127.0.0.1)"]
        MCP["dryrun-mcp (stdio)"]
    end

    subgraph Agent["Agent & LLM Layer"]
        RUN["dryrun-agent (shadow_* tools only)"]
        LLM["dryrun-llm (OpenAI-compatible)"]
    end

    subgraph Core["Transaction & Diff Engine"]
        API["dryrun-api (ShadowEngine trait)"]
        CORE["dryrun-core (SQLite, BlobStore, RootJail, Journal)"]
        DIFF["dryrun-diff (Text, XLSX, PDF, Binary, Risk)"]
    end

    CLI --> RUN
    WEB --> RUN
    CLI --> API
    WEB --> API
    MCP --> API
    RUN --> LLM
    RUN --> API
    API --> CORE
    CORE --> DIFF
```

### Workspace layout

| Crate / App | Role |
| :--- | :--- |
| `crates/dryrun-api` | Core traits (`ShadowEngine`, `ReadView`), relative path validation (`RelPath`), transaction types (`TxId`, `TxState`, `Change`, `Conflict`, `Resolution`), and error types. |
| `crates/dryrun-core` | Shadow workspace engine (`WorkspaceEngine`): SQLite metadata/event store, content-addressed `BlobStore`, directory manifest scanner (`xxh3_128`), `RootJail` and sensitive-path policy, file locking, and crash-recovery journal. |
| `crates/dryrun-diff` | Pure byte-level diffing for UTF-8 text, `.xlsx` spreadsheets (cells & formulas), `.pdf` documents, binary files, rename detection, secret scanning, and risk flags. |
| `crates/dryrun-llm` | Streaming OpenAI-compatible client (`OpenAiProvider`) and OS keyring integration (`KeyringStore`). |
| `crates/dryrun-agent` | Bounded agent runner (`max_steps`, `max_tokens`, `CancelHandle`), shadow-only tool registry, `[UNTRUSTED_FILE_DATA]` prompt-injection wrapping, and secret redaction before SQLite persistence. |
| `crates/dryrun-web` | Embedded `axum` HTTP server bound to `127.0.0.1` with 256-bit `SessionToken` auth, `Host`/`Origin` validation, and strict CSP headers. |
| `crates/dryrun-testkit` | Deterministic folder fixtures and byte-for-byte snapshot comparison helpers used across integration tests. |
| `apps/dryrun-tui` | The `dryrun` binary: interactive terminal UI, scriptable CLI, and `dryrun web` launcher. |
| `apps/dryrun-mcp` | The `dryrun-mcp` binary: stdio MCP server restricted to approved `--root` directories and shadow-only tools. |

### Transaction lifecycle & crash recovery

Every transaction follows a strict state machine enforced by `dryrun-core`:

`Begin` → `Running` → `Preview` → `Preflight` → `Committing` → `Committed` (with transitions to `Conflict` or `RolledBack` when needed).

During `commit`, `dryrun-core` executes a write-ahead journal protocol before modifying real files:

1. **Preflight & Locks:** Acquires file locks in deterministic sorted order and re-hashes held handles to catch external edits made since `begin`.
2. **Stage (`Staged`):** Writes all selected changes into `.dryrun_stage/tx-<id>`, fsyncs them, and writes `.dryrun_undo/tx-<id>/tx_journal.json`.
3. **Backup (`BackingUp`):** Copies existing target files to `.dryrun_undo/tx-<id>/` and records undo metadata.
4. **Apply (`Applying` → `Committed`):** Moves/writes staged files into the workspace, preserving permissions, and marks the journal committed.

If a crash occurs during `BackingUp` or `Applying`, reopening the workspace automatically recovers the transaction to either the complete old state or the complete new state.

---

## Safety guarantees

Everything listed below is covered by automated tests in this repository:

- **Shadow isolation:** File writes, deletes, renames, rewinds, and rollbacks happen inside Dryrun's shadow store. Your real folder stays byte-for-byte unchanged until you run `commit`.
- **Root jail & sensitive-path blocking:** Dryrun confines all file operations to the target folder, blocking path traversal (`..`), absolute paths, and symlinks or junctions that escape the folder. Access to `.env`, `.ssh`, `.vscode`, `.dryrun`, `.dryrun_stage`, `.dryrun_undo`, and `.git/hooks` (case-insensitive) is blocked.
- **Agent sandbox & secret redaction:** The built-in AI runner only has shadow file tools—no shell execution, no network tools, and no commit tool. File contents read by the agent are wrapped in `[UNTRUSTED_FILE_DATA]` delimiters (with spoofed tags escaped), matched secret patterns (`PEM` private keys, `sk-`/`ghp_`/`gho_`/`github_pat_`/`AKIA` tokens, `Bearer` tokens, and secret key-value lines) are redacted before event logs are saved to SQLite, and runaway loops are stopped at configurable step (default `16`) and token (default `100,000`) caps without discarding staged work. Review cards also flag likely secrets without exposing their values; Dryrun does not block arbitrary secrets from being written or committed.
- **Conflict detection & undo:** If a real file changes outside Dryrun while you are previewing, `commit` detects the divergence (even same-size edits) and lets you choose `--keep-mine`, `--keep-agent`, or `--keep-both`. Committed transactions can be undone with `undo`, which stages an inverse transaction and refuses to silently overwrite newer external edits.
- **Local web security:** `dryrun web` binds to `127.0.0.1` only, requires a 256-bit per-session token, validates `Host` and `Origin` headers against the local port, and serves responses with a strict `Content-Security-Policy`.

---

## Honest limits

- **Commit is crash-recoverable, not instantaneous:** Operating systems do not provide a single atomic syscall to update multiple files at once. During `commit`, Dryrun stages files in `.dryrun_stage/`, fsyncs them, writes a write-ahead journal (`tx_journal.json`) in `.dryrun_undo/`, backs up originals, and then applies the changes (`Staged` → `BackingUp` → `Applying` → `Committed`). If power is lost or the process crashes mid-commit, partial state can exist on disk until Dryrun reopens the workspace and recovers to either the complete old state or the complete new state (tested via injected crash failpoints in `dryrun-core`).
- **File locks have platform limits:** On macOS and Linux, Dryrun uses `flock`, which is advisory—other applications that ignore `flock` are not prevented by the OS kernel from editing a file. On POSIX, tests cover `flock` contention, Microsoft Office (`~$<name>`) and LibreOffice (`.~lock.<name>#`) lock-file detection, and preflight re-hashing of held file handles. On Windows, sorted lock acquisition is tested, whereas external Windows lock contention is not covered by automated tests, and the file lock is released just before the file is moved, so another program could change the file in that moment.
- **Local staging and undo folders remain in the working folder:** Dryrun leaves `.dryrun_stage` and `.dryrun_undo` folders inside the working folder, and undo copies can contain private data. Add both `.dryrun_stage/` and `.dryrun_undo/` to `.gitignore` so they are not accidentally committed.
- **One open transaction per folder:** Dryrun enforces a single open transaction per workspace root and rejects nested workspace roots to avoid overlapping shadow states.
- **Bounded diffing and hashing:** Oversized text files and malformed/oversized `.xlsx` workbooks are bounded to avoid out-of-memory failures, and very large files use sampled hashing in the manifest.

---

## Security & contributing

- **Security policy:** See [SECURITY.md](SECURITY.md) for private vulnerability reporting and security boundaries.
- **Contributing:** See [CONTRIBUTING.md](CONTRIBUTING.md) for Rust setup, required CI checks, and commit conventions.

---

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
