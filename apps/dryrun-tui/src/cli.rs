//! CLI argument parsing and command execution against [`ShadowEngine`].

use std::collections::BTreeSet;
use std::env;
use std::io::{BufRead, Write};

#[cfg(feature = "agent")]
use dryrun_agent::{AgentConfig, AgentError, run_task};
use dryrun_api::{Error, RelPath, Resolution, Selection, ShadowEngine, TxId};
use dryrun_core::WorkspaceEngine;
#[cfg(feature = "agent")]
use dryrun_llm::LlmProvider;

use crate::render::{
    build_review_card, format_engine_error, render_ack, render_begin, render_commit_report,
    render_history, render_review_card, render_status,
};
#[cfg(feature = "agent")]
use crate::render::{json_str, paint};

/// Output formatting configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutputConfig {
    /// Emit machine-readable JSON instead of human-readable text.
    pub json: bool,
    /// Disable ANSI color escape sequences (`NO_COLOR` or `--no-color`).
    pub no_color: bool,
}

impl OutputConfig {
    /// Builds an [`OutputConfig`] honoring `NO_COLOR` from the environment.
    #[must_use]
    pub fn from_env() -> Self {
        let no_color = env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        Self {
            json: false,
            no_color,
        }
    }

    /// Builds an [`OutputConfig`] from CLI flags and `NO_COLOR`.
    #[must_use]
    pub fn from_args_and_env(args: &[String]) -> Self {
        let mut cfg = Self::from_env();
        for arg in args {
            match arg.as_str() {
                "--json" => cfg.json = true,
                "--no-color" => cfg.no_color = true,
                _ => {}
            }
        }
        cfg
    }
}

/// Actionable CLI error stating what happened and what to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    /// Description of what went wrong.
    pub what: String,
    /// Concrete next step for the user.
    pub next: String,
}

impl CliError {
    /// Creates a new [`CliError`].
    #[must_use]
    pub fn new(what: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            next: next.into(),
        }
    }

    /// Formats and writes the error to `writer`.
    pub fn write_to(&self, writer: &mut dyn Write, config: &OutputConfig) -> std::io::Result<()> {
        if config.json {
            writeln!(
                writer,
                "{{\"ok\":false,\"error\":{},\"next_step\":{}}}",
                crate::render::json_str(&self.what),
                crate::render::json_str(&self.next)
            )
        } else {
            let tag = crate::render::paint("[ERROR]", "31;1", config);
            writeln!(writer, "{tag} {} Next: {}", self.what, self.next)
        }
    }
}

impl From<Error> for CliError {
    fn from(err: Error) -> Self {
        let (what, next) = format_engine_error(&err);
        Self { what, next }
    }
}

