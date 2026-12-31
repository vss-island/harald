use std::time::Duration;

use crate::host::screen::Screen;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};

use super::{logo, theme};

/// Main area while there is no session to show.
pub struct MainArea {
    title: Line<'static>,
    focused: bool,
    covered: bool,
    shown_for: Duration,
    new_session_key: String,
}

impl MainArea {
    pub fn new(title: impl Into<Line<'static>>) -> Self {
        Self { title: title.into(), focused: false, covered: false, shown_for: Duration::ZERO, new_session_key: "Ctrl+T".to_string() }
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// A dialog is in front, so leave out the logo, which would stick out.
    pub fn covered(mut self, covered: bool) -> Self {
        self.covered = covered;
        self
    }

    /// How long the logo has been on screen, because it moves.
    pub fn shown_for(mut self, shown_for: Duration) -> Self {
        self.shown_for = shown_for;
        self
    }

    /// The key to suggest while there is nothing to show.
    pub fn new_session_key(mut self, key: String) -> Self {
        self.new_session_key = key;
        self
    }
}

/// Rows for the message below the logo and the empty one above it.
const BELOW_LOGO: u16 = 2;

/// When to draw the empty main area again because its logo moves.
pub fn next_logo_change(area: Rect, shown_for: Duration) -> Option<Duration> {
    logo::next_change(inner_area(area), BELOW_LOGO, shown_for)
}

fn pane_block(mut title: Line<'static>, scroll_offset: usize, focused: bool) -> Block<'static> {
    title.spans.insert(0, " ".into());
    title.spans.push(" ".into());
    let block = theme::block(focused).title(title);
    if scroll_offset == 0 {
        return block;
    }
    let scrolled = Span::styled(format!(" ↑ {scroll_offset} lines "), theme::accent());
    block.title_bottom(Line::from(scrolled).right_aligned())
}

/// The part of the main area left inside its border.
pub fn inner_area(area: Rect) -> Rect {
    theme::block(false).inner(area)
}

/// Main area showing a session.
pub struct HostedArea<'a> {
    screen: &'a mut Screen,
    title: Line<'static>,
    focused: bool,
}

impl<'a> HostedArea<'a> {
    pub fn new(screen: &'a mut Screen, title: Line<'static>, focused: bool) -> Self {
        Self { screen, title, focused }
    }

    pub fn render(self, area: Rect, buf: &mut Buffer) {
        let block = pane_block(self.title, self.screen.scroll_offset(), self.focused);
        Widget::render(block, area, buf);
        self.screen.render(inner_area(area), buf);
    }
}

impl Widget for MainArea {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let block = pane_block(self.title, 0, self.focused);
        let inner = block.inner(area);
        Widget::render(block, area, buf);
        if self.covered {
            return;
        }

        let msg = format!("Press {} to create a new session", self.new_session_key);
        // The message goes below the logo, after an empty row.
        let y = match logo::render(inner, BELOW_LOGO, self.shown_for, buf) {
            Some(y) => y + 1,
            None => inner.y + inner.height / 2,
        };
        if inner.width as usize > msg.len() && inner.height > 1 {
            let x = inner.x + (inner.width - msg.len() as u16) / 2;
            buf.set_string(x, y, &msg, theme::dim());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_helpers::render_to_string;

    #[test]
    fn main_area_empty_large() {
        let widget = MainArea::new("harald".to_string());
        let output = render_to_string(widget, 60, 24);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn main_area_empty_small() {
        let widget = MainArea::new("harald".to_string());
        let output = render_to_string(widget, 40, 5);
        insta::assert_snapshot!(output);
    }

    fn render_session(output: &str, scrolled: i32) -> String {
        let area = Rect::new(0, 0, 60, 10);
        let inner = inner_area(area);
        let mut screen = Screen::new(inner.width, inner.height);
        screen.feed(output.as_bytes());
        screen.scroll(scrolled);
        let mut buf = Buffer::empty(area);
        HostedArea::new(&mut screen, "test-session".into(), false).render(area, &mut buf);
        crate::tui::test_helpers::buffer_to_string(&buf)
    }

    #[test]
    fn main_area_with_plain_text() {
        insta::assert_snapshot!(render_session("hello world\r\nline 2\r\nline 3", 0));
    }

    #[test]
    fn main_area_scroll_indicator() {
        let lines: String = (1..=60).map(|n| format!("line {n}\r\n")).collect();
        insta::assert_snapshot!(render_session(&lines, 42));
    }
}
