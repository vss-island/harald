use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

use super::theme::{self, ACCENT, DIM};
use crate::projects;
use crate::session::model::{AttentionReason, Session, SessionStatus};

/// Sidebar widget showing all sessions with status.
pub struct Sidebar<'a> {
    sessions: &'a [&'a Session],
    active_session_id: Option<&'a str>,
    selected_index: usize,
    has_focus: bool,
    groups: &'a [ProjectGroup],
    aside: Aside<'a>,
    button: Option<(&'a str, &'a str)>,
}

/// The sessions that are set aside, listed below the others.
#[derive(Default)]
pub struct Aside<'a> {
    pub sessions: &'a [&'a Session],
    /// Whether to list them, and not only their heading.
    pub shown: bool,
    /// Drawn at the end of the heading.
    pub action: String,
}

/// The heading of a project, with its sessions below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectGroup {
    pub name: String,
    /// How to start a session there, drawn at the end of the heading.
    pub action: String,
    /// New sessions go here.
    pub current: bool,
    pub sessions: usize,
}

/// Something in the sidebar that can be clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTarget {
    /// Those set aside are counted after the others.
    Session(usize),
    Group(usize),
    /// The heading of the sessions that are set aside.
    Aside,
    Button,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Group(usize),
    Aside,
    Session(usize),
    /// What was last said in a session, below it.
    Preview(usize),
}

impl<'a> Sidebar<'a> {
    pub fn new(
        sessions: &'a [&'a Session],
        active_session_id: Option<&'a str>,
        selected_index: usize,
        has_focus: bool,
    ) -> Self {
        Self {
            sessions,
            active_session_id,
            selected_index,
            has_focus,
            groups: &[],
            aside: Aside::default(),
            button: None,
        }
    }

    /// Show the sessions under headings. They must be in the order of these.
    pub fn groups(mut self, groups: &'a [ProjectGroup]) -> Self {
        self.groups = groups;
        self
    }

    pub fn aside(mut self, aside: Aside<'a>) -> Self {
        self.aside = aside;
        self
    }

    fn session(&self, index: usize) -> &'a Session {
        match index.checked_sub(self.sessions.len()) {
            Some(index) => self.aside.sessions[index],
            None => self.sessions[index],
        }
    }

    /// Show a button below the sessions, with its key.
    pub fn button(mut self, label: &'a str, key: &'a str) -> Self {
        self.button = Some((label, key));
        self
    }

    /// The area for sessions and the one for the button.
    fn split_rows(&self, area: Rect) -> (Rect, Rect) {
        let inner = theme::block(false).inner(area);
        // Sessions matter more if there is no room for both.
        let height = (self.button.is_some() && inner.height > 3) as u16;
        let list = Rect { height: inner.height - height, ..inner };
        (list, Rect { y: list.bottom(), height, ..inner })
    }

    /// The rows to draw in the list, with the selected session in sight.
    fn visible_rows(&self, list: Rect) -> Vec<Row> {
        let session = |i: usize| {
            let preview = self.sessions[i].preview().map(|_| Row::Preview(i));
            [Some(Row::Session(i)), preview].into_iter().flatten()
        };
        let mut rows = Vec::new();
        let mut next = 0;
        for (i, group) in self.groups.iter().enumerate() {
            rows.push(Row::Group(i));
            rows.extend((next..next + group.sessions).flat_map(session));
            next += group.sessions;
        }
        rows.extend((next..self.sessions.len()).flat_map(session));
        let open = self.sessions.len();
        if !self.aside.sessions.is_empty() {
            rows.push(Row::Aside);
            if self.aside.shown {
                rows.extend((open..open + self.aside.sessions.len()).map(Row::Session));
            }
        }
        let height = list.height as usize;
        if rows.len() > height {
            // All sessions matter more than what they said.
            rows.retain(|row| !matches!(row, Row::Preview(_)));
        }
        let selected = rows.iter().position(|r| *r == Row::Session(self.selected_index));
        // Projects without sessions come last. Show them if there is room.
        let first = selected.map_or(0, |i| (i + 1).saturating_sub(height));
        rows.into_iter().skip(first).take(height).collect()
    }

    /// What is at a position on the screen.
    pub fn target_at(&self, area: Rect, at: Position) -> Option<SidebarTarget> {
        let (list, button) = self.split_rows(area);
        if button.contains(at) {
            return Some(SidebarTarget::Button);
        }
        if !list.contains(at) {
            return None;
        }
        self.visible_rows(list).get((at.y - list.y) as usize).map(|row| match *row {
            Row::Group(i) => SidebarTarget::Group(i),
            Row::Session(i) | Row::Preview(i) => SidebarTarget::Session(i),
            Row::Aside => SidebarTarget::Aside,
        })
    }
}

