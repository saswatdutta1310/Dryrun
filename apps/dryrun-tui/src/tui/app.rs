//! Interactive TUI application state and key handling.

use std::path::{Path, PathBuf};
#[cfg(feature = "agent")]
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
#[cfg(feature = "agent")]
use dryrun_agent::{AgentOutcome, CancelHandle};
use dryrun_api::{RelPath, Selection, TxId, TxRecord};
use dryrun_diff::{
    FileContentChange, LineChangeKind, PdfTextStatus, SheetChangeKind, TreeChange,
    detect_secrets_in_bytes,
};

use crate::render::ReviewCard;

/// Active screen in the TUI state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    #[cfg(feature = "agent")]
    TaskInput,
    #[cfg(feature = "agent")]
    Progress,
    Review,
}

/// Action returned by [`App::handle_key`] for the event loop to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppAction {
    None,
    Quit,
    #[cfg(feature = "agent")]
    SubmitTask(String),
    #[cfg(feature = "agent")]
    CancelTask,
    Refresh,
    UndoLatest,
    Rewind,
    Commit(Selection),
}

/// Progress tracking state while an agent task is running.
#[cfg(feature = "agent")]
#[derive(Debug, Clone)]
pub struct ProgressState {
    pub prompt: String,
    pub started_at: Instant,
    pub ticks: u64,
    pub logs: Vec<String>,
    pub cancelling: bool,
    pub cancel_handle: CancelHandle,
}

#[cfg(feature = "agent")]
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

/// Single selectable file entry in the review screen.
#[derive(Debug, Clone)]
pub struct ReviewFileItem {
    pub rel_path: RelPath,
    pub badge: &'static str,
    pub display_name: String,
    pub selected: bool,
    pub diff_lines: Vec<String>,
}

/// Full interactive review and approval state for a transaction in `PREVIEW`.
#[derive(Debug, Clone)]
pub struct ReviewState {
    pub tx: TxId,
    pub assistant_message: String,
    pub steps_taken: usize,
    pub total_tokens: u64,
    pub status_banner: Option<String>,
    pub card: ReviewCard,
    pub items: Vec<ReviewFileItem>,
    pub selected_index: usize,
    pub diff_scroll: u16,
}

impl ReviewState {
    /// Builds a [`ReviewState`] from a [`ReviewCard`] with all files selected by default.
    #[must_use]
    pub fn from_card(
        card: ReviewCard,
        assistant_message: String,
        steps_taken: usize,
        total_tokens: u64,
        status_banner: Option<String>,
    ) -> Self {
        let mut items = Vec::new();

        for path in &card.added {
            if let Ok(rel_path) = RelPath::new(path) {
                let diff_lines = diff_lines_for_path(&card, path, "Added file");
                items.push(ReviewFileItem {
                    rel_path,
                    badge: "[+]",
                    display_name: path.clone(),
                    selected: true,
                    diff_lines,
                });
            }
        }
        for path in &card.modified {
            if let Ok(rel_path) = RelPath::new(path) {
                let diff_lines = diff_lines_for_path(&card, path, "Modified file");
                items.push(ReviewFileItem {
                    rel_path,
                    badge: "[~]",
                    display_name: path.clone(),
                    selected: true,
                    diff_lines,
                });
            }
        }
        for (from, to) in &card.renamed {
            if let Ok(rel_path) = RelPath::new(to) {
                let diff_lines = vec![format!("Renamed: {from} -> {to}")];
                items.push(ReviewFileItem {
                    rel_path,
                    badge: "[R]",
                    display_name: format!("{from} -> {to}"),
                    selected: true,
                    diff_lines,
                });
            }
        }
        for path in &card.deleted {
            if let Ok(rel_path) = RelPath::new(path) {
                let diff_lines = vec![format!("Deleted: {path}")];
                items.push(ReviewFileItem {
                    rel_path,
                    badge: "[-]",
                    display_name: path.clone(),
                    selected: true,
                    diff_lines,
                });
            }
        }

        Self {
            tx: card.tx,
            assistant_message,
            steps_taken,
            total_tokens,
            status_banner,
            card,
            items,
            selected_index: 0,
            diff_scroll: 0,
        }
    }

    /// Returns the currently highlighted file item, if any.
    #[must_use]
    pub fn current_item(&self) -> Option<&ReviewFileItem> {
        self.items.get(self.selected_index)
    }

    /// Builds a [`Selection`] from the currently checked files.
    #[must_use]
    pub fn build_selection(&self) -> Option<Selection> {
        let selected: Vec<RelPath> = self
            .items
            .iter()
            .filter(|item| item.selected)
            .map(|item| item.rel_path.clone())
            .collect();
        if selected.is_empty() {
            None
        } else if selected.len() == self.items.len() {
            Some(Selection::All)
        } else {
            Some(Selection::Paths(selected))
        }
    }
}

