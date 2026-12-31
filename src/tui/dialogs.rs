//! Text fields, and the dialog that starts a session somewhere else.

use std::path::{Path, PathBuf};

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Clear, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::theme;
use crate::projects::{folder_name, folders_starting_with, resolve_dir, short_path};

/// A text input field with cursor position.
#[derive(Debug, Default, Clone)]
pub struct TextInput {
    pub text: String,
    pub cursor: usize,
}

impl TextInput {
    pub fn insert(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let prev = self.text[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.text.remove(prev);
            self.cursor = prev;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = self.text[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
        }
    }

    pub fn move_right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor += self.text[self.cursor..].chars().next().map_or(0, |c| c.len_utf8());
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }

    pub fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Draw the text and its cursor on one line, keeping the cursor in sight.
    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        let (x, y, room) = (area.x, area.y, area.width as usize);
        if room == 0 || area.height == 0 {
            return;
        }
        // Count columns, because some characters are two wide.
        let (before, at, after) = self.parts();
        let mut start = before.len();
        let mut used = at.and_then(|c| c.width()).unwrap_or(1).max(1);
        for (i, c) in before.char_indices().rev() {
            used += c.width().unwrap_or(0);
            if used > room {
                break;
            }
            start = i;
        }
        let style = Style::default();
        buf.set_stringn(x, y, " ".repeat(room), room, style);
        let left = |x: u16| (area.right() - x) as usize;
        let (x, _) = buf.set_stringn(x, y, &before[start..], room, style);
        let cursor = at.unwrap_or(' ').to_string();
        let reversed = style.add_modifier(Modifier::REVERSED);
        let (x, _) = buf.set_stringn(x, y, cursor, left(x), reversed);
        buf.set_stringn(x, y, after, left(x), style);
    }

    /// Text before cursor, cursor char, text after cursor (for rendering).
    pub fn parts(&self) -> (&str, Option<char>, &str) {
        let before = &self.text[..self.cursor];
        let at_cursor = self.text[self.cursor..].chars().next();
        let after_start = self.cursor + at_cursor.map_or(0, |c| c.len_utf8());
        let after = if after_start <= self.text.len() {
            &self.text[after_start..]
        } else {
            ""
        };
        (before, at_cursor, after)
    }
}

/// Folders shown at once.
const CHOICE_ROWS: u16 = 6;
const LABEL_WIDTH: u16 = 10;
const HERE: &str = "This folder";
const WORKTREE: &str = "New worktree";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DialogField {
    #[default]
    Project,
    Place,
    Provider,
    Name,
}

/// Something in the dialog that can be clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogTarget {
    Query,
    /// A folder in the list.
    Choice(usize),
    Here,
    Worktree,
    Provider(usize),
    Name,
    Start,
    Cancel,
}

/// Pre-formatted key names for the dialog's help text.
#[derive(Debug, Clone)]
pub struct DialogKeyLabels {
    pub submit: String,
    pub next_field: String,
    pub close: String,
}

impl Default for DialogKeyLabels {
    fn default() -> Self {
        Self {
            submit: "Enter".to_string(),
            next_field: "Tab".to_string(),
            close: "Esc".to_string(),
        }
    }
}

/// Input state for the dialog that starts a session in another project, or
/// with other options than the last one there.
#[derive(Debug, Default)]
pub struct NewSessionDialog {
    /// What the user types to find a project.
    pub query: TextInput,
    /// Folders to offer, the most recently used first.
    known: Vec<PathBuf>,
    /// The folders that match the query.
    choices: Vec<PathBuf>,
    selected: usize,
    /// Empty to name the session after its first message.
    pub name: TextInput,
    pub provider_index: usize,
    pub provider_names: Vec<String>,
    pub use_worktree: bool,
    pub worktree_available: bool,
    pub active_field: DialogField,
    pub visible: bool,
    /// The session is being started.
    pub starting: bool,
    pub key_labels: DialogKeyLabels,
}

impl NewSessionDialog {
    /// Show the dialog with `project` highlighted.
    pub fn open(&mut self, known: Vec<PathBuf>, project: &Path) {
        let key_labels = std::mem::take(&mut self.key_labels);
        *self = Self { known, visible: true, key_labels, ..Self::default() };
        self.update_choices();
        self.selected = self.choices.iter().position(|p| p == project).unwrap_or(0);
    }

