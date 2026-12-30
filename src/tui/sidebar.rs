use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, Widget};
use unicode_width::UnicodeWidthStr;

use crate::session::model::{AttentionReason, Session, SessionStatus};

// Color palette
const BLUE: Color = Color::Rgb(100, 149, 237); // Cornflower blue
const RED: Color = Color::Rgb(255, 85, 85); // Bright red
const GREEN: Color = Color::Rgb(80, 200, 120); // Emerald green
const DIM: Color = Color::Rgb(100, 100, 100); // Dim gray
const CYAN: Color = Color::Cyan;

/// Sidebar widget showing all sessions with status.
pub struct Sidebar<'a> {
    sessions: &'a [&'a Session],
    active_session_id: Option<&'a str>,
    selected_index: usize,
    has_focus: bool,
    groups: &'a [ProjectGroup],
    button: Option<(&'a str, &'a str)>,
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
    Session(usize),
    Group(usize),
    Button,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Group(usize),
    Session(usize),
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
            button: None,
        }
    }

    /// Show the sessions under headings. They must be in the order of these.
    pub fn groups(mut self, groups: &'a [ProjectGroup]) -> Self {
        self.groups = groups;
        self
    }

    /// Show a button below the sessions, with its key.
    pub fn button(mut self, label: &'a str, key: &'a str) -> Self {
        self.button = Some((label, key));
        self
    }

    /// The area for sessions and the one for the button.
    fn split_rows(&self, area: Rect) -> (Rect, Rect) {
        let inner = Block::default().borders(Borders::ALL).inner(area);
        // Sessions matter more if there is no room for both.
        let height = (self.button.is_some() && inner.height > 3) as u16;
        let list = Rect { height: inner.height - height, ..inner };
        (list, Rect { y: list.bottom(), height, ..inner })
    }

    /// The rows to draw in the list, with the selected session in sight.
    fn visible_rows(&self, list: Rect) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut next = 0;
        for (i, group) in self.groups.iter().enumerate() {
            rows.push(Row::Group(i));
            rows.extend((next..next + group.sessions).map(Row::Session));
            next += group.sessions;
        }
        rows.extend((next..self.sessions.len()).map(Row::Session));
        let height = list.height as usize;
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
            Row::Session(i) => SidebarTarget::Session(i),
        })
    }
}

impl<'a> Widget for Sidebar<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let title = format!(" Sessions ({}) ", self.sessions.len());

        // Count sessions needing attention for border color
        let attention_count = self
            .sessions
            .iter()
            .filter(|s| matches!(s.status, SessionStatus::NeedsAttention { .. }))
            .count();

        let border_color = if attention_count > 0 {
            RED
        } else if self.has_focus {
            CYAN
        } else {
            DIM
        };

        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border_color));

        let (list_area, button_area) = self.split_rows(area);
        Widget::render(block, area, buf);

        let indent = if self.groups.is_empty() { "" } else { " " };
        let items: Vec<ListItem> = self
            .visible_rows(list_area)
            .into_iter()
            .map(|row| {
                let i = match row {
                    Row::Group(i) => return ListItem::new(self.heading(i, list_area.width)),
                    Row::Session(i) => i,
                };
                let session = self.sessions[i];
                let is_active = self
                    .active_session_id
                    .is_some_and(|id| id == session.id.as_str());
                let is_selected = i == self.selected_index;

                let (indicator, session_color) = session_style(&session.status);

                // Background for selected item — bright enough to be clearly visible
                let bg = if is_selected && self.has_focus {
                    Some(Color::Rgb(60, 60, 90))
                } else if is_selected {
                    Some(Color::Rgb(50, 50, 70))
                } else {
                    None
                };

                let name_style = {
                    let mut s = Style::default().fg(session_color);
                    if is_active {
                        s = s.add_modifier(Modifier::BOLD);
                    }
                    if let Some(bg) = bg {
                        s = s.bg(bg);
                    }
                    s
                };

                let indicator_style = {
                    let mut s = Style::default().fg(session_color);
                    if let Some(bg) = bg {
                        s = s.bg(bg);
                    }
                    s
                };

                let label = session.status_label();
                let label_color = match &session.status {
                    SessionStatus::NeedsAttention { reason, .. } => match reason {
                        AttentionReason::ToolError { .. }
                        | AttentionReason::PermissionPrompt { .. } => RED,
                        AttentionReason::Completed => GREEN,
                    },
                    SessionStatus::Running { .. } => BLUE,
                    SessionStatus::Error { .. } => RED,
                    _ => DIM,
                };
                let label_style = {
                    let mut s = Style::default().fg(label_color);
                    if matches!(
                        session.status,
                        SessionStatus::NeedsAttention {
                            reason: AttentionReason::PermissionPrompt { .. }
                                | AttentionReason::ToolError { .. },
                            ..
                        }
                    ) {
                        s = s.add_modifier(Modifier::BOLD);
                    }
                    if let Some(bg) = bg {
                        s = s.bg(bg);
                    }
                    s
                };

                let active_marker = if is_active { "▸" } else { " " };
                let marker_style = {
                    let mut s = Style::default().fg(CYAN);
                    if let Some(bg) = bg {
                        s = s.bg(bg);
                    }
                    s
                };

                let pad_style = {
                    let mut s = Style::default();
                    if let Some(bg) = bg {
                        s = s.bg(bg);
                    }
                    s
                };

                let indicator = format!("{indicator} ");
                let label = format!("[{label}]");
                let rest =
                    indent.width() + active_marker.width() + indicator.width() + 1 + label.width();
                let room = (list_area.width as usize).saturating_sub(rest);
                let line = Line::from(vec![
                    Span::styled(indent, pad_style),
                    Span::styled(active_marker, marker_style),
                    Span::styled(indicator, indicator_style),
                    Span::styled(shorten(&session.nickname, room), name_style),
                    Span::styled(" ", pad_style),
                    Span::styled(label, label_style),
                ]);

                ListItem::new(line)
            })
            .collect();

        Widget::render(List::new(items), list_area, buf);

        if let Some((label, key)) = self.button.filter(|_| !button_area.is_empty()) {
            let style = Style::default().fg(CYAN);
            Widget::render(spread(label, style, key, button_area.width), button_area, buf);
        }
    }
}

