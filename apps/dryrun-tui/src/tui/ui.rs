//! Ratatui rendering for the interactive task, progress, review, and help views.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph, Wrap};

use crate::tui::app::{App, Screen};

#[cfg(feature = "agent")]
const SPINNER_FRAMES: [&str; 4] = ["|", "/", "-", "\\"];

/// Renders the current [`App`] state into `frame`.
pub fn draw(frame: &mut Frame, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(3),
        ])
        .split(frame.area());

    draw_header(frame, chunks[0], app);

    match app.screen {
        #[cfg(feature = "agent")]
        Screen::TaskInput => draw_task_input(frame, chunks[1], app),
        #[cfg(feature = "agent")]
        Screen::Progress => draw_progress(frame, chunks[1], app),
        Screen::Review => draw_review(frame, chunks[1], app),
    }

    draw_footer(frame, chunks[2], app);

    if app.show_help {
        draw_help_modal(frame, frame.area());
    }
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let screen_name = match app.screen {
        #[cfg(feature = "agent")]
        Screen::TaskInput => "TASK",
        #[cfg(feature = "agent")]
        Screen::Progress => "RUNNING",
        Screen::Review => "REVIEW",
    };

    let line = Line::from(vec![
        Span::styled(
            " dryrun ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("[{screen_name}]"),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  workspace: {}", app.root.display())),
    ]);

    let header = Paragraph::new(line).block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, area);
}

#[cfg(feature = "agent")]
fn draw_task_input(frame: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Min(4),
        ])
        .split(area);

    let input_block = Block::default()
        .title(" Describe a task to run in the shadow workspace ")
        .borders(Borders::ALL);
    let inner = input_block.inner(chunks[0]);
    let input_widget = Paragraph::new(app.input.as_str())
        .wrap(Wrap { trim: false })
        .block(input_block);
    frame.render_widget(input_widget, chunks[0]);

    // Position the terminal cursor inside the task input box when help is closed.
    if !app.show_help && inner.width > 0 && inner.height > 0 {
        let prefix_chars = app.input[..app.cursor_byte].chars().count() as u16;
        let cursor_x = inner.x + (prefix_chars % inner.width);
        let cursor_y = inner.y + (prefix_chars / inner.width).min(inner.height.saturating_sub(1));
        frame.set_cursor_position((cursor_x, cursor_y));
    }

    let status_text = app.status_message.as_deref().unwrap_or(
        "Edits run in an isolated shadow workspace. Real files stay untouched until you commit.",
    );
    let status_style = if app.status_message.is_some() {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Gray)
    };
    let status = Paragraph::new(Span::styled(status_text, status_style))
        .block(Block::default().title(" Status ").borders(Borders::ALL));
    frame.render_widget(status, chunks[1]);

    let history_items: Vec<ListItem> = if app.recent_history.is_empty() {
        vec![ListItem::new("No previous transactions in this workspace.")]
    } else {
        app.recent_history
            .iter()
            .rev()
            .take(8)
            .map(|rec| {
                let note = rec.summary.as_deref().unwrap_or("-");
                ListItem::new(format!("{} [{}] {}", rec.id, rec.state, note))
            })
            .collect()
    };
    let history = List::new(history_items).block(
        Block::default()
            .title(" Recent Transactions ")
            .borders(Borders::ALL),
    );
    frame.render_widget(history, chunks[2]);
}

#[cfg(feature = "agent")]
fn draw_progress(frame: &mut Frame, area: Rect, app: &App) {
    let Some(progress) = &app.progress else {
        return;
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(4), Constraint::Min(4)])
        .split(area);

    let spinner = SPINNER_FRAMES[(progress.ticks as usize) % SPINNER_FRAMES.len()];
    let elapsed = progress.started_at.elapsed().as_secs();
    let state_label = if progress.cancelling {
        "Cancelling..."
    } else {
        "Running in shadow workspace..."
    };

    let header_lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {spinner} "),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(state_label, Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(format!("  ({elapsed}s elapsed)")),
        ]),
        Line::from(format!(" Task: {}", progress.prompt)),
    ];
    let banner = Paragraph::new(header_lines)
        .wrap(Wrap { trim: true })
        .block(Block::default().title(" Progress ").borders(Borders::ALL));
    frame.render_widget(banner, chunks[0]);

    let log_items: Vec<ListItem> = progress
        .logs
        .iter()
        .map(|line| ListItem::new(line.as_str()))
        .collect();
    let logs = List::new(log_items).block(
        Block::default()
            .title(" Activity Log ")
            .borders(Borders::ALL),
    );
    frame.render_widget(logs, chunks[1]);
}