fn diff_lines_for_path(card: &ReviewCard, path: &str, fallback: &str) -> Vec<String> {
    let target = Path::new(path);
    for change in &card.tree_diff.changes {
        if let TreeChange::Modified { path: p, change } = change
            && p == target
        {
            return format_content_change(change);
        }
    }
    vec![format!("{fallback}: {path}")]
}

fn format_content_change(change: &FileContentChange) -> Vec<String> {
    match change {
        FileContentChange::Text(text) => {
            if text.truncated {
                return vec!["[TRUNCATED] Line diff exceeded size bounds.".to_owned()];
            }
            let mut lines = Vec::new();
            for hunk in &text.hunks {
                lines.push(format!(
                    "@@ -{},{} +{},{} @@",
                    hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
                ));
                for line in &hunk.lines {
                    match line.kind {
                        LineChangeKind::Context => lines.push(format!("  {}", line.content)),
                        LineChangeKind::Removed => lines.push(format!("- {}", line.content)),
                        LineChangeKind::Added => {
                            let content = if detect_secrets_in_bytes(
                                Path::new("line"),
                                line.content.as_bytes(),
                            )
                            .is_empty()
                            {
                                line.content.as_str()
                            } else {
                                "[REDACTED: likely secret]"
                            };
                            lines.push(format!("+ {content}"));
                        }
                    }
                }
            }
            if lines.is_empty() {
                lines.push("(no textual diff lines)".to_owned());
            }
            lines
        }
        FileContentChange::Xlsx(xlsx) => {
            if let Some(err) = &xlsx.error {
                return vec![format!("[ERROR] {err}")];
            }
            if xlsx.bytes_differ_without_parsed_diff {
                return vec![
                    "[NOTE] Raw bytes differ; cell values and formulas are identical.".to_owned(),
                ];
            }
            let mut lines = Vec::new();
            for sheet in &xlsx.sheets {
                let kind = match sheet.kind {
                    SheetChangeKind::Added => "added",
                    SheetChangeKind::Removed => "removed",
                    SheetChangeKind::Modified => "modified",
                };
                lines.push(format!("Sheet '{}' ({kind}):", sheet.name));
                for cell in &sheet.cell_diffs {
                    lines.push(format!("  {} changed", cell.address));
                }
            }
            lines
        }
        FileContentChange::Pdf(pdf) => {
            let mut lines = vec![format!(
                "Pages: {} -> {}",
                pdf.old
                    .page_count
                    .map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
                pdf.new
                    .page_count
                    .map_or_else(|| "unknown".to_owned(), |n| n.to_string())
            )];
            for (label, status) in [("Old", &pdf.old.text_status), ("New", &pdf.new.text_status)] {
                if let PdfTextStatus::EmptyOrUnextractable { reason }
                | PdfTextStatus::Failed { reason } = status
                {
                    lines.push(format!("{label} text: {reason}"));
                }
            }
            if let Some(text) = &pdf.text_diff
                && !text.is_empty()
            {
                lines.extend(format_content_change(&FileContentChange::Text(
                    text.clone(),
                )));
            }
            lines
        }
        FileContentChange::Binary(bin) => {
            let delta = if bin.size_delta > 0 {
                format!("+{}", bin.size_delta)
            } else {
                bin.size_delta.to_string()
            };
            vec![format!(
                "[BINARY: {}] {} -> {} bytes ({delta} bytes)",
                bin.new.kind, bin.old.size, bin.new.size
            )]
        }
    }
}

/// Root TUI application state.
#[derive(Debug, Clone)]
pub struct App {
    pub root: PathBuf,
    pub screen: Screen,
    pub show_help: bool,
    #[cfg(feature = "agent")]
    pub input: String,
    #[cfg(feature = "agent")]
    pub cursor_byte: usize,
    pub status_message: Option<String>,
    pub recent_history: Vec<TxRecord>,
    #[cfg(feature = "agent")]
    pub progress: Option<ProgressState>,
    pub review: Option<ReviewState>,
}

impl App {
    /// Creates a new [`App`].
    #[must_use]
    pub fn new(root: PathBuf, recent_history: Vec<TxRecord>) -> Self {
        Self {
            root,
            #[cfg(feature = "agent")]
            screen: Screen::TaskInput,
            #[cfg(not(feature = "agent"))]
            screen: Screen::Review,
            show_help: false,
            #[cfg(feature = "agent")]
            input: String::new(),
            #[cfg(feature = "agent")]
            cursor_byte: 0,
            status_message: None,
            recent_history,
            #[cfg(feature = "agent")]
            progress: None,
            review: None,
        }
    }

