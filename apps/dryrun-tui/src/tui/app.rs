//! Interactive TUI application state and key handling.

use std::path::PathBuf;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dryrun_agent::{AgentOutcome, CancelHandle};
use dryrun_api::{TxId, TxRecord};

/// Active screen in the TUI state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    TaskInput,
    Progress,
    Review,
}

/// Action returned by [`App::handle_key`] for the event loop to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppAction {
    None,
    Quit,
    SubmitTask(String),
    CancelTask,
    Rewind,
    Commit,
}

/// Progress tracking state while an agent task is running.
#[derive(Debug, Clone)]
pub struct ProgressState {
    pub prompt: String,
    pub started_at: Instant,
    pub ticks: u64,
    pub logs: Vec<String>,
    pub cancelling: bool,
    pub cancel_handle: CancelHandle,
}

impl ProgressState {
    #[must_use]
    pub fn new(prompt: String, cancel_handle: CancelHandle) -> Self {
        Self {
            prompt,
            started_at: Instant::now(),
            ticks: 0,
            logs: vec!["Started shadow transaction and queued agent task...".to_owned()],
            cancelling: false,
            cancel_handle,
        }
    }

    pub fn push_log(&mut self, line: impl Into<String>) {
        self.logs.push(line.into());
        if self.logs.len() > 200 {
            let overflow = self.logs.len() - 200;
            self.logs.drain(0..overflow);
        }
    }
}

/// Summary state for the review screen (expanded with diffs and selection in review view).
#[derive(Debug, Clone)]
pub struct ReviewSummaryState {
    pub tx: TxId,
    pub assistant_message: String,
    pub steps_taken: usize,
    pub total_tokens: u64,
    pub status_banner: Option<String>,
}

/// Root TUI application state.
#[derive(Debug, Clone)]
pub struct App {
    pub root: PathBuf,
    pub screen: Screen,
    pub show_help: bool,
    pub input: String,
    pub cursor_byte: usize,
    pub status_message: Option<String>,
    pub recent_history: Vec<TxRecord>,
    pub progress: Option<ProgressState>,
    pub review: Option<ReviewSummaryState>,
}

impl App {
    /// Creates a new [`App`] starting on the task input screen.
    #[must_use]
    pub fn new(root: PathBuf, recent_history: Vec<TxRecord>) -> Self {
        Self {
            root,
            screen: Screen::TaskInput,
            show_help: false,
            input: String::new(),
            cursor_byte: 0,
            status_message: None,
            recent_history,
            progress: None,
            review: None,
        }
    }

    /// Transitions into the progress screen for `prompt`.
    pub fn start_progress(&mut self, prompt: String, cancel_handle: CancelHandle) {
        self.status_message = None;
        self.progress = Some(ProgressState::new(prompt, cancel_handle));
        self.screen = Screen::Progress;
    }

    /// Advances the progress spinner tick counter.
    pub fn tick(&mut self) {
        if let Some(progress) = &mut self.progress {
            progress.ticks = progress.ticks.wrapping_add(1);
        }
    }

    /// Transitions into the review screen after a task reaches `PREVIEW`.
    pub fn enter_review_from_outcome(&mut self, outcome: &AgentOutcome) {
        self.progress = None;
        self.review = Some(ReviewSummaryState {
            tx: outcome.tx,
            assistant_message: outcome.assistant_message.clone(),
            steps_taken: outcome.steps_taken,
            total_tokens: outcome.total_tokens.total_tokens,
            status_banner: None,
        });
        self.screen = Screen::Review;
    }

    /// Transitions into the review screen when a partial run stopped in `PREVIEW`.
    pub fn enter_review_partial(&mut self, tx: TxId, notice: String) {
        self.progress = None;
        self.review = Some(ReviewSummaryState {
            tx,
            assistant_message: notice.clone(),
            steps_taken: 0,
            total_tokens: 0,
            status_banner: Some(notice),
        });
        self.screen = Screen::Review;
    }

    /// Returns to the task input screen with an optional status message.
    pub fn return_to_task_input(&mut self, message: Option<String>, history: Vec<TxRecord>) {
        self.progress = None;
        self.review = None;
        self.status_message = message;
        self.recent_history = history;
        self.screen = Screen::TaskInput;
    }