/// Executes a single CLI invocation against `engine` using the provided I/O streams.
pub fn run_with_io(
    args: &[String],
    engine: &mut dyn ShadowEngine,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    base_config: &OutputConfig,
) -> Result<(), CliError> {
    let mut config = *base_config;
    let mut yes = false;
    let mut tx_override: Option<TxId> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut only: Vec<String> = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    let mut resolution_flag: Option<Resolution> = None;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => config.json = true,
            "--no-color" => config.no_color = true,
            "--yes" | "-y" => yes = true,
            "--keep-mine" => resolution_flag = Some(Resolution::KeepMine),
            "--keep-agent" => resolution_flag = Some(Resolution::KeepAgent),
            "--keep-both" => resolution_flag = Some(Resolution::KeepBoth),
            "--tx" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing transaction ID after '--tx'.",
                        "Pass a transaction ID like '--tx tx-1' or '--tx 1'.",
                    )
                })?;
                tx_override = Some(parse_tx_id(raw)?);
            }
            "--only" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing path after '--only'.",
                        "Pass a relative path, e.g. '--only notes.txt'.",
                    )
                })?;
                only.push(raw.clone());
            }
            "--exclude" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing path after '--exclude'.",
                        "Pass a relative path, e.g. '--exclude secret.txt'.",
                    )
                })?;
                exclude.push(raw.clone());
            }
            "-h" | "--help" => {
                write_help(output).map_err(io_err)?;
                return Ok(());
            }
            "-V" | "--version" => {
                writeln!(output, "dryrun {}", env!("CARGO_PKG_VERSION")).map_err(io_err)?;
                return Ok(());
            }
            other if other.starts_with('-') => {
                return Err(CliError::new(
                    format!("Unknown flag '{other}'."),
                    "Run 'dryrun --help' to see supported flags.",
                ));
            }
            other => positional.push(other.to_owned()),
        }
        i += 1;
    }

    let Some(cmd) = positional.first().map(String::as_str) else {
        write_help(output).map_err(io_err)?;
        return Ok(());
    };

    match cmd {
        "begin" => {
            let tx = engine.begin()?;
            writeln!(output, "{}", render_begin(tx, &config)).map_err(io_err)?;
        }
        "status" => {
            let tx = resolve_tx(engine, tx_override)?;
            let status = engine.status(tx)?;
            writeln!(output, "{}", render_status(&status, &config)).map_err(io_err)?;
        }
        "write" => {
            let (raw_path, contents) = match (positional.get(1), positional.get(2)) {
                (Some(p), Some(c)) => (p, c),
                _ => {
                    return Err(CliError::new(
                        "Command 'write' requires <path> and <contents>.",
                        "Run 'dryrun write <path> <contents>'.",
                    ));
                }
            };
            let tx = resolve_tx(engine, tx_override)?;
            let path = RelPath::new(raw_path)?;
            engine.write(tx, &path, contents.as_bytes())?;
            writeln!(
                output,
                "{}",
                render_ack("write", tx, Some(path.as_str()), None, &config)
            )
            .map_err(io_err)?;
        }
        "rm" => {
            let raw_path = positional.get(1).ok_or_else(|| {
                CliError::new("Command 'rm' requires <path>.", "Run 'dryrun rm <path>'.")
            })?;
            let tx = resolve_tx(engine, tx_override)?;
            let path = RelPath::new(raw_path)?;
            engine.delete(tx, &path)?;
            writeln!(
                output,
                "{}",
                render_ack("rm", tx, Some(path.as_str()), None, &config)
            )
            .map_err(io_err)?;
        }
        "mv" => {
            let (raw_from, raw_to) = match (positional.get(1), positional.get(2)) {
                (Some(f), Some(t)) => (f, t),
                _ => {
                    return Err(CliError::new(
                        "Command 'mv' requires <from> and <to>.",
                        "Run 'dryrun mv <from> <to>'.",
                    ));
                }
            };
            let tx = resolve_tx(engine, tx_override)?;
            let from = RelPath::new(raw_from)?;
            let to = RelPath::new(raw_to)?;
            engine.rename(tx, &from, &to)?;
            writeln!(
                output,
                "{}",
                render_ack("mv", tx, Some(from.as_str()), Some(to.as_str()), &config)
            )
            .map_err(io_err)?;
        }
        "preview" => {
            let tx = resolve_tx(engine, tx_override)?;
            let card = build_review_card(engine, tx)?;
            write!(output, "{}", render_review_card(&card, &config)).map_err(io_err)?;
        }
        "commit" => {
            let tx = resolve_tx(engine, tx_override)?;
            let selection = build_selection(engine, tx, &only, &exclude)?;

            if !yes {
                if config.json {
                    return Err(CliError::new(
                        "Commit confirmation is required in non-interactive JSON mode.",
                        "Re-run with '--yes' after reviewing 'dryrun preview --json'.",
                    ));
                }
                let card = build_review_card(engine, tx)?;
                write!(output, "{}", render_review_card(&card, &config)).map_err(io_err)?;
                write!(output, "Commit changes for {tx}? [y/N]: ").map_err(io_err)?;
                output.flush().map_err(io_err)?;
                let mut answer = String::new();
                input.read_line(&mut answer).map_err(io_err)?;
                let trimmed = answer.trim();
                if !trimmed.eq_ignore_ascii_case("y") && !trimmed.eq_ignore_ascii_case("yes") {
                    writeln!(
                        output,
                        "[CANCELLED] Commit aborted for {tx}. Re-run with '--yes' to confirm non-interactively."
                    )
                    .map_err(io_err)?;
                    return Ok(());
                }
            }

            let report = engine.commit(tx, &selection)?;
            writeln!(output, "{}", render_commit_report(&report, &config)).map_err(io_err)?;
        }
        "resolve" => {
            let raw_path = positional.get(1).ok_or_else(|| {
                CliError::new(
                    "Command 'resolve' requires <path>.",
                    "Run 'dryrun resolve <path> --keep-mine|--keep-agent|--keep-both'.",
                )
            })?;
            let resolution = resolution_flag.ok_or_else(|| {
                CliError::new(
                    format!("No resolution strategy provided for '{raw_path}'."),
                    "Pass one of '--keep-mine', '--keep-agent', or '--keep-both'.",
                )
            })?;
            let tx = resolve_tx(engine, tx_override)?;
            let path = RelPath::new(raw_path)?;
            engine.resolve(tx, &path, resolution)?;
            writeln!(
                output,
                "{}",
                render_ack("resolve", tx, Some(path.as_str()), None, &config)
            )
            .map_err(io_err)?;
        }
        "rollback" => {
            let tx = resolve_tx(engine, tx_override)?;
            engine.rollback(tx)?;
            writeln!(
                output,
                "{}",
                render_ack("rollback", tx, None, None, &config)
            )
            .map_err(io_err)?;
        }
        "undo" => {
            let target_tx = match positional.get(1) {
                Some(raw) => parse_tx_id(raw)?,
                None => match tx_override {
                    Some(id) => id,
                    None => {
                        return Err(CliError::new(
                            "Command 'undo' requires a committed transaction ID.",
                            "Run 'dryrun history' to find a committed transaction ID, then run 'dryrun undo <tx-id>'.",
                        ));
                    }
                },
            };
            let undo_tx = engine.undo(target_tx)?;
            writeln!(
                output,
                "{}",
                render_ack("undo", undo_tx, None, Some(&target_tx.to_string()), &config)
            )
            .map_err(io_err)?;
        }
        "history" => {
            let records = engine.history()?;
            write!(output, "{}", render_history(&records, &config)).map_err(io_err)?;
        }
        other => {
            return Err(CliError::new(
                format!("Unknown command '{other}'."),
                "Run 'dryrun --help' to see available commands.",
            ));
        }
    }

    Ok(())
}

