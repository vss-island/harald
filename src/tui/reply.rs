//! Box to write to a session without opening it, with what it last said.

use std::time::Instant;

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::dialogs::{dialog_block, TextInput};
use super::theme;
use crate::session::model::{Said, Session, SessionId};

/// Rows of the message being written that are shown at once.
const INPUT_ROWS: usize = 6;

pub struct ReplyBox {
    pub target: SessionId,
    pub input: TextInput,
    /// How many rows the shown message is scrolled up from its end.
    pub scrolled: usize,
    pub sending: Option<Sending>,
}

/// A message on its way into a session's prompt.
pub struct Sending {
    /// When the last step was taken.
    pub since: Instant,
    /// It is in the prompt, and Enter was pressed.
    pub entered: bool,
    /// The latest message when Enter was pressed.
    pub before: Option<Said>,
}

impl ReplyBox {
    pub fn new(target: SessionId, input: TextInput) -> Self {
        Self { target, input, scrolled: 0, sending: None }
    }
}

/// The box as it is drawn.
pub struct ReplyView<'a> {
    pub reply: &'a ReplyBox,
    pub session: &'a Session,
    /// There are other sessions to choose.
    pub others: bool,
}

struct Layout {
    area: Rect,
    message: Rect,
    input: Rect,
}

impl ReplyView<'_> {
    /// The text above the line for the reply, and how it looks.
    fn message(&self) -> (String, Style) {
        if let Some(question) = self.session.question() {
            return (question, Style::default().fg(theme::WAITING));
        }
        match &self.session.last_said {
            Some(said) if said.by_user => (format!("You: {}", said.text), theme::dim()),
            Some(said) => (said.text.clone(), Style::default()),
            None => ("Nothing said yet".to_string(), theme::dim()),
        }
    }

    /// At the bottom, so that the session on screen stays in sight.
    fn layout(&self, content: Rect) -> Option<Layout> {
        let width = content.width.min(100);
        if width < 24 || content.height < 8 {
            return None;
        }
        let inner = width - 4;
        // Around them are the border and the rule between the two.
        let written = write_rows(&self.reply.input, inner as usize).0.len().min(INPUT_ROWS) as u16;
        let written = written.min(content.height - 4);
        let said = wrap(&self.message().0, inner as usize).len() as u16;
        let most = (content.height * 2 / 3).max(8);
        let said = said.min(most.saturating_sub(written + 3)).max(1);
        let height = said + written + 3;
        let area = Rect {
            x: content.x + (content.width - width) / 2,
            y: content.bottom() - height,
            width,
            height,
        };
        let row = |y, height| Rect { x: area.x + 2, y, width: inner, height };
        Some(Layout {
            area,
            message: row(area.y + 1, said),
            input: row(area.y + said + 2, written),
        })
    }

    /// Keys on the bottom border, written as `key:action`.
    fn hints(&self) -> Vec<&'static str> {
        if self.reply.sending.is_some() {
            return vec!["Esc:close"];
        }
        let mut hints = if self.session.question().is_some() {
            vec!["Tab:open to answer"]
        } else {
            vec!["Enter:send", "Tab:open"]
        };
        if self.others {
            hints.push("↑/↓:other session");
        }
        hints.push("Esc:close");
        hints
    }

    /// The key that does the same as the hint that was clicked.
    pub fn click(&self, content: Rect, at: Position) -> Option<KeyCode> {
        let area = self.layout(content)?.area;
        if !area.contains(at) || at.y != area.bottom() - 1 {
            return None;
        }
        // Behind the corner and a space.
        let column = at.x.checked_sub(area.x + 2)? as usize;
        let hints = self.hints();
        match hints[theme::hint_at(hints.iter().copied(), column)?].split(':').next()? {
            "Enter" => Some(KeyCode::Enter),
            "Tab" => Some(KeyCode::Tab),
            "Esc" => Some(KeyCode::Esc),
            "↑/↓" => Some(KeyCode::Down),
            _ => None,
        }
    }

    /// How far up the message can be scrolled.
    pub fn max_scroll(&self, content: Rect) -> usize {
        self.layout(content).map_or(0, |layout| {
            let rows = wrap(&self.message().0, layout.message.width as usize).len();
            rows.saturating_sub(layout.message.height as usize)
        })
    }
}