impl Sidebar<'_> {
    fn heading(&self, index: usize, width: u16) -> Line<'static> {
        let group = &self.groups[index];
        let color = if group.current { CYAN } else { Color::Gray };
        let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
        spread(&group.name, style, &group.action, width)
    }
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

/// A line with a label on the left and something short on the right. A long
/// label is cut off.
fn spread(label: &str, style: Style, end: &str, width: u16) -> Line<'static> {
    let room = (width as usize).saturating_sub(end.width() + 3);
    let shown = shorten(label, room);
    let gap = " ".repeat(room - shown.width() + 1);
    Line::from(vec![
        Span::raw(" "),
        Span::styled(shown, style),
        Span::raw(gap),
        Span::styled(end.to_string(), Style::default().fg(DIM)),
    ])
}

fn session_style(status: &SessionStatus) -> (&'static str, Color) {
    match status {
        SessionStatus::Starting => ("○", DIM),
        SessionStatus::Running { .. } => ("◐", BLUE),
        SessionStatus::NeedsAttention { reason, .. } => match reason {
            AttentionReason::ToolError { .. } => ("●", RED),
            AttentionReason::PermissionPrompt { .. } => ("●", RED),
            AttentionReason::Completed => ("✓", GREEN),
        },
        SessionStatus::Stopped => ("✓", GREEN),
        SessionStatus::Error { .. } => ("✗", RED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn long_names_leave_room_for_the_status() {
        let s = attention_session("s1", "write-the-checkout-page-again", AttentionReason::PermissionPrompt {
            tool_name: "Bash".into(),
            tool_use_id: None,
        });
        let sessions: Vec<&Session> = vec![&s];
        for width in 20..60 {
            let output = render_to_string(Sidebar::new(&sessions, None, 0, true), width, 5);
            assert!(output.contains("[needs input]"), "{output}");
            assert_eq!(output.contains("write-the-checkout-page-again"), width >= 48, "{output}");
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
            assert!(output.contains("[running]"), "{output}");
        }
    }

    #[test]
    fn headings_with_emoji_fit_any_width() {
        for name in ["❤️", "a❤️b❤️", "👨‍👩‍👧 family"] {
            for width in 8..30 {
                assert_eq!(spread(name, Style::default(), "+ n", width).width(), width as usize - 1);
            }
        }
    }

    #[test]
    fn sidebar_attention_border_is_red() {
        let s = attention_session("s1", "alert", AttentionReason::ToolError {
            tool_name: "Bash".into(),
            error: "fail".into(),
        });
        let sessions: Vec<&Session> = vec![&s];
        let widget = Sidebar::new(&sessions, None, 0, true);
        let area = Rect::new(0, 0, 30, 8);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        widget.render(area, &mut buf);
        // Border top-left corner should be RED
        let corner = buf.cell((0, 0)).unwrap();
        assert_eq!(corner.fg, RED);
    }
}
