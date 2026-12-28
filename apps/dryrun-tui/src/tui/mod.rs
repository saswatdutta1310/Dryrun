//! Interactive ratatui + crossterm terminal interface for `dryrun`.

pub mod app;
pub mod terminal;
pub mod ui;

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crossterm::event::{self, Event, KeyEventKind};
use dryrun_agent::{AgentError, AgentOutcome, CancelHandle, run_task_with_cancel};
use dryrun_api::{Selection, ShadowEngine};
use dryrun_core::WorkspaceEngine;

use crate::cli::CliError;
use crate::llm::resolve_provider_from_env;
use crate::tui::app::{App, AppAction};
use crate::tui::terminal::TerminalGuard;
use crate::tui::ui::draw;

type TaskResultPayload = (WorkspaceEngine, Result<AgentOutcome, AgentError>);

/// Runs the interactive ratatui + crossterm TUI in `root` using `engine`.
pub fn run_tui(root: PathBuf, engine: WorkspaceEngine) -> Result<(), CliError> {
    let mut guard = TerminalGuard::enter()?;
    let initial_history = engine.history().unwrap_or_default();
    let mut app = App::new(root, initial_history);

    let mut engine_slot = Some(engine);
    let mut task_rx: Option<mpsc::Receiver<TaskResultPayload>> = None;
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
                    app.enter_review_from_outcome(&outcome);
                }
                Err(AgentError::Cancelled { tx }) => {
                    app.enter_review_partial(
                        tx,
                        format!("Task cancelled; {tx} is in PREVIEW for review or rewind."),
                    );
                }
                Err(AgentError::StepLimitExceeded { tx, max_steps }) => {
                    app.enter_review_partial(
                        tx,
                        format!("Step limit ({max_steps}) reached; {tx} is in PREVIEW."),
                    );
                }
                Err(AgentError::TokenLimitExceeded {
                    tx,
                    used,
                    max_tokens,
                }) => {
                    app.enter_review_partial(
                        tx,
                        format!(
                            "Token limit exceeded ({used} > {max_tokens}); {tx} is in PREVIEW."
                        ),
                    );
                }
                Err(err) => {
                    let history = engine_slot
                        .as_ref()
                        .and_then(|e| e.history().ok())
                        .unwrap_or_default();
                    app.return_to_task_input(Some(format!("Task failed: {err}")), history);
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
                AppAction::CancelTask => {}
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
                AppAction::Rewind => {
                    if let (Some(eng), Some(review)) = (&mut engine_slot, &app.review) {
                        let tx = review.tx;
                        let msg = match eng.rollback(tx) {
                            Ok(()) => format!("Rewound (rolled back) {tx}."),
                            Err(e) => format!("Rewind failed for {tx}: {e}"),
                        };
                        let history = eng.history().unwrap_or_default();
                        app.return_to_task_input(Some(msg), history);
                    }
                }
                AppAction::Commit => {
                    if let (Some(eng), Some(review)) = (&mut engine_slot, &app.review) {
                        let tx = review.tx;
                        let msg = match eng.commit(tx, &Selection::All) {
                            Ok(report) if report.conflicts.is_empty() => {
                                format!("Committed {} file(s) from {tx}.", report.committed.len())
                            }
                            Ok(report) => format!(
                                "Commit blocked by {} conflict(s) in {tx}.",
                                report.conflicts.len()
                            ),
                            Err(e) => format!("Commit failed for {tx}: {e}"),
                        };
                        let history = eng.history().unwrap_or_default();
                        app.return_to_task_input(Some(msg), history);
                    }
                }
            }
        }
    }

    if let Some(handle) = worker_handle.take() {
        let _ = handle.join();
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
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
}