impl<'a> Widget for Sidebar<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let title = Line::from(vec![
            " ".into(),
            theme::title("Sessions"),
            Span::styled(format!(" ({}) ", self.sessions.len()), theme::dim()),
        ]);
        let mut block = theme::block(self.has_focus).title(title);
        // How many sessions can't go on by themselves, as the most urgent looks.
        let waiting = || {
            // An error in a session that was set aside is no news.
            let asking = self.aside.sessions.iter().filter(|s| asks(s));
            self.sessions
                .iter()
                .chain(asking)
                .map(|s| Look::of(&s.status))
                .filter(|look| look.urgency > 0)
        };
        if let Some(look) = waiting().max_by_key(|look| look.urgency) {
            let count = format!(" {} {} ", look.symbol, waiting().count());
            let style = Style::default().fg(look.color).add_modifier(Modifier::BOLD);
            block = block.title(Line::styled(count, style).right_aligned());
        }

        let (list_area, button_area) = self.split_rows(area);
        Widget::render(block, area, buf);

        for (y, row) in (list_area.y..list_area.bottom()).zip(self.visible_rows(list_area)) {
            let area = Rect { y, height: 1, ..list_area };
            match row {
                Row::Group(i) => Widget::render(self.heading(i, area.width), area, buf),
                Row::Aside => {
                    let label = format!("Set aside ({})", self.aside.sessions.len());
                    let line = spread(&label, theme::dim(), '─', &self.aside.action, area.width);
                    Widget::render(line, area, buf);
                }
                Row::Session(i) => self.render_session(i, area, buf),
                Row::Preview(i) => self.render_preview(i, area, buf),
            }
        }

        if let Some((label, key)) = self.button.filter(|_| !button_area.is_empty()) {
            let style = Style::default().fg(ACCENT);
            Widget::render(spread(label, style, ' ', key, button_area.width), button_area, buf);
        }
    }
}

impl Sidebar<'_> {
    fn heading(&self, index: usize, width: u16) -> Line<'static> {
        let group = &self.groups[index];
        let color = if group.current { ACCENT } else { Color::Reset };
        let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
        spread(&group.name, style, '─', &group.action, width)
    }

    /// A session with its status at the end of the row.
    fn render_session(&self, index: usize, area: Rect, buf: &mut Buffer) {
        let session = self.session(index);
        let is_active = self.active_session_id == Some(session.id.as_str());
        let look = Look::of(&session.status);
        let color = Style::default().fg(look.color);

        let mut name = Style::default();
        let mut label = color;
        if look.urgency > 0 {
            label = label.add_modifier(Modifier::BOLD);
        }
        if is_active {
            name = name.add_modifier(Modifier::BOLD);
        }

        let marker = if is_active { theme::MARKER } else { " " };
        let mut status = session.status_label().to_string();
        if session.set_aside.is_some() && !asks(session) {
            // It is not below its project, so name that instead.
            status = shorten(&projects::folder_name(&session.working_dir), area.width as usize / 2);
            label = theme::dim();
            name = name.fg(DIM);
        }
        // Marker, symbol, and a space after the symbol, name and status.
        let room = (area.width as usize).saturating_sub(5 + status.width());
        let shown = shorten(&session.nickname, room);
        let gap = " ".repeat(room.saturating_sub(shown.width()) + 1);
        let line = Line::from(vec![
            Span::styled(marker, Style::default().fg(ACCENT)),
            Span::styled(format!("{} ", look.symbol), color),
            Span::styled(shown, name),
            Span::raw(gap),
            Span::styled(status, label),
        ]);
        Widget::render(line, area, buf);
        self.mark_selected(index, area, buf);
    }

    /// What was last said in a session, or what it asks.
    fn render_preview(&self, index: usize, area: Rect, buf: &mut Buffer) {
        let session = self.sessions[index];
        let marker = if self.active_session_id == Some(session.id.as_str()) { theme::MARKER } else { " " };
        let text = session.preview().unwrap_or_default();
        let line = Line::from(vec![
            Span::styled(marker, Style::default().fg(ACCENT)),
            Span::raw("  "),
            // Below the name, and a space at the end.
            Span::styled(shorten(&text, (area.width as usize).saturating_sub(4)), theme::dim()),
        ]);
        Widget::render(line, area, buf);
        self.mark_selected(index, area, buf);
    }

    fn mark_selected(&self, index: usize, area: Rect, buf: &mut Buffer) {
        if index == self.selected_index {
            let background = if self.has_focus { theme::SELECTED } else { theme::BAR };
            theme::select(area, background, buf);
        }
    }
}

