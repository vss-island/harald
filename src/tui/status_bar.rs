use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

use super::theme;

pub struct StatusBar<'a> {
    focus_label: &'a str,
    attention_count: usize,
    /// Written as `key:action`.
    hints: &'a [String],
    error: Option<&'a str>,
}

impl<'a> StatusBar<'a> {
    pub fn new(focus_label: &'a str, attention_count: usize, hints: &'a [String]) -> Self {
        Self { focus_label, attention_count, hints, error: None }
    }

    /// Show an error in place of the usual details.
    pub fn error(mut self, error: Option<&'a str>) -> Self {
        self.error = error;
        self
    }

    /// The hint at a column of a bar this wide.
    pub fn hint_at(&self, column: u16, width: u16) -> Option<usize> {
        if self.error.is_some() {
            return None;
        }
        let start = self.details().width();
        let column = (column as usize).checked_sub(start)?;
        theme::hint_at(self.fitting(start, width), column)
    }

    /// The hints there is room for. None is cut off.
    fn fitting(&self, start: usize, width: u16) -> impl Iterator<Item = &'a str> {
        let mut end = start;
        self.hints.iter().map(String::as_str).take_while(move |hint| {
            end += hint.width();
            let fits = end <= width as usize;
            end += theme::HINT_GAP;
            fits
        })
    }

    /// Everything in front of the hints or the error.
    fn details(&self) -> Line<'a> {
        let separator = || Span::styled(" │ ", Style::default().fg(theme::BORDER));
        let badge = Style::default().fg(Color::Black).bg(theme::ACCENT).add_modifier(Modifier::BOLD);
        let mut line = Line::from(vec![
            Span::styled(" harald ", badge),
            Span::styled(format!(" {}", self.focus_label), theme::accent()),
            separator(),
        ]);
        if self.error.is_none() {
            line.spans.push(if self.attention_count > 0 {
                Span::styled(
                    format!("{} need attention", self.attention_count),
                    Style::default().fg(theme::WAITING).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("✓ all clear", Style::default().fg(theme::DONE))
            });
            line.spans.push(separator());
        }
        line
    }
}

impl<'a> Widget for StatusBar<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        buf.set_style(area, Style::default().bg(theme::BAR));
        let mut line = self.details();
        if let Some(error) = self.error {
            line.spans.push(Span::styled(error, Style::default().fg(theme::ERROR)));
        } else {
            line.spans.extend(theme::hints(self.fitting(line.width(), area.width)).spans);
        }
        buf.set_line(area.x, area.y, &line, area.width);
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
        let widget = StatusBar::new("SIDEBAR", 0, &hints);
        let text = render_to_string(StatusBar::new("SIDEBAR", 0, &hints), 80, 1);
        let at = |wanted: &str| {
            let column = text[..text.find(wanted).unwrap()].width();
            widget.hint_at(column as u16, 80)
        };
        assert_eq!(at("^Q quit"), Some(0));
        assert_eq!(at(" new"), Some(1));
        assert_eq!(at(" ^T new"), None);
        assert_eq!(at("sidebar"), Some(3));
        assert_eq!(at("SIDEBAR"), None);
        assert_eq!(widget.hint_at(79, 80), None);
        assert_eq!(StatusBar::new("", 0, &hints).error(Some("no")).hint_at(30, 80), None);
    }

    #[test]
    fn hints_are_left_out_rather_than_cut_off() {
        let hints = hints();
        let bar = || StatusBar::new("SIDEBAR", 0, &hints);
        let end = render_to_string(bar(), 80, 1).trim_end().width() as u16;
        assert!(render_to_string(bar(), end, 1).contains("^G sidebar"));
        assert_eq!(bar().hint_at(end - 1, end), Some(3));
        let shorter = render_to_string(bar(), end - 1, 1);
        assert!(shorter.contains("^W kill") && !shorter.contains("^G"), "{shorter}");
        assert_eq!(bar().hint_at(end - 2, end - 1), None);
    }

    #[test]
    fn status_bar_all_clear() {
        let hints = hints();
        let widget = StatusBar::new("SIDEBAR", 0, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn status_bar_with_attention() {
        let hints = hints();
        let widget = StatusBar::new("TERMINAL", 2, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn status_bar_error() {
        let hints = hints();
        let widget = StatusBar::new("SIDEBAR", 0, &hints).error(Some("could not stop it"));
        let output = render_to_string(widget, 80, 1);
        assert!(output.contains("SIDEBAR │ could not stop it"), "{output}");
        assert!(!output.contains("^Q quit"));
    }

    #[test]
    fn status_bar_in_a_session() {
        let hints = hints();
        let widget = StatusBar::new("TERMINAL", 0, &hints);
        let output = render_to_string(widget, 50, 1);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn status_bar_dialog_mode() {
        let hints = hints();
        let widget = StatusBar::new("NEW SESSION", 0, &hints);
        let output = render_to_string(widget, 80, 1);
        insta::assert_snapshot!(output);
    }
}
