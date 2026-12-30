//! Dialog to commit a session's changes, push them and open a pull request.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};
use tokio::task::AbortHandle;

use super::dialogs::TextInput;
use crate::diff::publish::Step;
use crate::session::model::SessionId;

const STEPS: [(Step, &str); 3] = [
    (Step::Commit, "Commit"),
    (Step::Push, "Commit and push"),
    (Step::PullRequest, "Commit, push and open a pull request"),
];
/// Longer first lines get cut off by git tools and GitHub.
const TITLE_LIMIT: usize = 72;

pub enum Progress {
    Editing,
    Working(AbortHandle),
    Done(Result<String, String>),
}

pub struct PublishDialog {
    pub session_id: SessionId,
    pub title: TextInput,
    step: usize,
    /// The session may still be changing files.
    busy: bool,
    pub progress: Progress,
}

impl PublishDialog {
    /// `suggestion` is a first guess at the commit title.
    pub fn new(session_id: SessionId, suggestion: &str, busy: bool) -> Self {
        let first_line = suggestion.lines().next().unwrap_or_default().trim();
        let mut title = TextInput::default();
        title.set(first_line.chars().take(TITLE_LIMIT).collect());
        Self { session_id, title, step: 0, busy, progress: Progress::Editing }
    }

    pub fn step(&self) -> Step {
        STEPS[self.step].0
    }

    pub fn next_step(&mut self) {
        self.step = (self.step + 1) % STEPS.len();
    }

    pub fn previous_step(&mut self) {
        self.step = (self.step + STEPS.len() - 1) % STEPS.len();
    }
}

impl Drop for PublishDialog {
    fn drop(&mut self) {
        // Closing the dialog stops the work.
        if let Progress::Working(handle) = &self.progress {
            handle.abort();
        }
    }
}

impl Widget for &PublishDialog {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let (width, height) = (area.width.min(70), area.height.min(12));
        if width < 20 || height < 5 {
            return;
        }
        let area = Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        };
        let dim = Style::default().fg(Color::DarkGray);
        let hint = match self.progress {
            Progress::Editing => " Enter:go  Up/Down:choose  Esc:cancel ",
            Progress::Working(_) => " Esc:stop ",
            Progress::Done(_) => " Enter:close ",
        };
        let block = Block::default()
            .title(" Publish Changes ")
            .title_bottom(Line::styled(hint, dim))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan));
        let inner = block.inner(area);
        Widget::render(Clear, area, buf);
        Widget::render(block, area, buf);

        let message = match &self.progress {
            Progress::Editing => None,
            Progress::Working(_) => Some(("Working…", Style::default())),
            Progress::Done(Ok(m)) => Some((m.as_str(), Style::default().fg(Color::Green))),
            Progress::Done(Err(m)) => Some((m.as_str(), Style::default().fg(Color::Red))),
        };
        if let Some((message, style)) = message {
            // Output of git can hold control characters.
            let clean: String =
                message.chars().filter(|&c| c == '\n' || !c.is_control()).collect();
            Paragraph::new(clean).style(style).wrap(Wrap { trim: false }).render(inner, buf);
            return;
        }

        let bold = Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD);
        let row = |y: u16| Rect { y: inner.y + y, height: 1, ..inner }.intersection(inner);
        Line::styled(" Title:", bold).render(row(0), buf);
        self.title.render(Rect { x: inner.x + 1, width: inner.width - 2, ..row(1) }, buf);
        for (i, (_, label)) in STEPS.iter().enumerate() {
            let (marker, style) = if i == self.step { ("▸", bold) } else { (" ", Style::default()) };
            Line::styled(format!(" {marker} {label}"), style).render(row(3 + i as u16), buf);
        }
        if self.busy {
            let warning = " The session is still working. Its files may change.";
            Line::styled(warning, Style::default().fg(Color::Yellow)).render(row(7), buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_helpers::buffer_to_string;

    fn draw(dialog: &PublishDialog, width: u16, height: u16) -> String {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        dialog.render(area, &mut buf);
        buffer_to_string(&buf)
    }

    #[test]
    fn draws_choices_and_result() {
        let mut dialog = PublishDialog::new(SessionId("s".into()), "Fix it\nplease", true);
        dialog.previous_step();
        assert_eq!(dialog.step(), Step::PullRequest);
        insta::assert_snapshot!(draw(&dialog, 60, 12));
        dialog.progress = Progress::Done(Err("one\ntwo".into()));
        let text = draw(&dialog, 60, 12);
        assert!(text.contains("one") && text.contains("two"));
        for (w, h) in [(20, 5), (19, 4), (0, 0), (70, 6)] {
            draw(&PublishDialog::new(SessionId("s".into()), "t", true), w, h);
        }
    }
}