impl Widget for ReplyView<'_> {
    fn render(self, content: Rect, buf: &mut Buffer) {
        let Some(Layout { area, message, input }) = self.layout(content) else { return };
        Widget::render(Clear, area, buf);
        let status = Span::styled(format!(" {} ", self.session.status_label()), theme::dim());
        let block = dialog_block(&format!("Reply to {}", self.session.nickname), self.hints())
            .title(Line::from(status).right_aligned());
        Widget::render(block, area, buf);

        let (text, style) = self.message();
        let rows = wrap(&text, message.width as usize);
        // The end of an answer is what matters most for a reply.
        let end = rows.len() - self.reply.scrolled.min(rows.len() - 1);
        let end = end.max(message.height as usize).min(rows.len());
        let start = end.saturating_sub(message.height as usize);
        for (y, row) in (message.y..).zip(&rows[start..end]) {
            buf.set_stringn(message.x, y, row, message.width as usize, style);
        }

        let rule = "─".repeat(area.width as usize - 2);
        let border = Style::default().fg(theme::BORDER);
        buf.set_string(area.x + 1, message.bottom(), rule, border);
        if start > 0 || end < rows.len() {
            let more = if start > 0 { " PgUp: earlier " } else { " PgDn: later " };
            buf.set_string(area.x + 2, message.bottom(), more, theme::dim());
        }

        if self.session.question().is_some() {
            let hint = "It waits for a choice, which is made in the session.";
            buf.set_stringn(input.x, input.y, hint, input.width as usize, theme::dim());
            return;
        }
        let (rows, (row, column)) = write_rows(&self.reply.input, input.width as usize);
        let first = (row + 1).saturating_sub(input.height as usize);
        let sending = self.reply.sending.is_some();
        let style = if sending { theme::dim() } else { Style::default() };
        for (y, row) in (input.y..input.bottom()).zip(&rows[first..]) {
            buf.set_stringn(input.x, y, row, input.width as usize, style);
        }
        if !sending {
            let cursor = Rect::new(input.x + column as u16, input.y + (row - first) as u16, 1, 1);
            buf.set_style(cursor, Style::default().add_modifier(Modifier::REVERSED));
        }
    }
}

/// Break text into rows of this width, between words where possible.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line: String = line.replace('\t', "    ").chars().filter(|c| !c.is_control()).collect();
        let mut rest = line.as_str();
        let before = rows.len();
        while rest.width() > width {
            let mut end = 0;
            let mut used = 0;
            let mut space = None;
            for (i, c) in rest.char_indices() {
                used += c.width().unwrap_or(0);
                if c == ' ' {
                    space = Some(i).filter(|&i| !rest[..i].trim().is_empty()).or(space);
                }
                if used > width {
                    break;
                }
                end = i + c.len_utf8();
            }
            // At least one character, or this would never end.
            let end = space.unwrap_or(end).max(rest.chars().next().map_or(1, char::len_utf8));
            rows.push(rest[..end].to_string());
            rest = rest[end..].trim_start_matches(' ');
        }
        if !rest.is_empty() || rows.len() == before {
            rows.push(rest.to_string());
        }
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

