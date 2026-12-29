//! Drawing of the browser.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Row, Table, TableState, Wrap};

use super::{Mode, Model};
use crate::format::{escape_name, format_count, format_number, format_size};
use crate::tree::{Order, SortBy};

/// Width of the usage bar.
pub const BAR_WIDTH: usize = 24;

pub fn draw(frame: &mut Frame, model: &Model) {
    if model.mode == Mode::Deleting {
        overlay(
            frame,
            "Working",
            vec![
                Line::from("Permanently deleting marked entries, then rescanning..."),
                Line::from("Please wait. This operation cannot be undone."),
            ],
        );
        return;
    }
    let areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(frame.area());

    header(frame, areas[0], model);
    listing(frame, areas[1], model);
    footer(frame, areas[2], model);

    if model.mode == Mode::Help {
        overlay(frame, "Keys", help_text());
    } else if model.mode == Mode::ConfirmDelete {
        let marks = model
            .session
            .marks()
            .expect("only marked entries are confirmed");
        let mut lines = vec![
            Line::from("PERMANENT deletion. No Trash and no undo."),
            Line::from("Folders include ALL contents, even filtered/unscanned entries."),
            Line::from(format!(
                "{} marked entries; estimated release: ~{}",
                marks.len(),
                format_size(marks.usage(), model.size_format),
            )),
            Line::from("Estimate is scanned allocation, not guaranteed free space."),
            Line::from("Hard links, snapshots and shared blocks can retain storage."),
            Line::from(""),
        ];
        lines.extend(
            marks
                .paths()
                .map(|path| Line::from(escape_name(&format!("{:?}", marks.root().join(path))))),
        );
        overlay_scrolled(
            frame,
            "Review permanent deletion",
            lines,
            model.dialog_scroll,
            Some(format!(
                "Type DELETE: {} | Enter apply | Esc cancel | PgUp/PgDn review",
                model.confirmation,
            )),
        );
    } else if model.mode == Mode::Message {
        overlay_scrolled(
            frame,
            "Result",
            model
                .message
                .lines()
                .map(|line| Line::from(escape_name(line)))
                .collect(),
            model.dialog_scroll,
            Some("PgUp/PgDn scroll | Any other key closes".into()),
        );
    }
}

fn header(frame: &mut Frame, area: Rect, model: &Model) {
    let session = &model.session;
    let dir = session.current();
    let total = dir.stats.shown_size(session.apparent());
    let (sort, order) = session.sort();
    let sort = match sort {
        SortBy::Usage | SortBy::ApparentSize => "size",
        SortBy::Name => "name",
        SortBy::ItemCount => "items",
        SortBy::Mtime => "mtime",
    };
    let arrow = if order == Order::Descending {
        "↓"
    } else {
        "↑"
    };

    let left = format!(
        " {} — {}, {} items",
        escape_name(&session.current_path().to_string_lossy()),
        format_size(total, model.size_format),
        format_number(dir.stats.items)
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(left, Style::default().add_modifier(Modifier::BOLD)),
            Span::raw("   "),
            Span::styled(
                format!("{sort} {arrow}"),
                Style::default().fg(Color::DarkGray),
            ),
        ]))
        .style(Style::default().bg(Color::Rgb(30, 30, 40))),
        area,
    );
}