/// Whether the session waits for an answer.
fn asks(session: &Session) -> bool {
    let SessionStatus::NeedsAttention { reason, .. } = &session.status else { return false };
    matches!(reason, AttentionReason::PermissionPrompt { .. })
}

/// The text without control characters, which folder names may hold, and cut off
/// to be at most `room` columns wide.
fn shorten(text: &str, room: usize) -> String {
    let mut visible = text.chars().filter(|c| !c.is_control());
    // No more than can matter, because this runs on every redraw. An emoji can
    // take several characters per column.
    let mut text: String = visible.by_ref().take(8 * (room + 1)).collect();
    if text.width() <= room && visible.next().is_none() {
        return text;
    }
    // Measured as a whole: some characters change the width of others.
    while text.width() + 1 > room {
        if text.pop().is_none() {
            return text;
        }
    }
    text + "…"
}

/// A line with a label on the left and something short on the right, with `fill`
/// between them. A long label is cut off.
fn spread(label: &str, style: Style, fill: char, end: &str, width: u16) -> Line<'static> {
    let room = (width as usize).saturating_sub(end.width() + 3);
    let shown = shorten(label, room);
    let gap = match room - shown.width() {
        0 => " ".to_string(),
        n => format!(" {} ", fill.to_string().repeat(n - 1)),
    };
    Line::from(vec![
        Span::raw(" "),
        Span::styled(shown, style),
        Span::styled(gap, Style::default().fg(theme::BORDER)),
        Span::styled(end.to_string(), Style::default().fg(DIM)),
    ])
}

/// How a status is shown. The symbols differ, so that it can be told without
/// seeing colors.
struct Look {
    symbol: &'static str,
    color: Color,
    urgency: u8,
}

