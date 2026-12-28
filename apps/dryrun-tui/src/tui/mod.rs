//! Interactive ratatui + crossterm terminal interface for `dryrun`.

pub mod app;
pub mod terminal;
pub mod ui;

use std::path::PathBuf;
#[cfg(feature = "agent")]
use std::sync::mpsc;
#[cfg(feature = "agent")]
use std::thread;
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};
#[cfg(feature = "agent")]
use dryrun_agent::{AgentError, AgentOutcome, CancelHandle, run_task_with_cancel};
use dryrun_api::{ShadowEngine, TxId, TxState};
use dryrun_core::WorkspaceEngine;

use crate::cli::CliError;
#[cfg(feature = "agent")]
use crate::llm::resolve_provider_from_env;
use crate::render::build_review_card;
use crate::tui::app::{App, AppAction};
use crate::tui::terminal::TerminalGuard;
use crate::tui::ui::draw;

#[cfg(feature = "agent")]
type TaskResultPayload = (WorkspaceEngine, Result<AgentOutcome, AgentError>);

/// Runs the interactive ratatui + crossterm TUI in `root` using `engine`.
pub fn run_tui(root: PathBuf, engine: WorkspaceEngine) -> Result<(), CliError> {
    let mut guard = TerminalGuard::enter()?;
    let initial_history = engine.history().unwrap_or_default();
    let mut app = App::new(root, initial_history);

    #[cfg(not(feature = "agent"))]
    load_active_tx_into_review(&mut app, &engine);

    let mut engine_slot = Some(engine);
    #[cfg(feature = "agent")]
    let mut task_rx: Option<mpsc::Receiver<TaskResultPayload>> = None;
    #[cfg(feature = "agent")]
    let mut worker_handle: Option<thread::JoinHandle<()>> = None;

    loop {
        guard
            .terminal_mut()
            .draw(|frame| draw(frame, &app))
            .map_err(|e| {
                CliError::new(
                    format!("Failed to draw terminal frame: {e}."),
                    "Resize the terminal or retry.",
                )
            })?;

        #[cfg(feature = "agent")]
        if let Some(rx) = &task_rx
            && let Ok((returned_engine, outcome_res)) = rx.try_recv()
        {
            engine_slot = Some(returned_engine);
            task_rx = None;
            if let Some(handle) = worker_handle.take() {
                let _ = handle.join();
            }

            match outcome_res {
                Ok(outcome) => {
                    let blocked = engine_slot
                        .as_ref()
                        .map(|e| crate::cli::collect_blocked_accesses(e, outcome.tx))
                        .unwrap_or_default();
                    enter_review_or_error(
                        &mut app,
                        engine_slot.as_ref(),
                        outcome.tx,
                        |app, card| {
                            app.enter_review_from_outcome(card, &outcome);
                            if !blocked.is_empty()
                                && let Some(review) = app.review.as_mut()
                            {
                                review.status_banner = Some(blocked.join(" | "));
                            }
                        },
                    );
                }
                Err(AgentError::Cancelled { tx }) => {
                    let blocked = engine_slot
                        .as_ref()
                        .map(|e| crate::cli::collect_blocked_accesses(e, tx))
                        .unwrap_or_default();
                    enter_review_or_error(&mut app, engine_slot.as_ref(), tx, |app, card| {
                        let mut msg =
                            format!("Task cancelled; {tx} is in PREVIEW for review or rewind.");
                        if !blocked.is_empty() {
                            msg.push_str(" | ");
                            msg.push_str(&blocked.join(" | "));
                        }
                        app.enter_review_partial(card, msg);
                    });
                }
                Err(AgentError::StepLimitExceeded { tx, max_steps }) => {
                    enter_review_or_error(&mut app, engine_slot.as_ref(), tx, |app, card| {
                        app.enter_review_partial(
                            card,
                            format!("Step limit ({max_steps}) reached; {tx} is in PREVIEW."),
                        );
                    });
                }
                Err(AgentError::TokenLimitExceeded {
                    tx,
                    used,
                    max_tokens,
                }) => {
                    enter_review_or_error(&mut app, engine_slot.as_ref(), tx, |app, card| {
                        app.enter_review_partial(
                            card,
                            format!(
                                "Token limit exceeded ({used} > {max_tokens}); {tx} is in PREVIEW."
                            ),
                        );
                    });
                }
                Err(err) => {
                    let history = engine_slot
                        .as_ref()
                        .and_then(|e| e.history().ok())
                        .unwrap_or_default();
                    app.return_to_idle(Some(format!("Task failed: {err}")), history);
                }
            }
            continue;
        }

        let has_event = event::poll(Duration::from_millis(100)).map_err(|e| {
            CliError::new(
                format!("Terminal event poll failed: {e}."),
                "Check terminal input permissions and retry.",
            )
        })?;

        if !has_event {
            #[cfg(feature = "agent")]
            app.tick();
            continue;
        }

        let ev = event::read().map_err(|e| {
            CliError::new(
                format!("Terminal event read failed: {e}."),
                "Check terminal input permissions and retry.",
            )
        })?;

        if let Event::Key(key) = ev
            && key.kind == KeyEventKind::Press
        {
            match app.handle_key(key) {
                AppAction::None => {}
                AppAction::Quit => break,
                #[cfg(feature = "agent")]
                AppAction::CancelTask => {}
                #[cfg(feature = "agent")]
                AppAction::SubmitTask(prompt) => {
                    let resolved = match resolve_provider_from_env(None) {
                        Ok(r) => r,
                        Err(err) => {
                            app.status_message = Some(format!("{} {}", err.what, err.next));
                            continue;
                        }
                    };

                    let Some(mut worker_engine) = engine_slot.take() else {
                        app.status_message =
                            Some("Workspace engine is busy with another task.".to_owned());
                        continue;
                    };

                    let cancel_handle = CancelHandle::new();
                    app.start_progress(prompt.clone(), cancel_handle.clone());

                    let (tx_chan, rx_chan) = mpsc::channel();
                    task_rx = Some(rx_chan);

                    let handle = thread::spawn(move || {
                        let result = match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(rt) => rt.block_on(run_task_with_cancel(
                                &mut worker_engine,
                                resolved.provider.as_ref(),
                                &resolved.agent_config,
                                &prompt,
                                &cancel_handle,
                            )),
                            Err(e) => Err(AgentError::Engine(dryrun_api::Error::Engine {
                                path: None,
                                message: format!("failed to create async runtime: {e}"),
                            })),
                        };
                        let _ = tx_chan.send((worker_engine, result));
                    });
                    worker_handle = Some(handle);
                }
                AppAction::Refresh => {
                    if let Some(eng) = &engine_slot {
                        app.recent_history = eng.history().unwrap_or_default();
                        load_active_tx_into_review(&mut app, eng);
                    }
                }
                AppAction::UndoLatest => {
                    if let Some(eng) = &mut engine_slot {
                        let latest_committed = eng
                            .history()
                            .unwrap_or_default()
                            .into_iter()
                            .rev()
                            .find(|r| r.state == TxState::Committed)
                            .map(|r| r.id);
                        match latest_committed {
                            Some(target_tx) => match eng.undo(target_tx) {
                                Ok(undo_tx) => {
                                    enter_review_or_error(
                                        &mut app,
                                        Some(eng),
                                        undo_tx,
                                        |app, card| {
                                            app.enter_review_partial(
                                                card,
                                                format!("Undo transaction {undo_tx} for {target_tx} ready for review."),
                                            );
                                        },
                                    );
                                }
                                Err(e) => {
                                    app.status_message =
                                        Some(format!("Undo failed for {target_tx}: {e}"));
                                }
                            },
                            None => {
                                app.status_message =
                                    Some("No committed transaction available to undo.".to_owned());
                            }
                        }
                    }
                }
                AppAction::Rewind => {
                    if let (Some(eng), Some(review)) = (&mut engine_slot, &app.review) {
                        let tx = review.tx;
                        let msg = match eng.rollback(tx) {
                            Ok(()) => format!("Rewound (rolled back) {tx}."),
                            Err(e) => format!("Rewind failed for {tx}: {e}"),
                        };
                        let history = eng.history().unwrap_or_default();
                        app.return_to_idle(Some(msg), history);
                    }
                }
                AppAction::Commit(selection) => {
                    if let (Some(eng), Some(review)) = (&mut engine_slot, &mut app.review) {
                        let tx = review.tx;
                        match eng.commit(tx, &selection) {
                            Ok(report) if report.conflicts.is_empty() => {
                                let msg = format!(
                                    "Committed {} file(s) from {tx} (skipped {}).",
                                    report.committed.len(),
                                    report.skipped.len()
                                );
                                let history = eng.history().unwrap_or_default();
                                app.return_to_idle(Some(msg), history);
                            }
                            Ok(report) => {
                                let paths: Vec<&str> =
                                    report.conflicts.iter().map(|c| c.path.as_str()).collect();
                                review.status_banner = Some(format!(
                                    "Commit blocked by conflict(s) at: {}. Press r to rewind.",
                                    paths.join(", ")
                                ));
                            }
                            Err(e) => {
                                review.status_banner = Some(format!("Commit failed for {tx}: {e}"));
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(feature = "agent")]
    if let Some(handle) = worker_handle.take() {
        let _ = handle.join();
    }

    Ok(())
}

fn load_active_tx_into_review(app: &mut App, engine: &WorkspaceEngine) {
    let active_tx = engine
        .history()
        .unwrap_or_default()
        .into_iter()
        .rev()
        .find(|r| !r.state.is_terminal())
        .map(|r| r.id);
    if let Some(tx) = active_tx {
        enter_review_or_error(app, Some(engine), tx, |app, card| {
            app.enter_review_partial(card, format!("Loaded staged transaction {tx} for review."));
        });
    } else {
        app.review = None;
    }
}

fn enter_review_or_error(
    app: &mut App,
    engine: Option<&WorkspaceEngine>,
    tx: TxId,
    on_card: impl FnOnce(&mut App, crate::render::ReviewCard),
) {
    let Some(eng) = engine else {
        app.return_to_idle(
            Some("Engine unavailable after task.".to_owned()),
            Vec::new(),
        );
        return;
    };
    match build_review_card(eng, tx) {
        Ok(card) => on_card(app, card),
        Err(err) => {
            let history = eng.history().unwrap_or_default();
            app.return_to_idle(
                Some(format!("Failed to build review card for {tx}: {err}")),
                history,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "agent")]
    use std::path::PathBuf;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    #[cfg(feature = "agent")]
    use dryrun_agent::CancelHandle;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::app::{App, AppAction, Screen};
    use super::ui::draw;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[cfg(not(feature = "agent"))]
    #[test]
    fn review_only_mode_renders_empty_and_staged_review_flow() {
        use std::fs;

        use dryrun_api::{RelPath, Selection, ShadowEngine};
        use dryrun_core::{StoreConfig, WorkspaceEngine};

        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let root = dir.path().join("root");
        let data = dir.path().join("data");
        let _ = fs::create_dir_all(&root);
        let _ = fs::create_dir_all(&data);

        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)
            .unwrap_or_else(|e| panic!("open engine: {e}"));

        let mut app = App::new(root.clone(), Vec::new());
        assert_eq!(app.screen, Screen::Review);
        assert!(app.review.is_none());

        let backend = TestBackend::new(100, 30);
        let mut terminal =
            Terminal::new(backend).unwrap_or_else(|e| panic!("test backend failed: {e}"));
        terminal
            .draw(|f| draw(f, &app))
            .unwrap_or_else(|e| panic!("draw empty review failed: {e}"));
        let empty_text = buffer_text(&terminal);
        assert!(empty_text.contains("[REVIEW]"));
        assert!(empty_text.contains("Waiting for Staged Changes"));
        assert!(!empty_text.contains("[TASK]"));

        // Stage a change externally (e.g. via dryrun-mcp) and refresh.
        let tx = engine.begin().unwrap_or_else(|e| panic!("begin: {e}"));
        engine
            .write(
                tx,
                &RelPath::new("staged.txt").unwrap_or_else(|e| panic!("relpath: {e}")),
                b"hello from mcp\n",
            )
            .unwrap_or_else(|e| panic!("write: {e}"));

        assert_eq!(app.handle_key(key(KeyCode::Char('g'))), AppAction::Refresh);
        super::load_active_tx_into_review(&mut app, &engine);
        assert!(app.review.is_some());

        terminal
            .draw(|f| draw(f, &app))
            .unwrap_or_else(|e| panic!("draw staged review failed: {e}"));
        let review_text = buffer_text(&terminal);
        assert!(review_text.contains("staged.txt"));
        assert_eq!(
            app.handle_key(key(KeyCode::Char('c'))),
            AppAction::Commit(Selection::All)
        );
        assert_eq!(app.handle_key(key(KeyCode::Char('r'))), AppAction::Rewind);
        assert_eq!(app.handle_key(key(KeyCode::Char('q'))), AppAction::Quit);
    }

    #[cfg(feature = "agent")]
    #[test]
    fn task_screen_typing_and_submit_flow() {
        let mut app = App::new(PathBuf::from("/tmp/workspace"), Vec::new());

        for ch in "add readme".chars() {
            assert_eq!(app.handle_key(key(KeyCode::Char(ch))), AppAction::None);
        }
        assert_eq!(app.input, "add readme");

        assert_eq!(app.handle_key(key(KeyCode::Backspace)), AppAction::None);
        assert_eq!(app.input, "add readm");

        assert_eq!(app.handle_key(key(KeyCode::End)), AppAction::None);
        assert_eq!(app.handle_key(key(KeyCode::Char('e'))), AppAction::None);
        assert_eq!(app.input, "add readme");

        let action = app.handle_key(key(KeyCode::Enter));
        assert_eq!(action, AppAction::SubmitTask("add readme".to_owned()));
        assert!(app.input.is_empty());
    }

    #[cfg(feature = "agent")]
    #[test]
    fn renders_task_progress_and_help_screens_on_test_backend() {
        let backend = TestBackend::new(80, 24);
        let mut terminal =
            Terminal::new(backend).unwrap_or_else(|e| panic!("test backend failed: {e}"));

        let mut app = App::new(PathBuf::from("/tmp/demo"), Vec::new());
        app.handle_key(key(KeyCode::Char('f')));
        app.handle_key(key(KeyCode::Char('i')));
        app.handle_key(key(KeyCode::Char('x')));

        terminal
            .draw(|f| draw(f, &app))
            .unwrap_or_else(|e| panic!("draw task failed: {e}"));
        let task_view = buffer_text(&terminal);
        assert!(task_view.contains("dryrun"));
        assert!(task_view.contains("[TASK]"));
        assert!(task_view.contains("fix"));

        let cancel = CancelHandle::new();
        app.start_progress("fix bug".to_owned(), cancel.clone());
        assert_eq!(app.screen, Screen::Progress);
        app.tick();

        terminal
            .draw(|f| draw(f, &app))
            .unwrap_or_else(|e| panic!("draw progress failed: {e}"));
        let progress_view = buffer_text(&terminal);
        assert!(progress_view.contains("[RUNNING]"));
        assert!(progress_view.contains("fix bug"));

        // '?' opens help overlay on progress screen.
        assert_eq!(app.handle_key(key(KeyCode::Char('?'))), AppAction::None);
        assert!(app.show_help);
        terminal
            .draw(|f| draw(f, &app))
            .unwrap_or_else(|e| panic!("draw help failed: {e}"));
        let help_view = buffer_text(&terminal);
        assert!(help_view.contains("dryrun TUI Keybindings"));

        // Esc closes help, then 'r' cancels task.
        assert_eq!(app.handle_key(key(KeyCode::Esc)), AppAction::None);
        assert!(!app.show_help);
        assert_eq!(
            app.handle_key(key(KeyCode::Char('r'))),
            AppAction::CancelTask
        );
        assert!(cancel.is_cancelled());
    }

    #[cfg(feature = "agent")]
    #[test]
    fn review_view_renders_diffs_risks_and_handles_select_commit_rewind() {
        use std::fs;

        use dryrun_agent::AgentOutcome;
        use dryrun_api::{RelPath, Selection, ShadowEngine, TxState};
        use dryrun_core::{StoreConfig, WorkspaceEngine};
        use dryrun_llm::TokenUsage;

        use super::build_review_card;

        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let root = dir.path().join("root");
        let data = dir.path().join("data");
        let _ = fs::create_dir_all(&root);
        let _ = fs::create_dir_all(&data);
        let _ = fs::write(root.join("notes.txt"), b"hello\n");

        let mut engine = WorkspaceEngine::open(StoreConfig::new(&data), &root)
            .unwrap_or_else(|e| panic!("open engine: {e}"));
        let tx = engine.begin().unwrap_or_else(|e| panic!("begin: {e}"));
        engine
            .write(
                tx,
                &RelPath::new("notes.txt").unwrap_or_else(|e| panic!("relpath: {e}")),
                b"hello\nAKIAIOSFODNN7EXAMPLE\n",
            )
            .unwrap_or_else(|e| panic!("write notes: {e}"));
        engine
            .write(
                tx,
                &RelPath::new("extra.txt").unwrap_or_else(|e| panic!("relpath: {e}")),
                b"new file\n",
            )
            .unwrap_or_else(|e| panic!("write extra: {e}"));

        let card = build_review_card(&engine, tx).unwrap_or_else(|e| panic!("card: {e}"));
        let outcome = AgentOutcome {
            tx,
            final_state: TxState::Preview,
            steps_taken: 2,
            total_tokens: TokenUsage::default(),
            assistant_message: "Updated notes and added extra.".to_owned(),
            changes: Vec::new(),
        };

        let mut app = App::new(root.clone(), Vec::new());
        app.enter_review_from_outcome(card, &outcome);
        assert_eq!(app.screen, Screen::Review);

        let backend = TestBackend::new(100, 30);
        let mut terminal =
            Terminal::new(backend).unwrap_or_else(|e| panic!("test backend failed: {e}"));
        terminal
            .draw(|f| draw(f, &app))
            .unwrap_or_else(|e| panic!("draw review failed: {e}"));
        let rendered = buffer_text(&terminal);
        assert!(rendered.contains("[REVIEW]"));
        assert!(rendered.contains("[RISK]"));
        assert!(rendered.contains("extra.txt"));
        assert!(rendered.contains("notes.txt"));
        assert!(!rendered.contains("AKIAIOSFODNN7EXAMPLE"));

        // Space toggles the first item off; 'c' commits only the remaining selected item.
        assert_eq!(app.handle_key(key(KeyCode::Char(' '))), AppAction::None);
        let action = app.handle_key(key(KeyCode::Char('c')));
        match action {
            AppAction::Commit(Selection::Paths(paths)) => {
                assert_eq!(paths.len(), 1);
            }
            other => panic!("expected partial Selection::Paths commit, got {other:?}"),
        }

        // 'r' triggers rewind and 'q' quits.
        assert_eq!(app.handle_key(key(KeyCode::Char('r'))), AppAction::Rewind);
        assert_eq!(app.handle_key(key(KeyCode::Char('q'))), AppAction::Quit);
    }
}
