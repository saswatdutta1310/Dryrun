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

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
