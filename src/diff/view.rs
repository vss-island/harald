//! State and drawing of the diff view.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, Widget};

use super::load::{LoadedDiff, Scope};
use super::parse::{Diff, DiffLine, FileStatus, LineKind};
use crate::session::model::SessionId;

/// Width of one line number column.
const NUMBER_WIDTH: usize = 5;

/// Where the cursor goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Lines(isize),
    Pages(isize),
    NextFile,
    PreviousFile,
    Start,
    End,
}

/// The changes of one session.
pub struct DiffView {
    pub session_id: SessionId,
    session_name: String,
    scope: Scope,
    content: Content,
    /// Numbers each load, so that an old result cannot replace a newer one.
    request: u64,
    loading: bool,
    /// The files changed while a load was running.
    stale: bool,
    cursor: usize,
    top: usize,
    height: usize,
}

enum Content {
    /// Nothing has been loaded yet for this scope.
    Empty,
    Loaded(LoadedDiff),
    Failed(String),
}

impl DiffView {
    pub fn new(session_id: SessionId, session_name: String) -> Self {
        Self {
            session_id,
            session_name,
            scope: Scope::Uncommitted,
            content: Content::Empty,
            request: 0,
            loading: false,
            stale: false,
            cursor: 0,
            top: 0,
            height: 1,
        }
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// Switch between uncommitted changes and the whole branch.
    pub fn toggle_scope(&mut self) {
        self.scope = self.scope.toggled();
        self.content = Content::Empty;
        self.cursor = 0;
        self.top = 0;
        // Whatever is loading is for the other scope.
        self.loading = false;
    }

    /// Ask for a load. Returns its number, or `None` if one is running, in
    /// which case another is due when it finishes.
    pub fn begin_load(&mut self) -> Option<u64> {
        if self.loading {
            self.stale = true;
            return None;
        }
        self.request += 1;
        self.loading = true;
        self.stale = false;
        Some(self.request)
    }

    /// Take in a result. Returns whether another load is due.
    pub fn finish_load(&mut self, request: u64, result: Result<LoadedDiff, String>) -> bool {
        if request != self.request {
            return false;
        }
        self.loading = false;
        match result {
            Ok(loaded) => {
                let place = self.place();
                self.content = Content::Loaded(loaded);
                self.restore(place);
            }
            Err(message) => self.content = Content::Failed(message),
        }
        std::mem::take(&mut self.stale)
    }

    fn diff(&self) -> Option<&Diff> {
        match &self.content {
            Content::Loaded(loaded) => Some(&loaded.diff),
            _ => None,
        }
    }

    /// The file under the cursor, and the lines from its heading to the cursor.
    fn place(&self) -> Option<(String, usize)> {
        let file = self.diff()?.files.iter().rev().find(|f| f.start <= self.cursor)?;
        Some((file.path.clone(), self.cursor - file.start))
    }

    /// Stay with the same file after a reload, since files above it may have
    /// grown or shrunk.
    fn restore(&mut self, place: Option<(String, usize)>) {
        let above = self.cursor - self.top;
        if let (Some((path, offset)), Some(diff)) = (place, self.diff()) {
            if let Some(i) = diff.files.iter().position(|f| f.path == path) {
                let end = diff.files.get(i + 1).map_or(diff.lines.len(), |f| f.start);
                self.cursor = (diff.files[i].start + offset).min(end.saturating_sub(1));
            }
        }
        self.top = self.cursor.saturating_sub(above);
        self.clamp();
    }

    pub fn move_cursor(&mut self, step: Move) {
        let Some(diff) = self.diff() else { return };
        let page = self.height.saturating_sub(2).max(1) as isize;
        self.cursor = match step {
            Move::Lines(n) => self.cursor.saturating_add_signed(n),
            Move::Pages(n) => self.cursor.saturating_add_signed(n * page),
            Move::NextFile => diff
                .files
                .iter()
                .map(|f| f.start)
                .find(|&s| s > self.cursor)
                .unwrap_or(self.cursor),
            Move::PreviousFile => {
                diff.files.iter().rev().map(|f| f.start).find(|&s| s < self.cursor).unwrap_or(0)
            }
            Move::Start => 0,
            Move::End => usize::MAX,
        };
        self.clamp();
        // Put a file you jump to at the top, so that its changes show.
        if matches!(step, Move::NextFile | Move::PreviousFile) {
            self.top = self.cursor;
            self.clamp();
        }
    }

    /// Keep the cursor on a line, and the line on the screen.
    fn clamp(&mut self) {
        let count = self.diff().map_or(0, |d| d.lines.len());
        self.cursor = self.cursor.min(count.saturating_sub(1));
        self.top = self
            .top
            .min(count.saturating_sub(self.height))
            .min(self.cursor)
            .max((self.cursor + 1).saturating_sub(self.height));
    }

    fn title(&self) -> String {
        let mut title = format!(" {} — ", self.session_name);
        match (&self.content, self.scope) {
            (Content::Loaded(l), Scope::Uncommitted) if l.base == "last commit" => {
                title.push_str("uncommitted changes");
            }
            (Content::Loaded(l), Scope::Uncommitted) => title.push_str(&l.base),
            (Content::Loaded(l), Scope::Branch) => {
                title.push_str(&format!("changes since {}", l.base));
            }
            (_, Scope::Uncommitted) => title.push_str("uncommitted changes"),
            (_, Scope::Branch) => title.push_str("branch changes"),
        }
        if let Some(diff) = self.diff().filter(|d| !d.files.is_empty()) {
            let files = diff.files.len();
            title.push_str(&format!(
                " — {} file{} +{} -{}",
                files,
                if files == 1 { "" } else { "s" },
                diff.added(),
                diff.removed()
            ));
            if diff.truncated {
                title.push_str(" (too large, cut off)");
            }
        }
        if let Content::Loaded(LoadedDiff { skipped: 1.., .. }) = &self.content {
            title.push_str(" (some new files or folders not shown)");
        }
        title.push(' ');
        title
    }

    /// Tell the view how much room it has.
    pub fn set_height(&mut self, height: u16) {
        let height = (height as usize).max(1);
        if self.height != height {
            self.height = height;
            self.clamp();
        }
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        let block = Block::default()
            .title(self.title())
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray));
        let inner = block.inner(area);
        Widget::render(block, area, buf);