    fn step_field(&mut self, step: isize) {
        let mut fields = vec![DialogField::Project];
        if self.worktree_available {
            fields.push(DialogField::Place);
        }
        if self.provider_names.len() > 1 {
            fields.push(DialogField::Provider);
        }
        fields.push(DialogField::Name);
        let current = fields.iter().position(|&f| f == self.active_field).unwrap_or(0);
        let next = (current as isize + step).rem_euclid(fields.len() as isize);
        self.active_field = fields[next as usize];
    }

    pub fn next_field(&mut self) {
        self.step_field(1);
    }

    pub fn previous_field(&mut self) {
        self.step_field(-1);
    }

    /// The text field that has the focus, if it is one.
    pub fn active_input(&mut self) -> Option<&mut TextInput> {
        match self.active_field {
            DialogField::Project => Some(&mut self.query),
            DialogField::Name => Some(&mut self.name),
            DialogField::Provider | DialogField::Place => None,
        }
    }

    pub fn step_provider(&mut self, step: isize) {
        let count = self.provider_names.len().max(1) as isize;
        self.provider_index = (self.provider_index as isize + step).rem_euclid(count) as usize;
    }

    pub fn set_worktree(&mut self, on: bool) {
        self.use_worktree = on && self.worktree_available;
    }

    /// Find the folders that match what the user typed.
    pub fn update_choices(&mut self) {
        let query = self.query.text.trim();
        self.selected = 0;
        let typed = resolve_dir(query).ok();
        if query.contains('/') || query == "~" {
            self.choices = typed.into_iter().chain(folders_starting_with(query)).collect();
            return;
        }
        let wanted = query.to_lowercase();
        self.choices = self
            .known
            .iter()
            .filter(|p| short_path(p).to_lowercase().contains(&wanted))
            .cloned()
            .collect();
        self.choices.extend(typed.filter(|t| !self.known.contains(t)));
    }

    pub fn move_choice(&mut self, down: bool) {
        self.select(if down { self.selected + 1 } else { self.selected.saturating_sub(1) });
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.choices.len().saturating_sub(1));
    }

    /// The highlighted folder.
    pub fn project(&self) -> Option<&PathBuf> {
        self.choices.get(self.selected)
    }

    /// Complete a path like a shell does. Returns whether that changed it.
    pub fn complete_path(&mut self) -> bool {
        let query = self.query.text.trim().to_string();
        let Some((dir, _)) = query.rsplit_once('/') else { return false };
        let names: Vec<String> =
            folders_starting_with(&query).iter().map(|p| folder_name(p)).collect();
        let Some(mut common) = common_prefix(&names) else { return false };
        if names.len() == 1 {
            common.push('/');
        }
        let completed = format!("{dir}/{common}");
        if completed == query {
            return false;
        }
        self.query.set(completed);
        self.update_choices();
        true
    }

    /// What is at a position on the screen.
    pub fn target_at(&self, area: Rect, at: Position) -> Option<DialogTarget> {
        let layout = self.layout(area);
        if layout.choices.contains(at) {
            let index = layout.first_choice + (at.y - layout.choices.y) as usize;
            return (index < self.choices.len()).then_some(DialogTarget::Choice(index));
        }
        let providers =
            layout.providers.iter().enumerate().map(|(i, &r)| (r, DialogTarget::Provider(i)));
        [
            (layout.query, DialogTarget::Query),
            (layout.here, DialogTarget::Here),
            (layout.worktree, DialogTarget::Worktree),
            (layout.name, DialogTarget::Name),
            (layout.start, DialogTarget::Start),
            (layout.cancel, DialogTarget::Cancel),
        ]
        .into_iter()
        .chain(providers)
        .find(|(rect, _)| rect.contains(at))
        .map(|(_, target)| target)
    }

    fn start_label(&self) -> String {
        format!(" Start ({}) ", self.key_labels.submit)
    }

    fn cancel_label(&self) -> String {
        format!(" Cancel ({}) ", self.key_labels.close)
    }

    /// Where everything goes. Drawing and clicking both use this.
    fn layout(&self, area: Rect) -> DialogLayout {
        let agents = (self.provider_names.len() > 1) as u16;
        // Border, project, blank, place, name, blank and buttons.
        let fixed = 2 + 1 + 1 + 1 + 1 + 1 + 1 + agents;
        let width = area.width.saturating_sub(4).min(76);
        let height = (fixed + CHOICE_ROWS).min(area.height);
        let list = height.saturating_sub(fixed).max(1);
        let outer = Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        };
        let inner = theme::block(true).inner(outer);

        let mut y = inner.y;
        let mut rows = |height: u16| {
            let width = inner.width.saturating_sub(2);
            let rect = Rect { x: inner.x + 1, y, width, height }.intersection(inner);
            y += height;
            rect
        };
        // Behind the row's label.
        let value = |row: Rect| {
            let width = row.width.saturating_sub(LABEL_WIDTH);
            Rect { x: row.x + LABEL_WIDTH, width, ..row }.intersection(row)
        };
        // Next to each other, so many columns apart.
        let spread = |row: Rect, gap: u16, widths: &[usize]| {
            let mut x = row.x;
            let mut place = |&width: &usize| {
                let rect = Rect { x, width: width as u16, ..row }.intersection(row);
                x += width as u16 + gap;
                rect
            };
            widths.iter().map(&mut place).collect::<Vec<_>>()
        };
        let query = value(rows(1));
        let choices = value(rows(list));
        rows(1);
        let place = value(rows(1));
        let agent = value(rows(agents));
        let name = value(rows(1));
        rows(1);
        let buttons = rows(1);

        // Two more for the marker.
        let places = spread(place, 3, &[HERE.width() + 2, WORKTREE.width() + 2]);
        let names: Vec<_> = self.provider_names.iter().map(|n| n.width() + 2).collect();
        let buttons =
            spread(buttons, 2, &[self.start_label().width(), self.cancel_label().width()]);
        DialogLayout {
            outer,
            query,
            choices,
            first_choice: (self.selected + 1).saturating_sub(list as usize),
            place,
            here: places[0],
            worktree: places[1],
            providers: if agents > 0 { spread(agent, 3, &names) } else { Vec::new() },
            name,
            start: buttons[0],
            cancel: buttons[1],
        }
    }

    fn hints(&self) -> Vec<String> {
        let next = &self.key_labels.next_field;
        match self.active_field {
            DialogField::Project => ["↑/↓:choose".into(), format!("{next}:options")].into(),
            DialogField::Place | DialogField::Provider => {
                ["←/→:change".into(), format!("{next}:next")].into()
            }
            DialogField::Name => [format!("{next}:next")].into(),
        }
    }
}