fn resolve_tx(engine: &dyn ShadowEngine, tx_override: Option<TxId>) -> Result<TxId, CliError> {
    if let Some(tx) = tx_override {
        return Ok(tx);
    }
    let history = engine.history()?;
    history
        .iter()
        .rev()
        .find(|rec| !rec.state.is_terminal())
        .map(|rec| rec.id)
        .ok_or_else(|| {
            CliError::new(
                "No active transaction found.",
                "Run 'dryrun begin' to start a new transaction, or pass '--tx <id>'.",
            )
        })
}

fn parse_tx_id(raw: &str) -> Result<TxId, CliError> {
    let digits = raw.strip_prefix("tx-").unwrap_or(raw);
    digits.parse::<u64>().map(TxId::new).map_err(|_| {
        CliError::new(
            format!("Invalid transaction ID '{raw}'."),
            "Pass a numeric ID like '1' or 'tx-1'.",
        )
    })
}

fn build_selection(
    engine: &dyn ShadowEngine,
    tx: TxId,
    only: &[String],
    exclude: &[String],
) -> Result<Selection, CliError> {
    if only.is_empty() && exclude.is_empty() {
        return Ok(Selection::All);
    }

    let mut excluded = BTreeSet::new();
    for raw in exclude {
        excluded.insert(RelPath::new(raw)?);
    }

    if !only.is_empty() {
        let mut selected = Vec::new();
        for raw in only {
            let rel = RelPath::new(raw)?;
            if !excluded.contains(&rel) {
                selected.push(rel);
            }
        }
        return Ok(Selection::Paths(selected));
    }

    let changes = engine.changes(tx)?;
    let selected = changes
        .into_iter()
        .map(|c| c.path().clone())
        .filter(|p| !excluded.contains(p))
        .collect();
    Ok(Selection::Paths(selected))
}

