# Dryrun

**Preview every AI file edit before it touches your real folder.**

Dryrun lets an AI assistant (or you, from the command line) edit a **shadow copy** of your folder first. You see a clear review card with every changed line, spreadsheet cell, or PDF page, plus automatic safety warnings. Nothing in your real folder changes until you approve it—and if you change your mind later, you can undo it.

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

Both installers download the matching release archive from GitHub Releases, verify its SHA-256 checksum, and install `dryrun` and `dryrun-mcp` into your user directory (`~/.local/bin` on macOS/Linux, `%LOCALAPPDATA%\Programs\Dryrun\bin` on Windows).

<details>
<summary>Build from source (requires Rust 1.92+)</summary>

```sh
git clone https://github.com/saswatdutta1310/Dryrun.git
cd Dryrun
cargo build --release
```

The binaries are placed in `target/release/dryrun` and `target/release/dryrun-mcp`.

</details>

---

## 60-second demo

Want to see how Dryrun protects your files right now—without even needing an AI API key?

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

3. **Check your real file—it is still untouched:**

   ```sh
   cat notes.txt
   # Output: Budget: $100
   ```

4. **Preview the review card:**

   ```sh
   dryrun preview
   ```

   Dryrun shows the exact diff (`-Budget: $100` / `+Budget: $250`) and any risk flags.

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

## Using Dryrun with AI

Dryrun works with OpenAI or any OpenAI-compatible local model server (such as Ollama, LM Studio, or vLLM).

Set your API key (or local server URL):

```sh
# Option A: OpenAI
export OPENAI_API_KEY="sk-..."

# Option B: Local OpenAI-compatible server (no API key required)
export DRYRUN_BASE_URL="http://localhost:11434/v1"
export DRYRUN_MODEL="llama3.2"
```

*(Optional)* Override the default model (`gpt-4o-mini`) with `--model <name>` or `DRYRUN_MODEL` / `OPENAI_MODEL`.

### Terminal use

- **Interactive terminal app (TUI):** Run `dryrun` with no arguments inside any folder. Type a task, watch progress, press `Space` to select or deselect individual files, `c` to commit, or `r` to rewind.
- **One-shot command:** Run a task directly from the shell. It always stops at `preview` without modifying your real folder:

  ```sh
  dryrun run "reconcile Q1_Expenses.xlsx and summarize changes"
  dryrun preview
  dryrun commit --tx tx-1 --only Q1_Expenses.xlsx
  ```

- **Scriptable CLI flags:** Use `--only <path>`, `--exclude <path>`, `--json`, and `--no-color` (or `NO_COLOR=1`) for automation.

### Web use

Prefer a browser interface? Start the local web UI:

```sh
dryrun web
```

Dryrun opens a local-only web page in your browser (`http://127.0.0.1:<port>/?token=...`) where you can submit tasks, inspect diffs and risk flags, approve selected files, roll back, or undo past transactions.

Use `--port <n>` to choose a port or `--no-open` to print the URL without launching a browser.

### MCP server

Dryrun also includes `dryrun-mcp` for connecting MCP-compatible AI clients over stdio:

```sh
dryrun-mcp --root /path/to/folder
```

The MCP server exposes shadow-only tools (`shadow_begin`, `shadow_read`, `shadow_write`, `shadow_delete`, `shadow_rename`, `shadow_preview`, `shadow_undo`) and intentionally does not expose commit or conflict-resolution tools—a human must review and commit.

---

## Safety guarantees

Everything listed below is covered by automated tests in this repository:

- **Shadow isolation:** File writes, deletes, renames, rewinds, and rollbacks happen inside Dryrun's shadow store. Your real folder stays byte-for-byte unchanged until you run `commit`.
- **Root jail & sensitive-path blocking:** Dryrun confines all file operations to the target folder, blocking path traversal (`..`), absolute paths, and symlinks or junctions that escape the folder. Access to `.env`, `.ssh`, `.vscode`, `.dryrun`, `.dryrun_stage`, `.dryrun_undo`, and `.git/hooks` (case-insensitive) is blocked.
- **Agent sandbox & secret redaction:** The built-in AI runner only has shadow file tools—no shell execution, no network tools, and no commit tool. File contents read by the agent are wrapped in `[UNTRUSTED_FILE_DATA]` delimiters (with spoofed tags escaped), common tokens/private keys/passwords are redacted before event logs are saved to SQLite, and runaway loops are stopped at configurable step (default `16`) and token (default `100,000`) caps without discarding staged work.
- **Conflict detection & undo:** If a real file changes outside Dryrun while you are previewing, `commit` detects the divergence (even same-size edits) and lets you choose `--keep-mine`, `--keep-agent`, or `--keep-both`. Committed transactions can be undone with `undo`, which stages an inverse transaction and refuses to silently overwrite newer external edits.
- **Local web security:** `dryrun web` binds to `127.0.0.1` only, requires a 256-bit per-session token, validates `Host` and `Origin` headers against the local port, and serves responses with a strict `Content-Security-Policy`.

## Honest limits

- **Commit is crash-recoverable, not instantaneous:** Operating systems do not provide a single atomic syscall to update multiple files at once. During `commit`, Dryrun stages files in `.dryrun_stage/`, fsyncs them, writes a write-ahead journal (`tx_journal.json`) in `.dryrun_undo/`, backs up originals, and then applies the changes (`Staged` -> `BackingUp` -> `Applying` -> `Committed`). If power is lost or the process crashes mid-commit, partial state can exist on disk until Dryrun reopens the workspace and recovers to either the complete old state or the complete new state (tested via injected crash failpoints in `dryrun-core`).
- **POSIX file locks are advisory:** On macOS and Linux, Dryrun uses `flock`, which is advisory—other applications that ignore `flock` are not prevented by the OS kernel from editing a file. To catch common desktop editors anyway, Dryrun also checks for Microsoft Office (`~$<name>`) and LibreOffice (`.~lock.<name>#`) lock files and re-hashes held file handles during preflight. (On Windows, files are opened with exclusive share mode.)
- **One open transaction per folder:** Dryrun enforces a single open transaction per workspace root and rejects nested workspace roots to avoid overlapping shadow states.
- **Bounded diffing and hashing:** Oversized text files and malformed/oversized `.xlsx` workbooks are bounded to avoid out-of-memory failures, and very large files use sampled hashing in the manifest.

---

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