struct DialogLayout {
    outer: Rect,
    query: Rect,
    choices: Rect,
    first_choice: usize,
    place: Rect,
    here: Rect,
    worktree: Rect,
    /// Empty if there is only one.
    providers: Vec<Rect>,
    name: Rect,
    start: Rect,
    cancel: Rect,
}

/// The box of a dialog, with its keys on the bottom border.
pub(super) fn dialog_block<'a>(
    title: &str,
    hints: impl IntoIterator<Item = &'a str>,
) -> Block<'static> {
    let mut hints = theme::hints(hints);
    hints.spans.insert(0, " ".into());
    hints.spans.push(" ".into());
    let title = Line::from(vec![" ".into(), theme::title(title), " ".into()]);
    theme::block(true).title(title).title_bottom(hints)
}

/// Write one line of text into a rectangle.
fn put(text: &str, rect: Rect, style: Style, buf: &mut Buffer) {
    if !rect.is_empty() {
        buf.set_stringn(rect.x, rect.y, printable(text), rect.width as usize, style);
    }
}

impl Widget for &NewSessionDialog {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let layout = self.layout(area);
        let plain = Style::default();
        let dim = theme::dim();
        let bold = theme::accent();

        Widget::render(Clear, layout.outer, buf);
        dialog_block("New Session", self.hints().iter().map(String::as_str))
            .render(layout.outer, buf);

        let label = |text: &str, field: DialogField, value: Rect, buf: &mut Buffer| {
            let style = if self.active_field == field { bold } else { dim };
            if !value.is_empty() {
                let x = value.x - LABEL_WIDTH;
                put(text, Rect { x, width: LABEL_WIDTH, ..value }, style, buf);
            }
        };
        // An empty field says what it is for, behind the cursor.
        let text_field = |input: &TextInput, field, empty: &str, rect: Rect, buf: &mut Buffer| {
            if self.active_field == field {
                input.render(rect, buf);
            } else {
                put(&input.text, rect, plain, buf);
            }
            if input.text.is_empty() {
                let cursor = if self.active_field == field { 2 } else { 0 };
                let rest = Rect { x: rect.x + cursor, ..rect }.intersection(rect);
                put(empty, rest, dim, buf);
            }
        };
        let option = |text: &str, chosen: bool, rect: Rect, field: DialogField, buf: &mut Buffer| {
            let style = match (chosen, self.active_field == field) {
                (true, true) => bold,
                (true, false) => plain,
                (false, _) => dim,
            };
            put(&format!("{} {text}", if chosen { '●' } else { '○' }), rect, style, buf);
        };