/// Parsed arguments for `dryrun run "<task>"`.
#[cfg(feature = "agent")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    pub task: String,
    pub model: Option<String>,
    pub config: OutputConfig,
}

/// Parses `dryrun run` arguments, returning `Ok(None)` if the command is not `run`.
#[cfg(feature = "agent")]
pub fn parse_run_args(
    args: &[String],
    base_config: &OutputConfig,
) -> Result<Option<RunArgs>, CliError> {
    let mut config = *base_config;
    let mut model: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => config.json = true,
            "--no-color" => config.no_color = true,
            "--model" => {
                i += 1;
                let val = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing model name after '--model'.",
                        "Pass a model name like '--model gpt-4o-mini'.",
                    )
                })?;
                model = Some(val.clone());
            }
            other if other.starts_with('-') => {
                if positional.first().map(String::as_str) == Some("run") {
                    return Err(CliError::new(
                        format!("Unknown flag '{other}' for 'run'."),
                        "Run 'dryrun --help' to see supported flags.",
                    ));
                }
            }
            other => positional.push(other.to_owned()),
        }
        i += 1;
    }

    if positional.first().map(String::as_str) != Some("run") {
        return Ok(None);
    }

    let task = positional[1..].join(" ").trim().to_owned();
    if task.is_empty() {
        return Err(CliError::new(
            "Command 'run' requires a task description.",
            "Run 'dryrun run \"<task>\"'.",
        ));
    }

    Ok(Some(RunArgs {
        task,
        model,
        config,
    }))
}

/// Runs a one-shot agent task against `engine`, stops at `PREVIEW`, and writes the review card.
#[cfg(feature = "agent")]
pub fn run_one_shot_task(
    engine: &mut WorkspaceEngine,
    provider: &dyn LlmProvider,
    agent_config: &AgentConfig,
    task_prompt: &str,
    output: &mut dyn Write,
    config: &OutputConfig,
) -> Result<(), CliError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| {
            CliError::new(
                format!("Failed to initialize async runtime: {e}."),
                "Retry the command.",
            )
        })?;

    let outcome = rt
        .block_on(run_task(engine, provider, agent_config, task_prompt))
        .map_err(|err| match err {
            AgentError::Engine(e) => CliError::from(e),
            AgentError::Llm(e) => CliError::new(
                format!("LLM request failed: {e}."),
                "Check OPENAI_API_KEY, DRYRUN_BASE_URL, and model configuration.",
            ),
            AgentError::Cancelled { tx } => CliError::new(
                format!("Task {tx} was cancelled."),
                format!("Run 'dryrun preview --tx {tx}' or 'dryrun rollback --tx {tx}'."),
            ),
            AgentError::StepLimitExceeded { tx, max_steps } => CliError::new(
                format!("Task {tx} exceeded step limit ({max_steps}) and stopped at preview."),
                format!("Run 'dryrun preview --tx {tx}' to inspect partial changes."),
            ),
            AgentError::TokenLimitExceeded {
                tx,
                used,
                max_tokens,
            } => CliError::new(
                format!(
                    "Task {tx} exceeded token limit ({used} > {max_tokens}) and stopped at preview."
                ),
                format!("Run 'dryrun preview --tx {tx}' to inspect partial changes."),
            ),
        })?;

    let card = build_review_card(engine, outcome.tx)?;
    let blocked_accesses = collect_blocked_accesses(engine, outcome.tx);

    if config.json {
        let blocked_json: Vec<String> = blocked_accesses.iter().map(|s| json_str(s)).collect();
        writeln!(
            output,
            "{{\"ok\":true,\"command\":\"run\",\"tx\":{},\"state\":{},\"steps_taken\":{},\"total_tokens\":{},\"assistant_message\":{},\"blocked_accesses\":[{}],\"review\":{}}}",
            json_str(&outcome.tx.to_string()),
            json_str(&outcome.final_state.to_string()),
            outcome.steps_taken,
            outcome.total_tokens.total_tokens,
            json_str(&outcome.assistant_message),
            blocked_json.join(","),
            render_review_card(&card, config).trim_end()
        )
        .map_err(io_err)?;
        return Ok(());
    }

    let tag = paint("[PREVIEW]", "36;1", config);
    writeln!(
        output,
        "{tag} Task stopped at preview for {} ({} step(s), {} token(s)).",
        outcome.tx, outcome.steps_taken, outcome.total_tokens.total_tokens
    )
    .map_err(io_err)?;
    if !outcome.assistant_message.trim().is_empty() {
        writeln!(output, "Summary note: {}", outcome.assistant_message.trim()).map_err(io_err)?;
    }
    for notice in &blocked_accesses {
        let warn_tag = paint("[BLOCKED]", "33;1", config);
        writeln!(output, "{warn_tag} {notice}").map_err(io_err)?;
    }
    write!(output, "{}", render_review_card(&card, config)).map_err(io_err)?;
    writeln!(
        output,
        "Next: run 'dryrun commit --tx {}' to apply or 'dryrun rollback --tx {}' to discard.",
        outcome.tx, outcome.tx
    )
    .map_err(io_err)?;
    Ok(())
}

