//! State and drawing of the diff view.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, Widget};
use unicode_width::UnicodeWidthChar;

use super::comment::{Anchor, Comment};
use super::load::{LoadedDiff, Scope};
use super::parse::{Diff, DiffLine, FileStatus, LineKind};
use crate::session::model::SessionId;
use crate::tui::dialogs::TextInput;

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
    /// Not sent yet.
    comments: Vec<Comment>,
    /// The comment being written.
    editing: Option<(Anchor, TextInput)>,
}

enum Content {
    /// Nothing has been loaded yet for this scope.
    Empty,
    Loaded(LoadedDiff),
    Failed(String),
}

impl DiffView {
    pub fn new(session_id: SessionId, session_name: String, comments: Vec<Comment>) -> Self {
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
            comments,
            editing: None,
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
                for comment in &mut self.comments {
                    comment.anchor.follow(&loaded.diff);
                }
                if let Some((anchor, _)) = &mut self.editing {
                    anchor.follow(&loaded.diff);
                }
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

    fn comment_at(&self, index: usize) -> Option<&Comment> {
        if self.comments.is_empty() {
            return None;
        }
        let anchor = Anchor::at(self.diff()?, index)?;
        self.comments.iter().find(|c| c.anchor == anchor)
    }

    /// Write a comment on the line under the cursor, or change the one it has.
    /// Returns whether the line can have one.
    pub fn start_comment(&mut self) -> bool {
        let Some(anchor) = self.diff().and_then(|d| Anchor::at(d, self.cursor)) else {
            return false;
        };
        let mut input = TextInput::default();
        if let Some(comment) = self.comment_at(self.cursor) {
            input.set(comment.text.clone());
        }
        self.editing = Some((anchor, input));
        true
    }

    /// The text of the comment being written.
    pub fn comment_input(&mut self) -> Option<&mut TextInput> {
        self.editing.as_mut().map(|(_, input)| input)
    }

    /// Stop writing. Saving an empty comment removes it.
    pub fn finish_comment(&mut self, save: bool) {
        let Some((anchor, input)) = self.editing.take().filter(|_| save) else { return };
        let text = input.text.trim().to_string();
        let existing = self.comments.iter().position(|c| c.anchor == anchor);
        match (existing, text.is_empty()) {
            (Some(i), true) => {
                self.comments.remove(i);
            }
            (Some(i), false) => self.comments[i].text = text,
            (None, true) => {}
            (None, false) => self.comments.push(Comment { anchor, text }),
        }
    }

    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    pub fn into_comments(self) -> Vec<Comment> {
        self.comments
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
        match self.comments.len() {
            0 => {}
            1 => title.push_str(" — 1 comment"),
            n => title.push_str(&format!(" — {n} comments")),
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
        self.render_comment(area, buf);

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
            if row.width > 0 && self.comment_at(i).is_some() {
                buf.set_string(row.x, y, "●", Style::default().fg(Color::Yellow));
            }
            if i == self.cursor {
                buf.set_style(row, Style::default().bg(Color::Indexed(238)));
            }
        }
    }
}

impl DiffView {
    /// Show the comment being written, or the one on the current line, on the
    /// bottom border.
    fn render_comment(&self, area: Rect, buf: &mut Buffer) {
        let width = area.width.saturating_sub(4) as usize;
        if width < 12 || area.height == 0 {
            return;
        }
        let (x, y) = (area.x + 2, area.bottom() - 1);
        let label = Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD);
        if let Some((_, input)) = &self.editing {
            let (x, _) = buf.set_stringn(x, y, " Comment: ", width, label);
            let room = (area.right() - 2 - x) as usize;
            // Keep the cursor in sight, counting columns because some
            // characters are two wide.
            let (before, at, after) = input.parts();
            let mut start = before.len();
            let mut used = 1;
            for (i, c) in before.char_indices().rev() {
                used += c.width().unwrap_or(0);
                if used >= room {
                    break;
                }
                start = i;
            }
            let text = Style::default();
            buf.set_style(Rect { x, y, width: room as u16, height: 1 }, text);
            let blank = " ".repeat(room);
            buf.set_stringn(x, y, blank, room, text);
            let (x, _) = buf.set_stringn(x, y, &before[start..], room, text);
            let cursor = at.unwrap_or(' ').to_string();
            let room = (area.right() - 2 - x) as usize;
            let (x, _) = buf.set_stringn(x, y, cursor, room, text.add_modifier(Modifier::REVERSED));
            buf.set_stringn(x, y, after, (area.right() - 2 - x) as usize, text);
        } else if let Some(comment) = self.comment_at(self.cursor) {
            buf.set_stringn(x, y, format!(" {} ", comment.text), width, label);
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
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into(), Vec::new());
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
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into(), Vec::new());
        let request = v.begin_load().unwrap();
        let text = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n\
                    @@ -1,3 +1,3 @@ fn main() {\n one\n-two\n+a line that is far too long to fit in here\n three\n\
                    diff --git a/old.md b/new.md\nrename from old.md\nrename to new.md\n";
        v.finish_load(request, Ok(LoadedDiff { diff: parse(text), base: "last commit".into(), skipped: 0 }));
        insta::assert_snapshot!(draw(&mut v, 60, 12));
    }

    #[test]
    fn draws_messages_and_tiny_areas() {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into(), Vec::new());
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
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into(), Vec::new());
        let first = v.begin_load().unwrap();
        assert_eq!(v.begin_load(), None);
        assert!(v.finish_load(first, Ok(loaded(&[]))));
    }

    #[test]
    fn result_for_the_other_scope_is_ignored() {
        let mut v = DiffView::new(SessionId("s1".into()), "demo".into(), Vec::new());
        let old = v.begin_load().unwrap();
        v.toggle_scope();
        let new = v.begin_load().unwrap();
        v.finish_load(old, Ok(loaded(&[("a", 1)])));
        assert!(v.diff().is_none());
        v.finish_load(new, Ok(loaded(&[("b", 1)])));
        assert_eq!(v.diff().unwrap().files[0].path, "b");
    }

    fn write(v: &mut DiffView, text: &str) {
        assert!(v.start_comment());
        let input = v.comment_input().unwrap();
        input.clear();
        text.chars().for_each(|c| input.insert(c));
    }

    #[test]
    fn comments_are_written_changed_and_removed() {
        let mut v = view(&[("a", 5)], 10);
        v.move_cursor(Move::Lines(1));
        assert!(!v.start_comment(), "a hunk heading cannot have a comment");
        v.move_cursor(Move::Lines(2));
        write(&mut v, "use a loop");
        insta::assert_snapshot!(draw(&mut v, 60, 9));
        v.finish_comment(true);
        insta::assert_snapshot!(draw(&mut v, 60, 9));

        write(&mut v, "forget it");
        v.finish_comment(false);
        assert_eq!(v.comments()[0].text, "use a loop");
        write(&mut v, "use two loops");
        v.finish_comment(true);
        assert_eq!(v.comments().len(), 1);
        assert_eq!(v.comments()[0].text, "use two loops");
        write(&mut v, " ");
        v.finish_comment(true);
        assert!(v.comments().is_empty());
    }

    #[test]
    fn long_and_wide_comments_keep_the_cursor_in_sight() {
        let mut v = view(&[("a", 5)], 10);
        write(&mut v, &("日本".repeat(30) + "END"));
        assert!(draw(&mut v, 40, 6).contains("END"));
        for width in 0..20 {
            draw(&mut v, width, 4);
        }
    }
}