        label("Project", DialogField::Project, layout.query, buf);
        let empty = "Type to search, or a path like ~/code";
        text_field(&self.query, DialogField::Project, empty, layout.query, buf);
        self.render_choices(&layout, buf);

        label("Run in", DialogField::Place, layout.place, buf);
        option(HERE, !self.use_worktree, layout.here, DialogField::Place, buf);
        if self.worktree_available {
            option(WORKTREE, self.use_worktree, layout.worktree, DialogField::Place, buf);
        } else if !layout.worktree.is_empty() {
            let width = layout.place.right() - layout.worktree.x;
            let rest = Rect { width, ..layout.worktree };
            put("(worktrees need a git commit)", rest, dim, buf);
        }

        if let Some(first) = layout.providers.first() {
            label("Agent", DialogField::Provider, *first, buf);
        }
        for (i, (name, &rect)) in self.provider_names.iter().zip(&layout.providers).enumerate() {
            option(name, i == self.provider_index, rect, DialogField::Provider, buf);
        }

        label("Name", DialogField::Name, layout.name, buf);
        let empty = "Taken from your first message";
        text_field(&self.name, DialogField::Name, empty, layout.name, buf);

        if self.starting {
            put("Starting…", layout.start, bold, buf);
        } else {
            let button = Style::default().fg(Color::Black);
            put(&self.start_label(), layout.start, button.bg(theme::ACCENT), buf);
            put(&self.cancel_label(), layout.cancel, button.bg(Color::Indexed(248)), buf);
        }
    }
}

impl NewSessionDialog {
    fn render_choices(&self, layout: &DialogLayout, buf: &mut Buffer) {
        let area = layout.choices;
        let dim = theme::dim();
        if self.choices.is_empty() {
            put("  No matching folder", area, dim, buf);
        }
        let visible = self.choices.iter().enumerate().skip(layout.first_choice);
        for (y, (i, path)) in (area.y..area.bottom()).zip(visible) {
            let row = Rect { y, height: 1, ..area };
            let (marker, style) = if i == self.selected {
                (theme::MARKER, Style::default().fg(Color::Indexed(255)))
            } else {
                (" ", Style::default())
            };
            put(marker, row, theme::accent(), buf);
            let rest = Rect { x: row.x + 2, ..row }.intersection(row);
            let name = printable(&format!("{}  ", folder_name(path)));
            let (x, _) = buf.set_stringn(rest.x, y, name, rest.width as usize, style);
            put(&short_path(path), Rect { x, width: row.right().saturating_sub(x), ..row }, dim, buf);
            if i == self.selected {
                buf.set_style(row, Style::default().bg(theme::SELECTED));
            }
        }
    }
}