/// Collects human-readable notices for any agent file-access attempts that were blocked.
#[cfg_attr(not(feature = "agent"), allow(dead_code))]
#[must_use]
pub(crate) fn collect_blocked_accesses(engine: &WorkspaceEngine, tx: TxId) -> Vec<String> {
    let Ok(events) = engine.store().events(tx) else {
        return Vec::new();
    };

    let mut notices = Vec::new();
    for ev in events {
        if ev.kind != "agent_tool_call" {
            continue;
        }
        let Some(detail) = ev.detail.as_deref() else {
            continue;
        };
        let Some(err_msg) = extract_blocked_tool_error(detail) else {
            continue;
        };
        let tool = detail
            .strip_prefix("tool=")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or("shadow_tool");
        let notice = format!("Agent file access blocked ({tool}): {err_msg}");
        if !notices.contains(&notice) {
            notices.push(notice);
        }
    }
    notices
}

fn extract_blocked_tool_error(detail: &str) -> Option<String> {
    let (_, output) = detail.split_once(" output=")?;
    let prefix = "{\"error\":\"";
    let rest = output.strip_prefix(prefix)?;
    let end = rest.rfind("\"}")?;
    let raw = &rest[..end];
    let unescaped = raw.replace("\\\"", "\"").replace("\\\\", "\\");
    let lower = unescaped.to_lowercase();
    if lower.contains("blocked")
        || lower.contains("traversal")
        || lower.contains("outside")
        || lower.contains("escapes")
        || lower.contains("absolute")
        || lower.contains("sensitive")
    {
        Some(unescaped)
    } else {
        None
    }
}

/// Parsed arguments for `dryrun web`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebArgs {
    pub port: u16,
    pub open_browser: bool,
}

/// Parses `dryrun web` arguments, returning `Ok(None)` if the command is not `web`.
pub fn parse_web_args(args: &[String]) -> Result<Option<WebArgs>, CliError> {
    let mut port: u16 = 0;
    let mut open_browser = true;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--no-open" => open_browser = false,
            "--port" => {
                i += 1;
                let raw = args.get(i).ok_or_else(|| {
                    CliError::new(
                        "Missing port number after '--port'.",
                        "Pass a port number like '--port 8080'.",
                    )
                })?;
                port = raw.parse::<u16>().map_err(|_| {
                    CliError::new(
                        format!("Invalid port '{raw}'."),
                        "Pass a valid TCP port number between 0 and 65535.",
                    )
                })?;
            }
            "--json" | "--no-color" => {}
            other if other.starts_with('-') => {
                if positional.first().map(String::as_str) == Some("web") {
                    return Err(CliError::new(
                        format!("Unknown flag '{other}' for 'web'."),
                        "Run 'dryrun --help' to see supported flags.",
                    ));
                }
            }
            other => positional.push(other.to_owned()),
        }
        i += 1;
    }

    if positional.first().map(String::as_str) != Some("web") {
        return Ok(None);
    }

    Ok(Some(WebArgs { port, open_browser }))
}

