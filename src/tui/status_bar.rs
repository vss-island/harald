use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

const BG: Color = Color::Rgb(30, 30, 46);
/// Pieces of text in front of the first hint.
const BEFORE_HINTS: usize = 7;

pub struct StatusBar<'a> {
    focus_label: &'a str,
    session_count: usize,
    attention_count: usize,
    hints: &'a [String],
    error: Option<&'a str>,
}

impl<'a> StatusBar<'a> {
    pub fn new(focus_label: &'a str, session_count: usize, attention_count: usize, hints: &'a [String]) -> Self {
        Self { focus_label, session_count, attention_count, hints, error: None }
    }

    /// Show an error in place of the usual details.
    pub fn error(mut self, error: Option<&'a str>) -> Self {
        self.error = error;
        self
    }

    /// The hint at a column of the bar.
    pub fn hint_at(&self, column: u16) -> Option<usize> {
        let line = self.line();
        let mut start = 0;
        for (i, span) in line.spans.iter().enumerate() {
            let end = start + span.width();
            if (start..end).contains(&(column as usize)) {
                // Every other span is the space between two hints.
                let i = i.checked_sub(BEFORE_HINTS).filter(|i| i % 2 == 0)?;
                return self.error.is_none().then_some(i / 2);
            }
            start = end;
        }
        None
    }

    fn line(&self) -> Line<'a> {
        let attention_span = if self.attention_count > 0 {
            Span::styled(
                format!("{} need attention", self.attention_count),
                Style::default().fg(Color::Red).bg(BG).add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled("all clear", Style::default().fg(Color::Green).bg(BG))
        };

        let mut line = Line::from(vec![
            Span::styled(" herald ", Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {} ", self.focus_label), Style::default().fg(Color::Cyan).bg(BG)),
            Span::styled(" | ", Style::default().fg(Color::DarkGray).bg(BG)),
            Span::styled(format!("{} sessions", self.session_count), Style::default().fg(Color::White).bg(BG)),
            Span::styled(" | ", Style::default().fg(Color::DarkGray).bg(BG)),
            attention_span,
            Span::styled(" | ", Style::default().fg(Color::DarkGray).bg(BG)),
        ]);
        debug_assert_eq!(line.spans.len(), BEFORE_HINTS);
        let style = Style::default().fg(Color::DarkGray).bg(BG);
        for (i, hint) in self.hints.iter().enumerate() {
            if i > 0 {
                line.spans.push(Span::styled(" ", style));
            }
            line.spans.push(Span::styled(hint.as_str(), style));
        }

        if let Some(error) = self.error {
            line.spans.truncate(3);
            line.spans.push(Span::styled(error, Style::default().fg(Color::Red).bg(BG)));
        }

        line
    }
}

impl<'a> Widget for StatusBar<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        buf.set_style(area, Style::default().bg(BG));
        buf.set_line(area.x, area.y, &self.line(), area.width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_helpers::render_to_string;

    fn hints() -> Vec<String> {
        ["^Q:quit", "^T:new", "^W:kill", "^G:sidebar"].map(String::from).to_vec()
    }

    #[test]
    fn hints_are_found_by_column() {
        let hints = hints();
        let widget = StatusBar::new("SIDEBAR", 3, 0, &hints);
        let text = render_to_string(StatusBar::new("SIDEBAR", 3, 0, &hints), 80, 1);
        let at = |wanted: &str| widget.hint_at(text.find(wanted).unwrap() as u16);
        assert_eq!(at("^Q:quit"), Some(0));
        assert_eq!(at(":new"), Some(1));
        assert_eq!(at(" ^T:new"), None);
        assert_eq!(at("sidebar"), Some(3));
        assert_eq!(at("SIDEBAR"), None);
        assert_eq!(widget.hint_at(79), None);
        assert_eq!(StatusBar::new("", 0, 0, &hints).error(Some("no")).hint_at(30), None);
    }

    #[test]
    fn status_bar_all_clear() {
        let hints = hints();
        let widget = StatusBar::new("SIDEBAR", 3, 0, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn status_bar_with_attention() {
        let hints = hints();
        let widget = StatusBar::new("TERMINAL", 5, 2, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn status_bar_error() {
        let hints = hints();
        let widget = StatusBar::new("SIDEBAR", 1, 0, &hints).error(Some("could not stop it"));
        let output = render_to_string(widget, 80, 1);
        assert!(output.contains("SIDEBAR  | could not stop it"), "{output}");
        assert!(!output.contains("^Q:quit"));
    }

    #[test]
    fn status_bar_zero_sessions() {
        let hints = hints();
        let widget = StatusBar::new("SIDEBAR", 0, 0, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn status_bar_dialog_mode() {
        let hints = hints();
        let widget = StatusBar::new("NEW SESSION", 1, 0, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }
}