impl Look {
    fn of(status: &SessionStatus) -> Self {
        let (symbol, color, urgency) = match status {
            SessionStatus::Starting => ("○", DIM, 0),
            SessionStatus::Running { .. } => ("◐", theme::RUNNING, 0),
            SessionStatus::NeedsAttention { reason, .. } => match reason {
                AttentionReason::ToolError { .. } => ("✗", theme::ERROR, 2),
                AttentionReason::PermissionPrompt { .. } => ("●", theme::WAITING, 1),
                AttentionReason::Completed => ("✓", theme::DONE, 0),
            },
            SessionStatus::Stopped => ("■", DIM, 0),
            SessionStatus::Error { .. } => ("✗", theme::ERROR, 2),
        };
        Self { symbol, color, urgency }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::model::Said;
    use crate::tui::test_helpers::*;

    #[test]
    fn sidebar_empty() {
        let sessions: Vec<&Session> = vec![];
        let widget = Sidebar::new(&sessions, None, 0, true);
        let output = render_to_string(widget, 30, 10);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn sidebar_single_starting() {
        let s = make_test_session("s1", "my-session", SessionStatus::Starting);
        let sessions: Vec<&Session> = vec![&s];
        let widget = Sidebar::new(&sessions, Some("s1"), 0, true);
        let output = render_to_string(widget, 30, 10);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn sidebar_multiple_statuses() {
        let s1 = make_test_session("s1", "starting", SessionStatus::Starting);
        let s2 = running_session("s2", "running");
        let s3 = attention_session("s3", "needs-input", AttentionReason::PermissionPrompt {
            tool_name: "Edit".into(),
            tool_use_id: None,
        });
        let s4 = make_test_session("s4", "stopped", SessionStatus::Stopped);
        let s5 = make_test_session("s5", "errored", SessionStatus::Error {
            message: "crash".into(),
        });
        let sessions: Vec<&Session> = vec![&s1, &s2, &s3, &s4, &s5];
        // s2 selected (index 1), s3 active
        let widget = Sidebar::new(&sessions, Some("s3"), 1, true);
        let output = render_to_string(widget, 30, 12);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn sidebar_unfocused() {
        let s1 = running_session("s1", "session-a");
        let s2 = running_session("s2", "session-b");
        let sessions: Vec<&Session> = vec![&s1, &s2];
        let widget = Sidebar::new(&sessions, Some("s1"), 0, false);
        let output = render_to_string(widget, 30, 10);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn projects_and_sessions_can_be_clicked() {
        let sessions: Vec<Session> =
            (0..5).map(|i| running_session(&format!("s{i}"), &format!("session-{i}"))).collect();
        let sessions: Vec<&Session> = sessions.iter().collect();
        let group = |name: &str, action: &str, sessions| ProjectGroup {
            name: name.into(),
            action: action.into(),
            current: action.ends_with('n'),
            sessions,
        };
        let groups = [
            group("website", "+", 3),
            group("a-project-with-a-very-long-name", "+ worktree n", 2),
            group("日本語のとても長いフォルダの名前です", "+", 0),
        ];
        let widget = |selected| {
            Sidebar::new(&sessions, None, selected, true).groups(&groups).button("Other…", "N")
        };
        insta::assert_snapshot!(render_to_string(widget(0), 30, 12));

        let click = |selected, height, y| {
            widget(selected).target_at(Rect::new(0, 0, 30, height), Position::new(5, y))
        };
        assert_eq!(click(0, 12, 0), None);
        assert_eq!(click(0, 12, 1), Some(SidebarTarget::Group(0)));
        assert_eq!(click(0, 12, 4), Some(SidebarTarget::Session(2)));
        assert_eq!(click(0, 12, 5), Some(SidebarTarget::Group(1)));
        assert_eq!(click(0, 12, 6), Some(SidebarTarget::Session(3)));
        assert_eq!(click(0, 12, 8), Some(SidebarTarget::Group(2)));
        assert_eq!(click(0, 12, 9), None);
        assert_eq!(click(0, 12, 10), Some(SidebarTarget::Button));
        assert_eq!(click(0, 12, 11), None);
        // Scrolled so that the last session is in sight.
        assert_eq!(click(4, 7, 4), Some(SidebarTarget::Session(4)));
        assert_eq!(click(4, 7, 2), Some(SidebarTarget::Group(1)));
    }

    #[test]
    fn the_last_message_is_below_the_name_if_there_is_room() {
        let mut first = attention_session("s1", "add-cart", AttentionReason::Completed);
        first.last_said = Some(Said::new(false, "I added the **cart** page and its tests"));
        let mut second = running_session("s2", "fix-login");
        second.last_said = Some(Said::new(true, "fix it"));
        let third = running_session("s3", "quiet");
        let sessions = [&first, &second, &third];
        let widget = |selected| Sidebar::new(&sessions, Some("s1"), selected, true);
        insta::assert_snapshot!(render_to_string(widget(1), 30, 7));

        let click = |y| widget(0).target_at(Rect::new(0, 0, 30, 7), Position::new(5, y));
        assert_eq!(click(2), Some(SidebarTarget::Session(0)));
        assert_eq!(click(3), Some(SidebarTarget::Session(1)));
        assert_eq!(click(5), Some(SidebarTarget::Session(2)));
        // One row less, and every session still shows.
        let output = render_to_string(widget(0), 30, 6);
        assert!(output.contains("quiet") && !output.contains("cart page"), "{output}");
    }

    #[test]
    fn long_names_leave_room_for_the_status() {
        let s = attention_session("s1", "write-the-checkout-page-again", AttentionReason::PermissionPrompt {
            tool_name: "Bash".into(),
            tool_use_id: None,
        });
        let sessions: Vec<&Session> = vec![&s];
        for width in 20..60 {
            let output = render_to_string(Sidebar::new(&sessions, None, 0, true), width, 5);
            assert!(output.contains(" needs input"), "{output}");
            assert_eq!(output.contains("write-the-checkout-page-again"), width >= 47, "{output}");
        }
    }

    #[test]
    fn very_long_names_are_cut_off() {
        assert_eq!(shorten(&"a".repeat(1_000_000), 5), "aaaa…");
        assert_eq!(shorten("short", 5), "short");
        // Drawn with fewer columns than it has letters, without hiding the status.
        let s = running_session("s1", &"\u{644}\u{627}".repeat(20));
        let sessions: Vec<&Session> = vec![&s];
        for width in 20..70 {
            let output = render_to_string(Sidebar::new(&sessions, None, 0, true), width, 5);
            assert!(output.contains(" running"), "{output}");
        }
    }

    #[test]
    fn headings_with_emoji_fit_any_width() {
        for name in ["❤️", "a❤️b❤️", "👨‍👩‍👧 family"] {
            for width in 8..30 {
                assert_eq!(spread(name, Style::default(), '─', "+ n", width).width(), width as usize - 1);
            }
        }
    }

    #[test]
    fn the_most_urgent_status_is_in_the_title() {
        let done = attention_session("s1", "fine", AttentionReason::Completed);
        let running = running_session("s2", "busy");
        let failed = attention_session("s3", "alert", AttentionReason::ToolError {
            tool_name: "Bash".into(),
            error: "fail".into(),
        });
        let asking = attention_session("s4", "ask", AttentionReason::PermissionPrompt {
            tool_name: "Bash".into(),
            tool_use_id: None,
        });
        let title = |sessions: &[&Session]| {
            let output = render_to_string(Sidebar::new(sessions, None, 0, true), 30, 8);
            output.lines().next().unwrap().to_string()
        };
        assert!(title(&[&done, &running]).ends_with("──╮"));
        assert!(title(&[&done, &asking]).ends_with(" ● 1 ╮"));
        assert!(title(&[&asking, &failed]).ends_with(" ✗ 2 ╮"));
    }

    #[test]
    fn sessions_set_aside_are_listed_below_the_others() {
        let open = running_session("s1", "busy");
        let mut done = attention_session("s2", "fix-login", AttentionReason::Completed);
        let mut asking = attention_session("s3", "add-cart", AttentionReason::PermissionPrompt {
            tool_name: "Bash".into(),
            tool_use_id: None,
        });
        (done.set_aside, asking.set_aside) = (Some(2), Some(1));
        done.working_dir = "/code/website".into();
        let (open, aside) = ([&open], [&done, &asking]);
        let groups = [ProjectGroup {
            name: "shop".into(),
            action: "+".into(),
            current: true,
            sessions: 1,
        }];
        let widget = |shown| {
            let aside = Aside { sessions: &aside, shown, action: "show S".into() };
            Sidebar::new(&open, None, 0, true).groups(&groups).aside(aside)
        };
        let area = Rect::new(0, 0, 30, 8);
        let target = |shown, y| widget(shown).target_at(area, Position::new(5, y));
        assert_eq!(target(false, 3), Some(SidebarTarget::Aside));
        assert_eq!(target(false, 4), None);
        assert_eq!(target(true, 4), Some(SidebarTarget::Session(1)));
        let shown = [false, true].map(|shown| render_to_string(widget(shown), 30, 8));
        insta::assert_snapshot!(shown.join("\n"));
    }

    #[test]
    fn the_whole_row_of_the_selected_session_is_marked() {
        let s = running_session("s1", "a");
        let area = Rect::new(0, 0, 30, 5);
        let mut buf = Buffer::empty(area);
        Sidebar::new(&[&s], None, 0, true).render(area, &mut buf);
        assert!((1..29).all(|x| buf[(x, 1)].bg == theme::SELECTED));
    }
}