/// Writes CLI help text to `output`.
#[cfg(feature = "agent")]
pub fn write_help(output: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        output,
        "dryrun — shadow workspace transaction CLI\n\
         Commands: run \"<task>\", web, begin, status, write, rm, mv, preview, commit, resolve, rollback, undo, history\n\
         Flags: --root <dir>, --data-dir <dir>, --model <name>, --port <n>, --no-open, --tx <id>, --only <path>, --exclude <path>, --yes, --json, --no-color, --help, --version"
    )
}

#[cfg(not(feature = "agent"))]
pub fn write_help(output: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        output,
        "dryrun — shadow workspace review & transaction CLI\n\
         Install dryrun and dryrun-mcp, connect your own agent via dryrun-mcp, then review and commit in Dryrun.\n\
         Note: Only edits made through Dryrun tools are protected.\n\
         Commands: web, begin, status, write, rm, mv, preview, commit, resolve, rollback, undo, history\n\
         Flags: --root <dir>, --data-dir <dir>, --port <n>, --no-open, --tx <id>, --only <path>, --exclude <path>, --yes, --json, --no-color, --help, --version"
    )
}

fn io_err(err: std::io::Error) -> CliError {
    CliError::new(
        format!("I/O failure: {err}."),
        "Check terminal output permissions and retry.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use dryrun_core::StoreConfig;
    use dryrun_core::shadow::WorkspaceEngine;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn test_dirs(_label: &str) -> std::io::Result<(TempDir, PathBuf, PathBuf)> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("root");
        let data = dir.path().join("data");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&data)?;
        Ok((dir, root, data))
    }

    fn run(
        args: &[&str],
        engine: &mut WorkspaceEngine,
        stdin_data: &str,
    ) -> Result<String, CliError> {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        let mut input = Cursor::new(stdin_data.as_bytes());
        let mut output = Vec::new();
        let cfg = OutputConfig {
            json: false,
            no_color: true,
        };
        run_with_io(&owned, engine, &mut input, &mut output, &cfg)?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    #[test]
    fn supports_full_transaction_lifecycle_and_selection() -> Result<(), CliError> {
        let (_dir, root, data) = test_dirs("lifecycle").map_err(io_err)?;
        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;

        assert!(run(&["begin"], &mut engine, "")?.contains("tx-1"));
        run(&["write", "a.txt", "hello"], &mut engine, "")?;
        run(&["write", "b.txt", "skip-me"], &mut engine, "")?;
        run(&["mv", "b.txt", "c.txt"], &mut engine, "")?;

        // Without --yes and answering 'n', commit cancels.
        let cancelled = run(&["commit"], &mut engine, "n\n")?;
        assert!(cancelled.contains("[CANCELLED]"));
        assert!(!root.join("a.txt").exists());

        // Commit only a.txt with --yes.
        let committed = run(&["commit", "--only", "a.txt", "--yes"], &mut engine, "")?;
        assert!(committed.contains("committed 1 file(s), skipped 1 file(s)"));
        assert!(root.join("a.txt").is_file());
        assert!(!root.join("c.txt").exists());

        // Undo committed tx-1 creates tx-2.
        let undo_out = run(&["undo", "tx-1"], &mut engine, "")?;
        assert!(undo_out.contains("tx-2"));
        assert!(undo_out.contains("ready for preview"));
        let preview_undo = run(&["preview", "--tx", "tx-2"], &mut engine, "")?;
        assert!(preview_undo.contains("=== Review Card: tx-2 ==="));

        // Rollback tx-2.
        let rb_out = run(&["rollback", "--tx", "tx-2"], &mut engine, "")?;
        assert!(rb_out.contains("Rolled back tx-2"));

        let hist = run(&["history"], &mut engine, "")?;
        assert!(hist.contains("tx-1 [COMMITTED]"));
        assert!(hist.contains("tx-2 [ROLLED_BACK]"));

        let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
        Ok(())
    }

    #[test]
    fn resolves_conflicts_and_supports_rm_and_exclude() -> Result<(), CliError> {
        let (_dir, root, data) = test_dirs("conflicts").map_err(io_err)?;
        fs::write(root.join("keep.txt"), b"v1").map_err(io_err)?;
        fs::write(root.join("drop.txt"), b"v2").map_err(io_err)?;

        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;

        run(&["begin"], &mut engine, "")?;
        run(&["rm", "drop.txt"], &mut engine, "")?;
        run(&["write", "keep.txt", "v2-shadow"], &mut engine, "")?;

        // Edit keep.txt outside the transaction to trigger a real conflict.
        fs::write(root.join("keep.txt"), b"v2-host").map_err(io_err)?;

        let blocked = run(&["commit", "--yes"], &mut engine, "")?;
        assert!(blocked.contains("[CONFLICT]"));

        run(&["resolve", "keep.txt", "--keep-agent"], &mut engine, "")?;
        let done = run(
            &["commit", "--exclude", "drop.txt", "--yes"],
            &mut engine,
            "",
        )?;
        assert!(done.contains("committed 1 file(s), skipped 1 file(s)"));
        assert_eq!(
            fs::read(root.join("keep.txt")).map_err(io_err)?,
            b"v2-shadow"
        );
        assert!(root.join("drop.txt").is_file());

        let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
        Ok(())
    }

    #[cfg(feature = "agent")]
    #[test]
    fn parse_run_args_validates_task_and_flags() {
        let base = OutputConfig::default();
        let empty = vec!["run".to_owned()];
        assert!(parse_run_args(&empty, &base).is_err());

        let valid = vec![
            "run".to_owned(),
            "--model".to_owned(),
            "custom-model".to_owned(),
            "--json".to_owned(),
            "create hello.txt".to_owned(),
        ];
        let parsed = parse_run_args(&valid, &base)
            .unwrap_or_else(|e| panic!("parse_run_args failed: {e:?}"))
            .unwrap_or_else(|| panic!("expected Some(RunArgs)"));
        assert_eq!(parsed.task, "create hello.txt");
        assert_eq!(parsed.model.as_deref(), Some("custom-model"));
        assert!(parsed.config.json);
    }

    #[cfg(feature = "agent")]
    #[test]
    fn run_one_shot_task_stops_at_preview_and_leaves_workspace_untouched() -> Result<(), CliError> {
        use std::collections::VecDeque;
        use std::sync::Mutex;

        use async_trait::async_trait;
        use dryrun_api::TxState;
        use dryrun_llm::{
            BoxEventStream, CompletionRequest, LlmError, LlmProvider, StreamEvent, TokenUsage,
        };
        use futures::stream;

        struct ScriptedProvider {
            responses: Mutex<VecDeque<Vec<StreamEvent>>>,
        }

        #[async_trait]
        impl LlmProvider for ScriptedProvider {
            fn name(&self) -> &str {
                "scripted"
            }

            async fn stream_completion(
                &self,
                _request: CompletionRequest,
            ) -> Result<BoxEventStream<'_>, LlmError> {
                let events = self
                    .responses
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .pop_front()
                    .unwrap_or_default();
                Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
            }
        }

        let (_dir, root, data) = test_dirs("oneshot").map_err(io_err)?;
        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;

        let provider = ScriptedProvider {
            responses: Mutex::new(VecDeque::from([
                vec![
                    StreamEvent::ToolCallDelta {
                        index: 0,
                        id: Some("call_1".to_owned()),
                        name: Some("shadow_write".to_owned()),
                        arguments_delta:
                            "{\"path\":\"hello.txt\",\"contents\":\"hello from dryrun\\n\"}"
                                .to_owned(),
                    },
                    StreamEvent::Usage(TokenUsage {
                        prompt_tokens: 10,
                        completion_tokens: 5,
                        total_tokens: 15,
                    }),
                    StreamEvent::Done {
                        finish_reason: Some("tool_calls".to_owned()),
                    },
                ],
                vec![
                    StreamEvent::TextDelta("Created hello.txt in shadow workspace.".to_owned()),
                    StreamEvent::Usage(TokenUsage {
                        prompt_tokens: 12,
                        completion_tokens: 8,
                        total_tokens: 20,
                    }),
                    StreamEvent::Done {
                        finish_reason: Some("stop".to_owned()),
                    },
                ],
            ])),
        };

        let mut output = Vec::new();
        let cfg = OutputConfig {
            json: false,
            no_color: true,
        };
        run_one_shot_task(
            &mut engine,
            &provider,
            &AgentConfig::new("test-model"),
            "add hello.txt",
            &mut output,
            &cfg,
        )?;

        let rendered = String::from_utf8_lossy(&output);
        assert!(rendered.contains("[PREVIEW] Task stopped at preview for tx-1"));
        assert!(rendered.contains("=== Review Card: tx-1 ==="));
        assert!(rendered.contains("[+] hello.txt"));
        assert!(rendered.contains("dryrun commit --tx tx-1"));

        // Real workspace must remain untouched; transaction must be in PREVIEW.
        assert!(!root.join("hello.txt").exists());
        let status = engine.status(TxId::new(1))?;
        assert_eq!(status.state, TxState::Preview);

        let _ = fs::remove_dir_all(root.parent().unwrap_or(&root));
        Ok(())
    }

    #[cfg(feature = "agent")]
    #[test]
    fn run_one_shot_task_reports_blocked_agent_file_access() -> Result<(), CliError> {
        use std::collections::VecDeque;
        use std::sync::Mutex;

        use async_trait::async_trait;
        use dryrun_llm::{BoxEventStream, CompletionRequest, LlmError, LlmProvider, StreamEvent};
        use futures::stream;

        struct ScriptedProvider {
            responses: Mutex<VecDeque<Vec<StreamEvent>>>,
        }

        #[async_trait]
        impl LlmProvider for ScriptedProvider {
            fn name(&self) -> &str {
                "scripted"
            }

            async fn stream_completion(
                &self,
                _request: CompletionRequest,
            ) -> Result<BoxEventStream<'_>, LlmError> {
                let events = self
                    .responses
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .pop_front()
                    .unwrap_or_default();
                Ok(Box::pin(stream::iter(events.into_iter().map(Ok))))
            }
        }

        let (_dir, root, data) = test_dirs("blocked_access").map_err(io_err)?;
        fs::write(root.join(".env"), b"SECRET=123\n").map_err(io_err)?;
        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)?;

        let provider = ScriptedProvider {
            responses: Mutex::new(VecDeque::from([
                vec![
                    StreamEvent::ToolCallDelta {
                        index: 0,
                        id: Some("call_1".to_owned()),
                        name: Some("shadow_read".to_owned()),
                        arguments_delta: r#"{"path":".env"}"#.to_owned(),
                    },
                    StreamEvent::Done {
                        finish_reason: None,
                    },
                ],
                vec![
                    StreamEvent::TextDelta("Could not read .env.".to_owned()),
                    StreamEvent::Done {
                        finish_reason: None,
                    },
                ],
            ])),
        };

        let mut out = Vec::new();
        let cfg = OutputConfig {
            json: false,
            no_color: true,
        };
        run_one_shot_task(
            &mut engine,
            &provider,
            &AgentConfig::new("gpt-4o-mini"),
            "read .env",
            &mut out,
            &cfg,
        )?;

        let rendered = String::from_utf8_lossy(&out);
        assert!(rendered.contains("[BLOCKED]"));
        assert!(rendered.contains(".env"));
        Ok(())
    }

    #[test]
    fn parse_web_args_validates_port_and_flags() {
        let none = vec!["status".to_owned()];
        assert_eq!(
            parse_web_args(&none).unwrap_or_else(|e| panic!("unexpected err: {e:?}")),
            None
        );

        let defaults = vec!["web".to_owned()];
        let parsed = parse_web_args(&defaults)
            .unwrap_or_else(|e| panic!("unexpected err: {e:?}"))
            .unwrap_or_else(|| panic!("expected Some(WebArgs)"));
        assert_eq!(parsed.port, 0);
        assert!(parsed.open_browser);

        let custom = vec![
            "web".to_owned(),
            "--port".to_owned(),
            "8123".to_owned(),
            "--no-open".to_owned(),
        ];
        let parsed = parse_web_args(&custom)
            .unwrap_or_else(|e| panic!("unexpected err: {e:?}"))
            .unwrap_or_else(|| panic!("expected Some(WebArgs)"));
        assert_eq!(parsed.port, 8123);
        assert!(!parsed.open_browser);

        let bad_port = vec!["web".to_owned(), "--port".to_owned(), "abc".to_owned()];
        assert!(parse_web_args(&bad_port).is_err());
    }
}