fn draw_review(frame: &mut Frame, area: Rect, app: &App) {
    let Some(review) = &app.review else {
        draw_review_empty(frame, area, app);
        return;
    };

    let risk_height = if review.card.risk_flags.is_empty() {
        4
    } else {
        (3 + review.card.risk_flags.len() as u16).min(8)
    };

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(risk_height), Constraint::Min(6)])
        .split(area);

    let mut summary_lines = vec![Line::from(vec![
        Span::styled(
            format!("{} ", review.tx),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(&review.card.summary.headline),
    ])];

    if let Some(banner) = &review.status_banner {
        summary_lines.push(Line::from(Span::styled(
            banner.as_str(),
            Style::default().fg(Color::Yellow),
        )));
    }

    if review.card.risk_flags.is_empty() {
        summary_lines.push(Line::from(Span::styled(
            "[NONE] No risk flags detected.",
            Style::default().fg(Color::Green),
        )));
    } else {
        for flag in &review.card.risk_flags {
            summary_lines.push(Line::from(Span::styled(
                format!("[RISK] {}", flag.reason),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )));
        }
    }

    let summary = Paragraph::new(summary_lines)
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .title(" Summary & Risk Flags ")
                .borders(Borders::ALL),
        );
    frame.render_widget(summary, outer[0]);

    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(outer[1]);

    let file_items: Vec<ListItem> = if review.items.is_empty() {
        vec![ListItem::new(" (no file changes)")]
    } else {
        review
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let check = if item.selected { "[x]" } else { "[ ]" };
                let pointer = if idx == review.selected_index {
                    ">"
                } else {
                    " "
                };
                let style = if idx == review.selected_index {
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else if !item.selected {
                    Style::default().fg(Color::DarkGray)
                } else {
                    Style::default()
                };
                ListItem::new(Line::from(Span::styled(
                    format!("{pointer} {check} {} {}", item.badge, item.display_name),
                    style,
                )))
            })
            .collect()
    };

    let files_list = List::new(file_items).block(
        Block::default()
            .title(" Changes (Space: toggle) ")
            .borders(Borders::ALL),
    );
    frame.render_widget(files_list, panes[0]);

    let diff_lines: Vec<Line> = match review.current_item() {
        Some(item) => item
            .diff_lines
            .iter()
            .map(|line| {
                let style = if line.starts_with("+ ") {
                    if line.contains("[REDACTED:") {
                        Style::default().fg(Color::Yellow)
                    } else {
                        Style::default().fg(Color::Green)
                    }
                } else if line.starts_with("- ") {
                    Style::default().fg(Color::Red)
                } else if line.starts_with("@@") {
                    Style::default().fg(Color::Cyan)
                } else {
                    Style::default()
                };
                Line::from(Span::styled(line.as_str(), style))
            })
            .collect(),
        None => vec![Line::from(review.assistant_message.as_str())],
    };

    let diff_title = review.current_item().map_or_else(
        || " Diff & Details ".to_owned(),
        |item| format!(" Diff: {} ", item.display_name),
    );
    let diff_pane = Paragraph::new(diff_lines)
        .scroll((review.diff_scroll, 0))
        .wrap(Wrap { trim: false })
        .block(Block::default().title(diff_title).borders(Borders::ALL));
    frame.render_widget(diff_pane, panes[1]);
}

fn draw_review_empty(frame: &mut Frame, area: Rect, app: &App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Min(4),
        ])
        .split(area);

    let guide = Paragraph::new(vec![
        Line::from("No staged transaction is currently open for review."),
        Line::from(
            "Connect your own agent via dryrun-mcp (or run dryrun begin/write), then press 'g' to refresh.",
        ),
        Line::from("Note: Only edits made through Dryrun tools are protected."),
    ])
    .wrap(Wrap { trim: true })
    .block(
        Block::default()
            .title(" Waiting for Staged Changes ")
            .borders(Borders::ALL),
    );
    frame.render_widget(guide, chunks[0]);

    let status_text = app
        .status_message
        .as_deref()
        .unwrap_or("Real files stay untouched until you review and commit a staged transaction.");
    let status_style = if app.status_message.is_some() {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::Gray)
    };
    let status = Paragraph::new(Span::styled(status_text, status_style))
        .block(Block::default().title(" Status ").borders(Borders::ALL));
    frame.render_widget(status, chunks[1]);

    let history_items: Vec<ListItem> = if app.recent_history.is_empty() {
        vec![ListItem::new("No previous transactions in this workspace.")]
    } else {
        app.recent_history
            .iter()
            .rev()
            .take(8)
            .map(|rec| {
                let note = rec.summary.as_deref().unwrap_or("-");
                ListItem::new(format!("{} [{}] {}", rec.id, rec.state, note))
            })
            .collect()
    };
    let history = List::new(history_items).block(
        Block::default()
            .title(" Recent Transactions ")
            .borders(Borders::ALL),
    );
    frame.render_widget(history, chunks[2]);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let hints = match app.screen {
        #[cfg(feature = "agent")]
        Screen::TaskInput => "Enter: run task | Esc / Ctrl+C: quit | F1: help",
        #[cfg(feature = "agent")]
        Screen::Progress => "Esc / r: cancel to preview | q: quit | ?: help",
        Screen::Review if app.review.is_some() => {
            "c: commit | r: rewind | space: select | g: refresh | q: quit | ?: help"
        }
        Screen::Review => "g: refresh | u: undo last committed | q / Esc: quit | ?: help",
    };
    let footer = Paragraph::new(hints)
        .style(Style::default().fg(Color::Gray))
        .block(Block::default().borders(Borders::ALL));
    frame.render_widget(footer, area);
}

fn draw_help_modal(frame: &mut Frame, area: Rect) {
    let modal = centered_rect(70, 60, area);
    frame.render_widget(Clear, modal);

    #[allow(unused_mut)]
    let mut lines = vec![
        Line::from(Span::styled(
            "dryrun TUI Keybindings",
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];

    #[cfg(feature = "agent")]
    lines.extend([
        Line::from("Task Screen:"),
        Line::from("  Enter          Submit task to shadow workspace"),
        Line::from("  Esc / Ctrl+C   Quit dryrun"),
        Line::from("  F1             Toggle this help"),
        Line::from(""),
    ]);

    lines.extend([
        Line::from("Review Screen:"),
        Line::from("  Space          Toggle file selection"),
        Line::from("  c              Commit selected changes"),
        Line::from("  r              Rewind / discard transaction"),
        Line::from("  g / F5         Refresh staged transactions"),
        Line::from("  u              Stage undo for latest committed tx"),
        Line::from("  q              Quit dryrun"),
        Line::from("  ? / F1         Toggle this help"),
        Line::from(""),
        Line::from("Press ?, Esc, or Enter to close."),
    ]);

    let help = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(Block::default().title(" Help ").borders(Borders::ALL));
    frame.render_widget(help, modal);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}