    /// Handles a terminal key event and returns the resulting [`AppAction`].
    pub fn handle_key(&mut self, key: KeyEvent) -> AppAction {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if let Some(progress) = &self.progress {
                progress.cancel_handle.cancel();
            }
            return AppAction::Quit;
        }

        if self.show_help {
            return match key.code {
                KeyCode::Char('?') | KeyCode::Esc | KeyCode::F(1) | KeyCode::Enter => {
                    self.show_help = false;
                    AppAction::None
                }
                KeyCode::Char('q') => AppAction::Quit,
                _ => AppAction::None,
            };
        }

        match self.screen {
            Screen::TaskInput => self.handle_task_input_key(key),
            Screen::Progress => self.handle_progress_key(key),
            Screen::Review => self.handle_review_key(key),
        }
    }

    fn handle_task_input_key(&mut self, key: KeyEvent) -> AppAction {
        match key.code {
            KeyCode::Esc => AppAction::Quit,
            KeyCode::F(1) => {
                self.show_help = true;
                AppAction::None
            }
            KeyCode::Enter => {
                let prompt = self.input.trim().to_owned();
                if prompt.is_empty() {
                    self.status_message =
                        Some("Enter a task description before pressing Enter.".to_owned());
                    AppAction::None
                } else {
                    self.input.clear();
                    self.cursor_byte = 0;
                    AppAction::SubmitTask(prompt)
                }
            }
            KeyCode::Backspace => {
                if self.cursor_byte > 0
                    && let Some((idx, _)) =
                        self.input[..self.cursor_byte].char_indices().next_back()
                {
                    self.input.drain(idx..self.cursor_byte);
                    self.cursor_byte = idx;
                }
                AppAction::None
            }
            KeyCode::Delete => {
                if self.cursor_byte < self.input.len()
                    && let Some(ch) = self.input[self.cursor_byte..].chars().next()
                {
                    self.input
                        .drain(self.cursor_byte..self.cursor_byte + ch.len_utf8());
                }
                AppAction::None
            }
            KeyCode::Left => {
                if self.cursor_byte > 0
                    && let Some((idx, _)) =
                        self.input[..self.cursor_byte].char_indices().next_back()
                {
                    self.cursor_byte = idx;
                }
                AppAction::None
            }
            KeyCode::Right => {
                if self.cursor_byte < self.input.len()
                    && let Some(ch) = self.input[self.cursor_byte..].chars().next()
                {
                    self.cursor_byte += ch.len_utf8();
                }
                AppAction::None
            }
            KeyCode::Home => {
                self.cursor_byte = 0;
                AppAction::None
            }
            KeyCode::End => {
                self.cursor_byte = self.input.len();
                AppAction::None
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.input.insert(self.cursor_byte, c);
                self.cursor_byte += c.len_utf8();
                AppAction::None
            }
            _ => AppAction::None,
        }
    }

    fn handle_progress_key(&mut self, key: KeyEvent) -> AppAction {
        match key.code {
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.show_help = true;
                AppAction::None
            }
            KeyCode::Char('q') => {
                if let Some(progress) = &mut self.progress {
                    progress.cancelling = true;
                    progress.cancel_handle.cancel();
                }
                AppAction::Quit
            }
            KeyCode::Esc | KeyCode::Char('r') => {
                if let Some(progress) = &mut self.progress
                    && !progress.cancelling
                {
                    progress.cancelling = true;
                    progress.cancel_handle.cancel();
                    progress.push_log("Cancellation requested; stopping at preview...");
                }
                AppAction::CancelTask
            }
            _ => AppAction::None,
        }
    }

    fn handle_review_key(&mut self, key: KeyEvent) -> AppAction {
        match key.code {
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.show_help = true;
                AppAction::None
            }
            KeyCode::Char('q') => AppAction::Quit,
            KeyCode::Char('r') => AppAction::Rewind,
            KeyCode::Char('c') => AppAction::Commit,
            _ => AppAction::None,
        }
    }
}