    /// Transitions into the progress screen for `prompt`.
    #[cfg(feature = "agent")]
    pub fn start_progress(&mut self, prompt: String, cancel_handle: CancelHandle) {
        self.status_message = None;
        self.progress = Some(ProgressState::new(prompt, cancel_handle));
        self.screen = Screen::Progress;
    }

    /// Advances the progress spinner tick counter.
    #[cfg(feature = "agent")]
    pub fn tick(&mut self) {
        if let Some(progress) = &mut self.progress {
            progress.ticks = progress.ticks.wrapping_add(1);
        }
    }

    /// Transitions into the review screen after a task completes in `PREVIEW`.
    #[cfg(feature = "agent")]
    pub fn enter_review_from_outcome(&mut self, card: ReviewCard, outcome: &AgentOutcome) {
        self.progress = None;
        self.review = Some(ReviewState::from_card(
            card,
            outcome.assistant_message.clone(),
            outcome.steps_taken,
            outcome.total_tokens.total_tokens,
            None,
        ));
        self.screen = Screen::Review;
    }

    /// Transitions into the review screen when a transaction is ready in `PREVIEW`.
    pub fn enter_review_partial(&mut self, card: ReviewCard, notice: String) {
        #[cfg(feature = "agent")]
        {
            self.progress = None;
        }
        self.review = Some(ReviewState::from_card(
            card,
            notice.clone(),
            0,
            0,
            if notice.is_empty() {
                None
            } else {
                Some(notice)
            },
        ));
        self.screen = Screen::Review;
    }

    /// Returns to the idle screen with an optional status message and refreshed history.
    pub fn return_to_idle(&mut self, message: Option<String>, history: Vec<TxRecord>) {
        #[cfg(feature = "agent")]
        {
            self.progress = None;
            self.screen = Screen::TaskInput;
        }
        #[cfg(not(feature = "agent"))]
        {
            self.screen = Screen::Review;
        }
        self.review = None;
        self.status_message = message;
        self.recent_history = history;
    }

    /// Handles a terminal key event and returns the resulting [`AppAction`].
    pub fn handle_key(&mut self, key: KeyEvent) -> AppAction {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            #[cfg(feature = "agent")]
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
            #[cfg(feature = "agent")]
            Screen::TaskInput => self.handle_task_input_key(key),
            #[cfg(feature = "agent")]
            Screen::Progress => self.handle_progress_key(key),
            Screen::Review => self.handle_review_key(key),
        }
    }

    #[cfg(feature = "agent")]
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

    #[cfg(feature = "agent")]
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
        let Some(review) = &mut self.review else {
            return match key.code {
                KeyCode::Char('?') | KeyCode::F(1) => {
                    self.show_help = true;
                    AppAction::None
                }
                KeyCode::Char('q') | KeyCode::Esc => AppAction::Quit,
                KeyCode::Char('g') | KeyCode::F(5) => AppAction::Refresh,
                KeyCode::Char('u') => AppAction::UndoLatest,
                _ => AppAction::None,
            };
        };

        match key.code {
            KeyCode::Char('?') | KeyCode::F(1) => {
                self.show_help = true;
                AppAction::None
            }
            KeyCode::Char('q') => AppAction::Quit,
            KeyCode::Char('g') | KeyCode::F(5) => AppAction::Refresh,
            KeyCode::Char('r') => AppAction::Rewind,
            KeyCode::Char(' ') => {
                if let Some(item) = review.items.get_mut(review.selected_index) {
                    item.selected = !item.selected;
                }
                AppAction::None
            }
            KeyCode::Char('c') => {
                if review.items.is_empty() {
                    review.status_banner = Some(
                        "No file changes to commit. Press r to rewind or q to quit.".to_owned(),
                    );
                    return AppAction::None;
                }
                match review.build_selection() {
                    Some(sel) => AppAction::Commit(sel),
                    None => {
                        review.status_banner = Some(
                            "No files selected. Press Space to select files or r to rewind."
                                .to_owned(),
                        );
                        AppAction::None
                    }
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if review.selected_index > 0 {
                    review.selected_index -= 1;
                    review.diff_scroll = 0;
                }
                AppAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if review.selected_index + 1 < review.items.len() {
                    review.selected_index += 1;
                    review.diff_scroll = 0;
                }
                AppAction::None
            }
            KeyCode::PageDown => {
                review.diff_scroll = review.diff_scroll.saturating_add(5);
                AppAction::None
            }
            KeyCode::PageUp => {
                review.diff_scroll = review.diff_scroll.saturating_sub(5);
                AppAction::None
            }
            _ => AppAction::None,
        }
    }
}