        let message = match &self.content {
            Content::Empty => Some("Loading changes…"),
            Content::Failed(message) => Some(message.as_str()),
            Content::Loaded(l) if l.diff.lines.is_empty() => Some("No changes"),
            Content::Loaded(_) => None,
        };
        if let Some(message) = message {
            for (y, line) in (inner.y..inner.bottom()).zip(message.lines()) {
                let style = Style::default().fg(Color::DarkGray);
                buf.set_stringn(inner.x, y, line, inner.width as usize, style);
            }
            return;
        }
        let Some(diff) = self.diff() else { return };
        let visible = diff.lines.iter().enumerate().skip(self.top);
        for (y, (i, line)) in (inner.y..inner.bottom()).zip(visible) {
            let row = Rect { y, height: 1, ..inner };
            render_line(diff, line, row, buf);
            if i == self.cursor {
                buf.set_style(row, Style::default().bg(Color::Indexed(238)));
            }
        }
    }
}

fn render_line(diff: &Diff, line: &DiffLine, row: Rect, buf: &mut Buffer) {
    let width = row.width as usize;
    let dim = Style::default().fg(Color::DarkGray);
    if let LineKind::File(index) = line.kind {
        let file = &diff.files[index];
        let (label, color) = match file.status {
            FileStatus::Modified => ("changed", Color::Yellow),
            FileStatus::Added => ("new", Color::Green),
            FileStatus::Deleted => ("deleted", Color::Red),
            FileStatus::Renamed => ("renamed", Color::Cyan),
        };
        let name = match &file.old_path {
            Some(old) => format!("{old} → {}", file.path),
            None => file.path.clone(),
        };
        let counts = format!("  {label} +{} -{}", file.added, file.removed);
        let room = width.saturating_sub(counts.len());
        let bold = Style::default().add_modifier(Modifier::BOLD);
        // File names may hold line breaks and other control characters.
        let name: String = name.chars().filter(|c| !c.is_control()).collect();
        let (x, y) = buf.set_stringn(row.x, row.y, name, room, bold);
        buf.set_stringn(x, y, counts, (row.right() - x) as usize, Style::default().fg(color));
        return;
    }

    let (marker, style) = match line.kind {
        LineKind::Added => ("+", Style::default().fg(Color::Green)),
        LineKind::Removed => ("-", Style::default().fg(Color::Red)),
        LineKind::Hunk => (" ", Style::default().fg(Color::Cyan)),
        LineKind::Note => (" ", dim),
        LineKind::Context | LineKind::File(_) => (" ", Style::default()),
    };
    let number = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
    let gutter = format!(
        "{:>w$}{:>w$} ",
        number(line.old_number),
        number(line.new_number),
        w = NUMBER_WIDTH
    );
    let (x, y) = buf.set_stringn(row.x, row.y, gutter, width, dim);
    let (x, y) = buf.set_stringn(x, y, marker, (row.right() - x) as usize, style);
    buf.set_stringn(x, y, &line.text, (row.right() - x) as usize, style);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse::parse;
    use crate::tui::test_helpers::buffer_to_string;

    /// Files named by letter, each with this many added lines.
    fn loaded(files: &[(&str, usize)]) -> LoadedDiff {
        let mut text = String::new();
        for (name, lines) in files {
            text += &format!(
                "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -0,0 +1,{lines} @@\n"
            );
            for i in 1..=*lines {
                text += &format!("+{name} {i}\n");
            }
        }
        LoadedDiff { diff: parse(&text), base: "last commit".into(), skipped: 0 }
    }

    fn view(files: &[(&str, usize)], height: u16) -> DiffView {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into());
        v.set_height(height);
        let request = v.begin_load().unwrap();
        assert!(!v.finish_load(request, Ok(loaded(files))));
        v
    }

    fn current(v: &DiffView) -> &str {
        &v.diff().unwrap().lines[v.cursor].text
    }

    fn draw(v: &mut DiffView, width: u16, height: u16) -> String {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        v.set_height(height - 2);
        v.render(area, &mut buf);
        buffer_to_string(&buf)
    }

    #[test]
    fn draws_files_and_lines() {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into());
        let request = v.begin_load().unwrap();
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                    @@ -1,3 +1,3 @@ fn main() {\n one\n-two\n+a line that is far too long to fit in here\n three\n\
                    diff --git a/old.md b/new.md\nrename from old.md\nrename to new.md\n";
        v.finish_load(request, Ok(LoadedDiff { diff: parse(text), base: "last commit".into(), skipped: 0 }));
        insta::assert_snapshot!(draw(&mut v, 60, 12));
    }

    #[test]
    fn draws_messages_and_tiny_areas() {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into());
        assert!(draw(&mut v, 40, 5).contains("Loading changes"));
        let request = v.begin_load().unwrap();
        v.finish_load(request, Err("fatal: not a git repository".into()));
        assert!(draw(&mut v, 40, 5).contains("not a git repository"));
        let request = v.begin_load().unwrap();
        v.finish_load(request, Ok(loaded(&[])));
        assert!(draw(&mut v, 40, 5).contains("No changes"));
        let mut v = view(&[("a", 3)], 10);
        draw(&mut v, 3, 3);
        draw(&mut v, 2, 2);
    }

    #[test]
    fn moves_by_line_page_and_file() {
        let mut v = view(&[("a", 20), ("b", 20)], 10);
        v.move_cursor(Move::Lines(-1));
        assert_eq!((v.cursor, v.top), (0, 0));
        v.move_cursor(Move::Pages(1));
        assert_eq!((v.cursor, v.top), (8, 0));
        v.move_cursor(Move::NextFile);
        assert_eq!((v.cursor, v.top), (22, 22));
        v.move_cursor(Move::NextFile);
        assert_eq!(v.cursor, 22);
        v.move_cursor(Move::End);
        assert_eq!((v.cursor, v.top), (43, 34));
        v.move_cursor(Move::PreviousFile);
        assert_eq!(v.cursor, 22);
        v.move_cursor(Move::PreviousFile);
        assert_eq!(v.cursor, 0);
    }

    #[test]
    fn reload_stays_with_the_same_file() {
        let mut v = view(&[("a", 5), ("b", 20)], 10);
        v.move_cursor(Move::NextFile);
        v.move_cursor(Move::Lines(4));
        assert_eq!(current(&v), "b 3");
        let above = v.cursor - v.top;
        let request = v.begin_load().unwrap();
        v.finish_load(request, Ok(loaded(&[("a", 9), ("b", 20)])));
        assert_eq!(current(&v), "b 3");
        assert_eq!(v.cursor - v.top, above);
        // The file shrank, then went away.
        let request = v.begin_load().unwrap();
        v.finish_load(request, Ok(loaded(&[("a", 9), ("b", 1), ("c", 9)])));
        assert_eq!(current(&v), "b 1");
        let request = v.begin_load().unwrap();
        v.finish_load(request, Ok(loaded(&[("a", 1)])));
        assert_eq!(current(&v), "a 1");
    }

    #[test]
    fn changes_during_a_load_ask_for_another() {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into());
        let first = v.begin_load().unwrap();
        assert_eq!(v.begin_load(), None);
        assert!(v.finish_load(first, Ok(loaded(&[]))));
    }

    #[test]
    fn result_for_the_other_scope_is_ignored() {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into());
        let old = v.begin_load().unwrap();
        v.toggle_scope();
        let new = v.begin_load().unwrap();
        v.finish_load(old, Ok(loaded(&[("a", 1)])));
        assert!(v.diff().is_none());
        v.finish_load(new, Ok(loaded(&[("b", 1)])));
        assert_eq!(v.diff().unwrap().files[0].path, "b");
    }
}
