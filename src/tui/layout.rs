use ratatui::layout::{Constraint, Layout, Rect};

/// The parts of the terminal.
#[derive(Debug, Clone, Copy)]
pub struct Areas {
    /// The active session or its changes, on the left.
    pub content: Rect,
    /// The sessions, on the right.
    pub sidebar: Rect,
    /// One line below both.
    pub status: Rect,
}

pub fn split(area: Rect) -> Areas {
    let [top, status] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let [content, sidebar] =
        Layout::horizontal([Constraint::Percentage(70), Constraint::Percentage(30)]).areas(top);
    Areas { content, sidebar, status }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bar_is_below_everything() {
        let areas = split(Rect::new(0, 0, 100, 40));
        assert_eq!(areas.content, Rect::new(0, 0, 70, 39));
        assert_eq!(areas.sidebar, Rect::new(70, 0, 30, 39));
        assert_eq!(areas.status, Rect::new(0, 39, 100, 1));
    }
}
