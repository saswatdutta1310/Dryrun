//! Terminal lifecycle management: raw mode, alternate screen, and panic-safe restoration.

use std::io::{self, Stdout};
use std::panic;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::cursor::Show;
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

use crate::cli::CliError;

static PANIC_HOOK_ONCE: Once = Once::new();
static TUI_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Guard that enters raw mode and alternate screen and restores the terminal on drop or panic.
pub struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    /// Enters raw mode, switches to the alternate screen, and installs a panic-safe restore hook.
    pub fn enter() -> Result<Self, CliError> {
        install_panic_hook();

        enable_raw_mode().map_err(|e| {
            CliError::new(
                format!("Failed to enable terminal raw mode: {e}."),
                "Run 'dryrun' in an interactive terminal or pass a subcommand like 'dryrun --help'.",
            )
        })?;

        let mut stdout = io::stdout();
        if let Err(e) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(CliError::new(
                format!("Failed to enter alternate terminal screen: {e}."),
                "Check terminal capabilities and retry.",
            ));
        }

        TUI_ACTIVE.store(true, Ordering::SeqCst);

        let backend = CrosstermBackend::new(stdout);
        let terminal = match Terminal::new(backend) {
            Ok(t) => t,
            Err(e) => {
                restore_terminal_best_effort();
                TUI_ACTIVE.store(false, Ordering::SeqCst);
                return Err(CliError::new(
                    format!("Failed to initialize terminal backend: {e}."),
                    "Check terminal size and capabilities, then retry.",
                ));
            }
        };

        Ok(Self { terminal })
    }

    /// Returns a mutable reference to the underlying ratatui [`Terminal`].
    pub fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if TUI_ACTIVE.swap(false, Ordering::SeqCst) {
            restore_terminal_best_effort();
        }
    }
}

fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if TUI_ACTIVE.swap(false, Ordering::SeqCst) {
                restore_terminal_best_effort();
            }
            prev(info);
        }));
    });
}

/// Best-effort terminal restoration used on normal exit, error return, and panics.
pub fn restore_terminal_best_effort() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen, Show);
}
