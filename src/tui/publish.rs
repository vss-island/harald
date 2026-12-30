//! Dialog to commit a session's changes, push them and open a pull request.

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap};
use tokio::task::AbortHandle;

use super::dialogs::TextInput;
use crate::diff::publish::{stopped, Log, Plan, Step};
use crate::session::model::SessionId;

const STEPS: [(Step, &str); 3] = [
    (Step::Commit, "Commit"),
    (Step::Push, "Commit and push"),
    (Step::PullRequest, "Commit, push and open a pull request"),
];
/// Longer first lines get cut off by git tools and GitHub.
const TITLE_LIMIT: usize = 72;
/// The row inside the border that has the first step.
const STEPS_ROW: u16 = 3;

pub enum Progress {
    Editing,
    /// Finding out what will be published.
    Checking(AbortHandle),
    /// Waiting for the user to agree with the plan.
    Confirming(Plan),
    Working(AbortHandle, Log),
    Done(Result<String, String>),
}

pub struct PublishDialog {
    pub session_id: SessionId,
    pub title: TextInput,
    step: usize,
    /// The session may still be changing files.
    busy: bool,
    pub progress: Progress,
    /// Numbers the background work, so that late results can be ignored.
    pub run: u64,
}

impl PublishDialog {
    /// `suggestion` is a first guess at the commit title.
    pub fn new(session_id: SessionId, suggestion: &str, busy: bool) -> Self {
        let first_line = suggestion.lines().next().unwrap_or_default().trim();
        let mut title = TextInput::default();
        title.set(first_line.chars().take(TITLE_LIMIT).collect());
        Self { session_id, title, step: 0, busy, progress: Progress::Editing, run: 0 }
    }

    pub fn step(&self) -> Step {
        STEPS[self.step].0
    }

    pub fn next_step(&mut self) {
        self.step = (self.step + 1) % STEPS.len();
    }

    /// Stop the work and show how far it came.
    pub fn stop(&mut self) {
        let Progress::Working(handle, log) = &self.progress else { return };
        handle.abort();
        self.progress = Progress::Done(Err(stopped(log)));
    }

    pub fn previous_step(&mut self) {
        self.step = (self.step + STEPS.len() - 1) % STEPS.len();
    }
}

impl Drop for PublishDialog {
    fn drop(&mut self) {
        // Closing the dialog stops the work.
        if let Progress::Checking(handle) | Progress::Working(handle, _) = &self.progress {
            handle.abort();
        }
    }
}

impl PublishDialog {
    /// Where the dialog is drawn, if there is room for it.
    fn dialog_area(&self, area: Rect) -> Option<Rect> {
        // The plan can be long, and the user should see as much as fits.
        let most = if let Progress::Confirming(_) = self.progress { area.height } else { 12 };
        let (width, height) = (area.width.min(70), area.height.min(most));
        (width >= 20 && height >= 5).then(|| Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        })
    }

    fn hint(&self) -> &'static str {
        match self.progress {
            Progress::Editing => " Enter:continue  Up/Down:choose  Esc:cancel ",
            Progress::Checking(_) => " Esc:cancel ",
            Progress::Confirming(_) => " Enter:go ahead  Esc:cancel ",
            Progress::Working(..) => " Esc:stop ",
            Progress::Done(_) => " Enter:close ",
        }
    }

    /// Choose the step that was clicked, or return the key that does the same
    /// as the hint that was clicked.
    pub fn click(&mut self, area: Rect, at: Position) -> Option<KeyCode> {
        let area = self.dialog_area(area)?;
        if !area.contains(at) {
            return None;
        }
        if at.y == area.bottom() - 1 {
            let column = at.x.checked_sub(area.x + 1)? as usize;
            let mut start = 1;
            for part in self.hint().trim().split("  ") {
                if (start..start + part.len()).contains(&column) {
                    return match part.split(':').next()? {
                        "Enter" => Some(KeyCode::Enter),
                        "Esc" => Some(KeyCode::Esc),
                        _ => None,
                    };
                }
                start += part.len() + 2;
            }
        } else if let (Progress::Editing, Some(step)) =
            (&self.progress, at.y.checked_sub(area.y + 1 + STEPS_ROW))
        {
            if (step as usize) < STEPS.len() {
                self.step = step as usize;
            }
        }
        None
    }
}