/// The rows of the text being written, and the row and column of its cursor.
fn write_rows(input: &TextInput, width: usize) -> (Vec<String>, (usize, usize)) {
    let mut rows = vec![String::new()];
    let mut used = 0;
    let mut cursor = (0, 0);
    // The space is for a cursor at the end.
    for (i, c) in input.text.char_indices().chain([(input.text.len(), ' ')]) {
        let columns = c.width().unwrap_or(0);
        if used + columns > width {
            rows.push(String::new());
            used = 0;
        }
        if i == input.cursor {
            cursor = (rows.len() - 1, used);
        }
        if c == '\n' {
            rows.push(String::new());
            used = 0;
        } else if i < input.text.len() {
            rows.last_mut().expect("there is always a row").push(c);
            used += columns;
        }
    }
    (rows, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::model::AttentionReason;
    use crate::tui::test_helpers::*;

    fn written(text: &str) -> ReplyBox {
        let mut input = TextInput::default();
        input.set(text.into());
        ReplyBox::new(SessionId("s1".into()), input)
    }

    fn draw(reply: &ReplyBox, session: &Session, width: u16, height: u16) -> String {
        render_to_string(ReplyView { reply, session, others: true }, width, height)
    }

    #[test]
    fn shows_the_end_of_the_answer_and_the_reply() {
        let mut session = attention_session("s1", "add-cart", AttentionReason::Completed);
        let lines: Vec<String> = (1..=20).map(|i| format!("Line {i} of the answer")).collect();
        session.last_said = Some(Said::new(false, &lines.join("\n")));
        let mut reply = written("please add a test for an empty cart, and one for a full one too");
        insta::assert_snapshot!(draw(&reply, &session, 60, 16));

        let view = ReplyView { reply: &reply, session: &session, others: true };
        let most = view.max_scroll(Rect::new(0, 0, 60, 16));
        reply.scrolled = most;
        let output = draw(&reply, &session, 60, 16);
        assert!(output.contains(" Line 1 of") && output.contains("PgDn"), "{output}");
    }

    #[test]
    fn a_question_is_answered_in_the_session() {
        let mut session = attention_session("s1", "add-cart", AttentionReason::PermissionPrompt {
            tool_name: "Bash".into(),
            tool_use_id: None,
        });
        session.asks = Some("cargo test".into());
        let output = draw(&written("a draft"), &session, 80, 16);
        assert!(output.contains("Bash: cargo test") && output.contains("Tab open to answer"));
        assert!(!output.contains("a draft"));
    }

    #[test]
    fn fits_any_size_and_text() {
        let mut session = attention_session("s1", "add-cart", AttentionReason::Completed);
        for text in ["", "日本語のとても長い文章です", "a\tb\u{7}c", &"x".repeat(300), "❤️ 👨‍👩‍👧 family"] {
            session.last_said = Some(Said::new(false, text));
            for (width, height) in [(1, 1), (23, 8), (24, 8), (25, 9), (60, 12), (150, 50)] {
                draw(&written(text), &session, width, height);
            }
        }
    }

    #[test]
    fn a_long_reply_stays_inside_a_small_box() {
        let session = attention_session("s1", "add-cart", AttentionReason::Completed);
        let output = draw(&written("1\n2\n3\n4\n5\n6"), &session, 24, 8);
        let last = output.lines().rfind(|l| !l.trim().is_empty()).unwrap();
        assert!(last.contains('╰') && last.contains('╯'), "{output}");
        assert!(output.contains(" 6"), "{output}");
    }

    #[test]
    fn text_is_wrapped_between_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("one two three", 9), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh ij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("  indented word", 10), ["  indented", "word"]);
        assert_eq!(wrap("a\n\nb", 4), ["a", "", "b"]);
        assert_eq!(wrap("", 4), [""]);
        assert_eq!(wrap("日本", 1), ["日", "本"]);
    }

    #[test]
    fn the_cursor_is_where_the_text_goes_on() {
        let at = |text: &str, cursor| {
            write_rows(&TextInput { text: text.into(), cursor }, 4).1
        };
        assert_eq!(at("", 0), (0, 0));
        assert_eq!(at("abc", 3), (0, 3));
        assert_eq!(at("abcd", 4), (1, 0));
        assert_eq!(at("abcdef", 4), (1, 0));
        assert_eq!(at("a\nb", 1), (0, 1));
        assert_eq!(at("a\nb", 2), (1, 0));
    }

    #[test]
    fn hints_can_be_clicked() {
        let session = attention_session("s1", "add-cart", AttentionReason::Completed);
        let reply = written("");
        let view = ReplyView { reply: &reply, session: &session, others: true };
        let output = draw(&reply, &session, 80, 16);
        let (y, line) = output.lines().enumerate().find(|(_, l)| l.contains("Tab open")).unwrap();
        for (hint, key) in [
            ("Enter", KeyCode::Enter), ("Tab", KeyCode::Tab), ("↑", KeyCode::Down), ("Esc", KeyCode::Esc),
        ] {
            let x = line[..line.find(hint).unwrap()].width() as u16;
            assert_eq!(view.click(Rect::new(0, 0, 80, 16), Position::new(x, y as u16)), Some(key));
        }
        assert_eq!(view.click(Rect::new(0, 0, 80, 16), Position::new(5, 0)), None);
    }
}