/// Folder names may hold control characters.
fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// What all the names start with, or `None` without names.
fn common_prefix(names: &[String]) -> Option<String> {
    let mut common = names.first()?.clone();
    for name in &names[1..] {
        let same = common.chars().zip(name.chars()).take_while(|(a, b)| a == b);
        common = same.map(|(a, _)| a).collect();
    }
    Some(common)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::test_helpers::render_to_string;

    #[test]
    fn text_input_insert_and_cursor() {
        let mut input = TextInput::default();
        input.insert('h');
        input.insert('i');
        assert_eq!(input.text, "hi");
        assert_eq!(input.cursor, 2);

        input.move_left();
        assert_eq!(input.cursor, 1);

        input.insert('!');
        assert_eq!(input.text, "h!i");
        assert_eq!(input.cursor, 2);
    }

    #[test]
    fn text_input_backspace() {
        let mut input = TextInput::default();
        input.set("hello".into());
        input.backspace();
        assert_eq!(input.text, "hell");
        input.move_left();
        input.move_left();
        input.backspace();
        assert_eq!(input.text, "hll");
        assert_eq!(input.cursor, 1);
    }

    #[test]
    fn text_input_home_end() {
        let mut input = TextInput::default();
        input.set("test".into());
        input.home();
        assert_eq!(input.cursor, 0);
        input.end();
        assert_eq!(input.cursor, 4);
    }

    fn dialog() -> NewSessionDialog {
        let mut d = NewSessionDialog::default();
        let known = ["/code/herald", "/code/website", "/work/api"];
        d.open(known.map(PathBuf::from).to_vec(), Path::new("/code/website"));
        d.provider_names = vec!["Claude Code".into()];
        d.worktree_available = true;
        d
    }

    #[test]
    fn tab_visits_only_fields_with_a_choice() {
        use DialogField::*;
        let visit = |d: &mut NewSessionDialog| {
            let mut seen = vec![d.active_field];
            loop {
                d.next_field();
                if d.active_field == seen[0] {
                    return seen;
                }
                seen.push(d.active_field);
            }
        };
        let mut d = dialog();
        assert_eq!(visit(&mut d), [Project, Place, Name]);
        d.worktree_available = false;
        d.provider_names.push("Codex".into());
        assert_eq!(visit(&mut d), [Project, Provider, Name]);
        d.previous_field();
        assert_eq!(d.active_field, Name);
    }

    #[test]
    fn providers_and_places_can_be_changed() {
        let mut d = dialog();
        d.provider_names.push("Codex".into());
        d.step_provider(1);
        assert_eq!(d.provider_index, 1);
        d.step_provider(1);
        assert_eq!(d.provider_index, 0);
        d.step_provider(-1);
        assert_eq!(d.provider_index, 1);

        d.set_worktree(true);
        assert!(d.use_worktree);
        d.worktree_available = false;
        d.set_worktree(true);
        assert!(!d.use_worktree);
    }

    #[test]
    fn projects_are_found_by_name_or_path() {
        let mut d = dialog();
        assert_eq!(d.project(), Some(&PathBuf::from("/code/website")));
        d.query.set("API".into());
        d.update_choices();
        assert_eq!(d.choices, [PathBuf::from("/work/api")]);
        d.query.set("nothing-like-it".into());
        d.update_choices();
        assert_eq!(d.project(), None);

        let dir = tempfile::tempdir().unwrap();
        for name in ["project-one", "project-two"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        d.query.set(format!("{}/pro", dir.path().display()));
        d.update_choices();
        assert_eq!(d.choices.len(), 2);
        assert!(d.complete_path());
        assert!(d.query.text.ends_with("/project-"));
        assert!(!d.complete_path());
        d.query.insert('t');
        assert!(d.complete_path());
        assert!(d.query.text.ends_with("/project-two/"));
        assert_eq!(d.project(), Some(&dir.path().join("project-two")));
    }

    #[test]
    fn dialog_as_it_opens() {
        insta::assert_snapshot!(render_to_string(&dialog(), 80, 24));
    }

    #[test]
    fn dialog_with_other_options() {
        let mut d = dialog();
        d.provider_names.push("Codex".into());
        d.worktree_available = false;
        d.name.set("mine".into());
        d.query.set("nothing-like-it".into());
        d.update_choices();
        insta::assert_snapshot!(render_to_string(&d, 80, 24));
    }

    #[test]
    fn clicks_find_what_is_drawn() {
        let mut d = dialog();
        d.open((0..9).map(|i| format!("/code/p{i}").into()).collect(), Path::new("/code/p7"));
        d.provider_names = vec!["Claude Code".into(), "Codex".into()];
        d.worktree_available = true;
        let area = Rect::new(0, 0, 80, 24);
        let text = render_to_string(&d, 80, 24);
        let at = |wanted: &str| {
            let (y, line) = text.lines().enumerate().find(|(_, l)| l.contains(wanted)).unwrap();
            let x = line[..line.find(wanted).unwrap()].width();
            d.target_at(area, Position::new(x as u16, y as u16))
        };
        assert_eq!(at("p2  "), Some(DialogTarget::Choice(2)));
        assert_eq!(at("p7  "), Some(DialogTarget::Choice(7)));
        assert_eq!(at("This folder"), Some(DialogTarget::Here));
        assert_eq!(at("New worktree"), Some(DialogTarget::Worktree));
        assert_eq!(at("Codex"), Some(DialogTarget::Provider(1)));
        assert_eq!(at("Taken from"), Some(DialogTarget::Name));
        assert_eq!(at("Start"), Some(DialogTarget::Start));
        assert_eq!(at("Cancel"), Some(DialogTarget::Cancel));
        assert_eq!(at("New Session"), None);
    }

    #[test]
    fn any_size_can_be_drawn() {
        let mut d = dialog();
        d.provider_names.push("Codex".into());
        for width in 0..60 {
            for height in 0..24 {
                render_to_string(&d, width, height);
                d.target_at(Rect::new(0, 0, width, height), Position::new(width / 2, height / 2));
            }
        }
    }
}