impl Widget for &PublishDialog {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let Some(area) = self.dialog_area(area) else { return };
        let dim = Style::default().fg(Color::DarkGray);
        let hint = self.hint();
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
            Progress::Confirming(plan) => return render_plan(plan, inner, buf),
            Progress::Checking(_) => Some(("Checking…", Style::default())),
            Progress::Working(..) => Some(("Working…", Style::default())),
            Progress::Done(Ok(m)) => Some((m.as_str(), Style::default().fg(Color::Green))),
            Progress::Done(Err(m)) => Some((m.as_str(), Style::default().fg(Color::Red))),
        };
        if let Some((message, style)) = message {
            Paragraph::new(clean(message)).style(style).wrap(Wrap { trim: false }).render(inner, buf);
            return;
        }

        let bold = Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD);
        let row = |y: u16| Rect { y: inner.y + y, height: 1, ..inner }.intersection(inner);
        Line::styled(" Title:", bold).render(row(0), buf);
        self.title.render(Rect { x: inner.x + 1, width: inner.width - 2, ..row(1) }, buf);
        for (i, (_, label)) in STEPS.iter().enumerate() {
            let (marker, style) = if i == self.step { ("▸", bold) } else { (" ", Style::default()) };
            Line::styled(format!(" {marker} {label}"), style).render(row(STEPS_ROW + i as u16), buf);
        }
        if self.busy {
            let warning = " The session is still working. Its files may change.";
            Line::styled(warning, Style::default().fg(Color::Yellow)).render(row(7), buf);
        }
    }
}

/// Drop control characters, which file names and the output of git can hold.
fn clean(text: &str) -> String {
    text.chars().filter(|&c| c == '\n' || !c.is_control()).collect()
}

fn render_plan(plan: &Plan, area: Rect, buf: &mut Buffer) {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let warning = Style::default().fg(Color::Yellow);
    let plain = Style::default();
    let mut top = Vec::new();
    if let Some(target) = &plan.target {
        top.push((format!("Goes to {target}"), warning));
        if plan.step == Step::PullRequest {
            top.push(("The title is visible to everyone who can see that.".into(), warning));
        }
    }
    top.push((format!("Title: {}", plan.title), bold));
    if plan.skipped > 0 {
        let text = format!("Leaves out {} new files or folders git cannot add", plan.skipped);
        top.push((text, warning));
    }
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut lists = Vec::new();
    if !plan.earlier_commits.is_empty() {
        let heading = format!("Also pushes {}:", count(plan.earlier_commits.len(), "earlier commit"));
        lists.push((heading, &plan.earlier_commits));
    }
    let heading = match plan.files.len() {
        0 => "Nothing new to commit".to_string(),
        n => format!("Commits {}:", count(n, "file")),
    };
    lists.push((heading, &plan.files));

    // Share the rows that are left between the lists.
    let mut rows = top;
    let mut left = (area.height as usize).saturating_sub(rows.len());
    let list_count = lists.len();
    for (i, (heading, items)) in lists.into_iter().enumerate() {
        rows.push((heading, bold));
        let share = (left / (list_count - i)).saturating_sub(1);
        let shown = if items.len() <= share { items.len() } else { share.saturating_sub(1) };
        rows.extend(items[..shown].iter().map(|item| (format!("  {item}"), plain)));
        let mut used = 1 + shown;
        if shown < items.len() {
            rows.push((format!("  …and {} more", items.len() - shown), warning));
            used += 1;
        }
        left = left.saturating_sub(used);
    }
    for (y, (text, style)) in (area.y..area.bottom()).zip(rows) {
        let room = area.width.saturating_sub(2) as usize;
        buf.set_stringn(area.x + 1, y, clean(&text), room, style);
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

    #[test]
    fn long_plans_say_what_is_missing() {
        let mut plan = Plan::example();
        plan.files = (0..20).map(|i| format!("A file{i}")).collect();
        plan.earlier_commits = vec!["private work".into()];
        let mut dialog = PublishDialog::new(SessionId("s".into()), "t", false);
        dialog.progress = Progress::Confirming(plan);
        insta::assert_snapshot!(draw(&dialog, 60, 16));
        for (w, h) in [(20, 5), (60, 6), (60, 40)] {
            draw(&dialog, w, h);
        }
    }

    #[test]
    fn steps_and_hints_can_be_clicked() {
        let mut dialog = PublishDialog::new(SessionId("s".into()), "t", false);
        let area = Rect::new(0, 0, 60, 12);
        let text = draw(&dialog, 60, 12);
        let mut click = |wanted: &str| {
            let (y, line) = text.lines().enumerate().find(|(_, l)| l.contains(wanted)).unwrap();
            let x = line[..line.find(wanted).unwrap()].chars().count();
            let key = dialog.click(area, Position::new(x as u16, y as u16));
            (key, dialog.step())
        };
        assert_eq!(click("Commit, push"), (None, Step::PullRequest));
        assert_eq!(click("Commit and push"), (None, Step::Push));
        assert_eq!(click("Title:"), (None, Step::Push));
        assert_eq!(click("Enter:"), (Some(KeyCode::Enter), Step::Push));
        assert_eq!(click("Up/Down"), (None, Step::Push));
        assert_eq!(click("cancel"), (Some(KeyCode::Esc), Step::Push));
    }
}