fn listing(frame: &mut Frame, area: Rect, model: &Model) {
    let session = &model.session;
    let rows = session.rows();
    let parent = session.relative_path();
    let largest = rows
        .iter()
        .map(|row| row.stats.shown_size(session.apparent()))
        .max()
        .unwrap_or(0)
        .max(1);

    // Build only the lines that fit, ending at the cursor once it leaves the
    // first page.
    let height = usize::from(area.height);
    let first = (model.cursor + 1).saturating_sub(height).min(rows.len());
    let visible = &rows[first..rows.len().min(first + height)];
    let table_rows: Vec<Row> = visible
        .iter()
        .map(|row| {
            let size = row.stats.shown_size(session.apparent());
            let share = (size as f64 / largest as f64).clamp(0.0, 1.0);
            let filled = (share * BAR_WIDTH as f64).round() as usize;

            let escaped = escape_name(&row.name);
            let marked = session
                .marks()
                .is_some_and(|marks| marks.covers(&parent.join(&row.fs_name)));
            let marker = if marked {
                Span::styled(
                    "D",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::raw(" ")
            };
            let name = if row.dir_index.is_some() {
                Span::styled(
                    format!("/{escaped}"),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::raw(escaped)
            };

            Row::new(vec![
                Line::from(marker),
                Line::from(Span::styled(
                    row.stats.flag.as_char().to_string(),
                    Style::default().fg(Color::Red),
                )),
                Line::from(Span::styled(
                    format!("{:>10}", format_size(size, model.size_format)),
                    Style::default().fg(Color::Yellow),
                )),
                Line::from(vec![
                    Span::styled("█".repeat(filled), Style::default().fg(Color::Green)),
                    Span::styled(
                        "░".repeat(BAR_WIDTH - filled),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]),
                Line::from(Span::styled(
                    format!("{:>4.0}%", share * 100.0),
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(Span::styled(
                    format!("{:>7}", format_count(row.stats.items)),
                    Style::default().fg(Color::DarkGray),
                )),
                Line::from(name),
            ])
        })
        .collect();

    let mut state = TableState::default().with_selected(Some(model.cursor.saturating_sub(first)));
    frame.render_stateful_widget(
        Table::new(
            table_rows,
            [
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(10),
                Constraint::Length(BAR_WIDTH as u16),
                Constraint::Length(5),
                Constraint::Length(7),
                Constraint::Min(10),
            ],
        )
        .row_highlight_style(Style::default().bg(Color::Rgb(50, 50, 70)))
        .column_spacing(1),
        area,
        &mut state,
    );
}

fn footer(frame: &mut Frame, area: Rect, model: &Model) {
    let text = if model.mode == Mode::Filtering {
        format!(" /{}", escape_name(model.session.filter()))
    } else if model.mode == Mode::Browsing {
        match model.session.marks() {
            Some(marks) if marks.len() > 0 => format!(
                " D: {} marked | ~{} potential release | d toggle  x apply  u clear  q review & quit  ? help",
                marks.len(),
                format_size(marks.usage(), model.size_format),
            ),
            Some(_) => {
                " ↑↓ move  → enter  ← up  d mark delete  x apply  / filter  ? help  q quit".into()
            }
            None => " READ-ONLY | ↑↓ move  → enter  ← up  / filter  ? help  q quit".into(),
        }
    } else {
        " Deletion requires typing DELETE; Esc cancels. Marks alone never delete files.".into()
    };
    frame.render_widget(
        Paragraph::new(text).style(Style::default().fg(Color::Gray)),
        area,
    );
}

fn overlay(frame: &mut Frame, title: &str, lines: Vec<Line<'static>>) {
    overlay_scrolled(frame, title, lines, 0, None);
}

fn overlay_scrolled(
    frame: &mut Frame,
    title: &str,
    lines: Vec<Line<'static>>,
    scroll: u16,
    prompt: Option<String>,
) {
    let width = 90.min(frame.area().width.saturating_sub(2));
    let inner_width = usize::from(width.saturating_sub(2)).max(1);
    let content_height: usize = lines
        .iter()
        .map(|line| line.width().max(1).div_ceil(inner_width))
        .sum();
    let prompt_height = prompt.as_ref().map_or(0, |prompt| {
        prompt.chars().count().div_ceil(inner_width) as u16 + 1
    });
    let height = (content_height.saturating_add(2).min(u16::MAX as usize) as u16)
        .saturating_add(prompt_height)
        .min(frame.area().height);
    let area = Rect {
        x: (frame.area().width.saturating_sub(width)) / 2,
        y: (frame.area().height.saturating_sub(height)) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title.to_string());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let parts =
        Layout::vertical([Constraint::Min(0), Constraint::Length(prompt_height)]).split(inner);
    let max_scroll = content_height
        .saturating_sub(parts[0].height as usize)
        .min(u16::MAX as usize) as u16;
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll.min(max_scroll), 0)),
        parts[0],
    );
    if let Some(prompt) = prompt {
        frame.render_widget(
            Paragraph::new(prompt)
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(Color::Yellow)),
            parts[1],
        );
    }
}

fn help_text() -> Vec<Line<'static>> {
    [
        "↑/k ↓/j     move          g/G   top/bottom",
        "→/l/Enter   enter dir     ←/h   parent dir",
        "s           sort by size  n     sort by name",
        "C           sort by count m     sort by mtime",
        "            (repeat a sort key to reverse it)",
        "a           apparent size vs disk usage",
        "/           filter by name, Esc clears",
        "d/Delete    mark/unmark for permanent deletion",
        "x           review and apply marked deletions",
        "u           clear all deletion marks",
        "D           marked (or inside a marked folder)",
        "q           review pending deletions, then quit",
        "            Esc cancels; u then q discards marks",
        "            Saved reports are read-only",
    ]
    .into_iter()
    .map(Line::from)
    .collect()
}
