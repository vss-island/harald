//! Colors, borders and small pieces that all parts of the screen share.
//!
//! These are colors of the 256-color palette, because some terminals (such as
//! Terminal before macOS 26) don't show others. All characters are ones that
//! ordinary fonts have, without needing a patched font.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType};
use unicode_width::UnicodeWidthStr;

/// What has the focus, and what can be pressed.
pub const ACCENT: Color = Color::Cyan;
/// Details. Readable on dark and light backgrounds.
pub const DIM: Color = Color::Indexed(244);
/// Borders of what does not have the focus.
pub const BORDER: Color = Color::Indexed(240);
pub const RUNNING: Color = Color::Indexed(75);
pub const WAITING: Color = Color::Indexed(214);
pub const ERROR: Color = Color::Indexed(203);
pub const DONE: Color = Color::Indexed(78);
/// Behind the selected row.
pub const SELECTED: Color = Color::Indexed(238);
/// Behind the status bar.
pub const BAR: Color = Color::Indexed(236);

/// In front of the selected row.
pub const MARKER: &str = "▌";
/// Between details.
pub const DOT: &str = " · ";

/// Mark a row that has been drawn. Text without a color of its own, and dim
/// text, become light, because the row is dark even if the terminal is not.
pub fn select(row: Rect, background: Color, buf: &mut Buffer) {
    for position in row.intersection(buf.area).positions() {
        let cell = &mut buf[position];
        cell.bg = background;
        match cell.fg {
            Color::Reset => cell.fg = Color::Indexed(255),
            DIM => cell.fg = Color::Indexed(250),
            _ => {}
        }
    }
}

pub fn dim() -> Style {
    Style::default().fg(DIM)
}

pub fn accent() -> Style {
    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
}

/// Text on a border that stands out from it.
pub fn title(text: impl Into<String>) -> Span<'static> {
    let style = Style::default().fg(Color::Reset).add_modifier(Modifier::BOLD);
    Span::styled(text.into(), style)
}

/// A box with round corners.
pub fn block(focused: bool) -> Block<'static> {
    let color = if focused { ACCENT } else { BORDER };
    Block::bordered().border_type(BorderType::Rounded).border_style(Style::default().fg(color))
}

/// How many columns apart hints are.
pub const HINT_GAP: usize = 2;

/// Keys and what they do, written as `key:action`.
pub fn hints<'a>(hints: impl IntoIterator<Item = &'a str>) -> Line<'static> {
    let mut line = Line::default();
    for hint in hints {
        if !line.spans.is_empty() {
            line.spans.push(Span::raw(" ".repeat(HINT_GAP)));
        }
        // The key may be a colon.
        let (key, action) = hint.rsplit_once(':').unwrap_or(("", hint));
        line.spans.push(Span::styled(key.to_string(), Style::default().fg(ACCENT)));
        line.spans.push(Span::styled(format!(" {action}"), dim()));
    }
    line
}

/// Which hint is at a column, counted from the start of the first one.
pub fn hint_at<'a>(hints: impl IntoIterator<Item = &'a str>, column: usize) -> Option<usize> {
    let mut start = 0;
    for (i, hint) in hints.into_iter().enumerate() {
        let end = start + hint.width();
        if (start..end).contains(&column) {
            return Some(i);
        }
        start = end + HINT_GAP;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_the_selected_row_is_light() {
        let row = Rect::new(0, 0, 3, 1);
        let mut buf = Buffer::empty(row);
        buf.set_string(1, 0, "b", dim());
        buf.set_string(2, 0, "c", Style::default().fg(DONE));
        select(Rect::new(0, 0, 9, 9), SELECTED, &mut buf);
        assert!(buf.content.iter().all(|cell| cell.bg == SELECTED));
        let colors: Vec<_> = buf.content.iter().map(|cell| cell.fg).collect();
        assert_eq!(colors, [Color::Indexed(255), Color::Indexed(250), DONE]);
    }

    #[test]
    fn hints_are_found_where_they_are_drawn() {
        let all = ["↑/↓:choose", "::command", "q:quit"];
        assert_eq!(hints(all).to_string(), "↑/↓ choose  : command  q quit");
        assert_eq!(hint_at(all, 0), Some(0));
        assert_eq!(hint_at(all, 9), Some(0));
        assert_eq!(hint_at(all, 10), None);
        assert_eq!(hint_at(all, 12), Some(1));
        assert_eq!(hint_at(all, 28), Some(2));
        assert_eq!(hint_at(all, 29), None);
    }
}
