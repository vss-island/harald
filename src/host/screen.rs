//! Terminal screen: parses program output, draws into ratatui, and can be
//! written back out as bytes that recreate it elsewhere.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as TermColor, NamedColor, Processor};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

const SCROLLBACK_LINES: usize = 5000;

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Collects the terminal's answers to queries from the program.
#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<u8>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event {
            self.0.lock().unwrap().extend_from_slice(text.as_bytes());
        }
    }
}

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
    tail: SequenceTail,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Self {
        let replies = Replies::default();
        let config = Config { scrolling_history: SCROLLBACK_LINES, ..Config::default() };
        Self {
            term: Term::new(config, &to_size(cols, rows), replies.clone()),
            parser: Processor::new(),
            replies,
            tail: SequenceTail::default(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.tail.feed(bytes);
        self.parser.advance(&mut self.term, bytes);
    }

    /// Bytes the program expects back, such as a cursor position report.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.replies.0.lock().unwrap())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(to_size(cols, rows));
    }

    pub fn size(&self) -> (u16, u16) {
        (self.term.columns() as u16, self.term.screen_lines() as u16)
    }

    fn has(&self, mode: TermMode) -> bool {
        self.term.mode().intersects(mode)
    }

    pub fn app_cursor_keys(&self) -> bool {
        self.has(TermMode::APP_CURSOR)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.has(TermMode::BRACKETED_PASTE)
    }

    /// The program draws full screen, so there is no scrollback to show.
    pub fn alternate_screen(&self) -> bool {
        self.has(TermMode::ALT_SCREEN)
    }

    /// The program handles the mouse itself, using SGR reports.
    pub fn wants_mouse(&self) -> bool {
        self.has(TermMode::MOUSE_MODE) && self.has(TermMode::SGR_MOUSE)
    }

    /// Scroll by `lines`; positive goes back in history.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    pub fn scroll_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Apply a synchronized update the program started but did not finish in
    /// time. Without this its output would stay hidden.
    fn flush_expired_sync(&mut self) {
        let expired = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= Instant::now());
        if expired {
            self.parser.stop_sync(&mut self.term);
        }
    }

    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        self.flush_expired_sync();
        let grid = self.term.grid();
        let offset = grid.display_offset() as i32;
        for y in 0..area.height.min(grid.screen_lines() as u16) {
            let row = &grid[Line(y as i32 - offset)];
            for x in 0..area.width.min(grid.columns() as u16) {
                let cell = &row[Column(x as usize)];
                let Some(target) = buf.cell_mut((area.x + x, area.y + y)) else {
                    continue;
                };
                target.reset();
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                match cell.zerowidth() {
                    Some(extra) => {
                        let mut symbol = String::from(cell.c);
                        symbol.extend(extra);
                        target.set_symbol(&symbol);
                    }
                    None => {
                        target.set_char(if cell.c == '\t' { ' ' } else { cell.c });
                    }
                }
                target.set_style(cell_style(cell));
            }
        }
    }

    /// Cursor position within the screen, if it should be visible.
    pub fn cursor(&self) -> Option<(u16, u16)> {
        if !self.has(TermMode::SHOW_CURSOR) || self.scroll_offset() > 0 {
            return None;
        }
        let point = self.term.grid().cursor.point;
        Some((point.column.0 as u16, point.line.0 as u16))
    }

    /// Bytes that recreate this screen, scrollback included, on an empty
    /// screen of the same size.
    pub fn snapshot(&mut self) -> Vec<u8> {
        // Held-back synchronized output is not on the grid yet, and the new
        // client would never receive it.
        if self.parser.sync_bytes_count() > 0 {
            self.parser.stop_sync(&mut self.term);
        }

        let mut out = Vec::new();
        if self.alternate_screen() {
            // Only the active grid is reachable. Swapping back clears the
            // alternate grid, so keep a copy.
            let alternate = self.term.grid().clone();
            self.term.swap_alt();
            write_grid(self.term.grid(), &mut out);
            self.term.swap_alt();
            *self.term.grid_mut() = alternate;
            out.extend_from_slice(b"\x1b[?1049h\x1b[H");
        }
        write_grid(self.term.grid(), &mut out);
        self.write_modes(&mut out);
        out.extend_from_slice(self.tail.pending());
        out
    }

    fn write_modes(&self, out: &mut Vec<u8>) {
        const ON: [(TermMode, &str); 11] = [
            (TermMode::APP_CURSOR, "\x1b[?1h"),
            (TermMode::APP_KEYPAD, "\x1b="),
            (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h"),
            (TermMode::MOUSE_DRAG, "\x1b[?1002h"),
            (TermMode::MOUSE_MOTION, "\x1b[?1003h"),
            (TermMode::FOCUS_IN_OUT, "\x1b[?1004h"),
            (TermMode::UTF8_MOUSE, "\x1b[?1005h"),
            (TermMode::SGR_MOUSE, "\x1b[?1006h"),
            (TermMode::BRACKETED_PASTE, "\x1b[?2004h"),
            (TermMode::INSERT, "\x1b[4h"),
            (TermMode::LINE_FEED_NEW_LINE, "\x1b[20h"),
        ];
        const OFF: [(TermMode, &str); 3] = [
            (TermMode::SHOW_CURSOR, "\x1b[?25l"),
            (TermMode::LINE_WRAP, "\x1b[?7l"),
            (TermMode::ALTERNATE_SCROLL, "\x1b[?1007l"),
        ];
        for (mode, seq) in ON {
            if self.has(mode) {
                out.extend_from_slice(seq.as_bytes());
            }
        }
        for (mode, seq) in OFF {
            if !self.has(mode) {
                out.extend_from_slice(seq.as_bytes());
            }
        }
    }
}

fn to_size(cols: u16, rows: u16) -> Size {
    // alacritty_terminal needs at least two columns to hold a wide character.
    Size { cols: cols.max(2) as usize, rows: rows.max(1) as usize }
}

fn cell_style(cell: &Cell) -> Style {
    let mut style = Style::default().fg(to_ratatui(cell.fg)).bg(to_ratatui(cell.bg));
    for (flag, modifier) in [
        (Flags::BOLD, Modifier::BOLD),
        (Flags::DIM, Modifier::DIM),
        (Flags::ITALIC, Modifier::ITALIC),
        (Flags::ALL_UNDERLINES, Modifier::UNDERLINED),
        (Flags::INVERSE, Modifier::REVERSED),
        (Flags::HIDDEN, Modifier::HIDDEN),
        (Flags::STRIKEOUT, Modifier::CROSSED_OUT),
    ] {
        if cell.flags.intersects(flag) {
            style = style.add_modifier(modifier);
        }
    }
    style
}

fn to_ratatui(color: TermColor) -> Color {
    match color {
        TermColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        TermColor::Indexed(i) => Color::Indexed(i),
        TermColor::Named(name) if (name as usize) < 16 => Color::Indexed(name as u8),
        TermColor::Named(_) => Color::Reset,
    }
}

// ── Snapshot output ─────────────────────────────────────────────────

/// Parts of a cell set by SGR sequences.
#[derive(Clone, Copy, PartialEq)]
struct Pen {
    fg: TermColor,
    bg: TermColor,
    flags: Flags,
}

impl Pen {
    fn default_pen() -> Self {
        Self {
            fg: TermColor::Named(NamedColor::Foreground),
            bg: TermColor::Named(NamedColor::Background),
            flags: Flags::empty(),
        }
    }

    fn of(cell: &Cell) -> Self {
        let layout = Flags::WRAPLINE
            | Flags::WIDE_CHAR
            | Flags::WIDE_CHAR_SPACER
            | Flags::LEADING_WIDE_CHAR_SPACER;
        Self { fg: cell.fg, bg: cell.bg, flags: cell.flags.difference(layout) }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut sgr = String::from("\x1b[0");
        for (flag, code) in [
            (Flags::BOLD, "1"),
            (Flags::DIM, "2"),
            (Flags::ITALIC, "3"),
            (Flags::UNDERLINE, "4"),
            (Flags::DOUBLE_UNDERLINE, "4:2"),
            (Flags::UNDERCURL, "4:3"),
            (Flags::DOTTED_UNDERLINE, "4:4"),
            (Flags::DASHED_UNDERLINE, "4:5"),
            (Flags::INVERSE, "7"),
            (Flags::HIDDEN, "8"),
            (Flags::STRIKEOUT, "9"),
        ] {
            if self.flags.contains(flag) {
                sgr.push(';');
                sgr.push_str(code);
            }
        }
        push_color(&mut sgr, self.fg, 30);
        push_color(&mut sgr, self.bg, 40);
        sgr.push('m');
        out.extend_from_slice(sgr.as_bytes());
    }
}

fn push_color(sgr: &mut String, color: TermColor, base: usize) {
    match color {
        TermColor::Spec(c) => sgr.push_str(&format!(";{};2;{};{};{}", base + 8, c.r, c.g, c.b)),
        TermColor::Indexed(i) => sgr.push_str(&format!(";{};5;{}", base + 8, i)),
        TermColor::Named(name) => match name as usize {
            n @ 0..=7 => sgr.push_str(&format!(";{}", base + n)),
            n @ 8..=15 => sgr.push_str(&format!(";{}", base + 60 + n - 8)),
            _ => {}
        },
    }
}

fn is_blank(cell: &Cell) -> bool {
    cell.c == ' '
        && cell.zerowidth().is_none()
        && Pen::of(cell) == Pen::default_pen()
        && !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
}

fn write_grid(grid: &Grid<Cell>, out: &mut Vec<u8>) {
    let cols = grid.columns();
    let first = -(grid.history_size() as i32);
    let last = grid.screen_lines() as i32 - 1;
    // Number of cells to write on a line, leaving out trailing blanks.
    let used = |line: i32| {
        let row = &grid[Line(line)];
        (0..cols).rev().find(|&c| !is_blank(&row[Column(c)])).map_or(0, |c| c + 1)
    };

    let mut pen = Pen::default_pen();
    pen.write(out);
    let mut next_used = used(first);
    for line in first..=last {
        let row = &grid[Line(line)];
        let this_used = next_used;
        next_used = if line < last { used(line + 1) } else { 0 };
        // Text runs on to the next line: fill this one so it wraps by itself.
        let wraps = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) && next_used > 0;
        for c in 0..if wraps { cols } else { this_used } {
            let cell = &row[Column(c)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let want = Pen::of(cell);
            if want != pen {
                want.write(out);
                pen = want;
            }
            let mut utf8 = [0u8; 4];
            // A tab cell stands for the blank it left behind.
            let c = if cell.c == '\t' { ' ' } else { cell.c };
            out.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            for extra in cell.zerowidth().unwrap_or_default() {
                out.extend_from_slice(extra.encode_utf8(&mut utf8).as_bytes());
            }
        }
        if line < last && !wraps {
            // Scrolling fills the new line with the current background.
            if pen != Pen::default_pen() {
                pen = Pen::default_pen();
                pen.write(out);
            }
            out.extend_from_slice(b"\r\n");
        }
    }

    write_position(grid.saved_cursor.point, out);
    Pen::of(&grid.saved_cursor.template).write(out);
    out.extend_from_slice(b"\x1b7");
    write_position(grid.cursor.point, out);
    Pen::of(&grid.cursor.template).write(out);
}

fn write_position(point: Point, out: &mut Vec<u8>) {
    let seq = format!("\x1b[{};{}H", point.line.0 + 1, point.column.0 + 1);
    out.extend_from_slice(seq.as_bytes());
}

// ── Unfinished sequences ────────────────────────────────────────────

/// Remembers an escape sequence or UTF-8 character that has only partly
/// arrived. A client that connects at that moment needs the first part, or it
/// would print the rest as text.
#[derive(Default)]
struct SequenceTail {
    state: TailState,
    bytes: Vec<u8>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum TailState {
    #[default]
    Ground,
    /// This many continuation bytes are still to come.
    Utf8(u8),
    Escape,
    Csi,
    /// OSC, DCS, APC, PM or SOS: runs until BEL or ST.
    Text,
    TextEscape,
}

impl SequenceTail {
    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.push(b);
        }
    }

    fn push(&mut self, b: u8) {
        use TailState::*;
        let next = match (self.state, b) {
            (Text, 0x07) | (_, 0x18 | 0x1a) => Ground,
            (Text | TextEscape, 0x1b) => TextEscape,
            (TextEscape, b'\\') => Ground,
            (Text, _) => Text,
            (_, 0x1b) => {
                self.bytes.clear();
                Escape
            }
            // ESC ended the string and starts a new sequence.
            (Escape | TextEscape, b'[') => Csi,
            (Escape | TextEscape, b']' | b'P' | b'_' | b'^' | b'X') => Text,
            (Escape | TextEscape, 0x20..=0x2f) => Escape,
            (Escape | TextEscape, _) => Ground,
            (Csi, 0x40..=0x7e) => Ground,
            (Csi, _) => Csi,
            (Utf8(n), 0x80..=0xbf) if n > 1 => Utf8(n - 1),
            (Utf8(_), 0x80..=0xbf) => Ground,
            (Ground | Utf8(_), _) => {
                self.bytes.clear();
                match b {
                    0xc2..=0xdf => Utf8(1),
                    0xe0..=0xef => Utf8(2),
                    0xf0..=0xf4 => Utf8(3),
                    _ => Ground,
                }
            }
        };
        self.state = next;
        if next == Ground {
            self.bytes.clear();
        } else {
            self.bytes.push(b);
        }
    }

    fn pending(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(screen: &mut Screen) -> Buffer {
        let (cols, rows) = screen.size();
        let area = Rect::new(0, 0, cols, rows);
        let mut buf = Buffer::empty(area);
        screen.render(area, &mut buf);
        buf
    }

    fn text(screen: &mut Screen) -> String {
        crate::tui::test_helpers::buffer_to_string(&draw(screen))
    }

    /// Feed `before`, copy the screen through a snapshot, feed `after` to
    /// both, and check that they match, in view and in scrollback.
    fn assert_copy_matches(before: &[u8], after: &[u8]) {
        let mut original = Screen::new(20, 5);
        original.feed(before);
        let drawn = draw(&mut original);
        let snapshot = original.snapshot();
        assert_eq!(drawn, draw(&mut original), "taking a snapshot changed the screen");

        let mut copy = Screen::new(20, 5);
        copy.feed(&snapshot);
        for bytes in [&b""[..], after] {
            original.feed(bytes);
            copy.feed(bytes);
            assert_eq!(draw(&mut original), draw(&mut copy));
            assert_eq!(original.cursor(), copy.cursor());
            assert_eq!(original.term.mode(), copy.term.mode());
            let history = original.term.grid().history_size();
            assert_eq!(history, copy.term.grid().history_size());
            original.scroll(history as i32);
            copy.scroll(history as i32);
            assert_eq!(draw(&mut original), draw(&mut copy));
            original.scroll_to_bottom();
            copy.scroll_to_bottom();
        }
    }

    #[test]
    fn snapshot_keeps_styles_and_cursor() {
        assert_copy_matches(
            b"\x1b[1;31mred\x1b[0m plain\r\n\x1b[48;2;1;2;3mbg   \x1b[0m\r\n\x1b[38;5;200;4mx\x1b[2;4H",
            b"more",
        );
    }

    #[test]
    fn snapshot_keeps_scrollback_and_wrapping() {
        let mut long = Vec::new();
        for i in 0..40 {
            long.extend(format!("line {i} that is longer than twenty columns\r\n").bytes());
        }
        assert_copy_matches(&long, b"\r\nend");
    }

    #[test]
    fn snapshot_keeps_reflow_on_resize() {
        let mut original = Screen::new(20, 5);
        original.feed(b"one two three four five six seven");
        let mut copy = Screen::new(20, 5);
        copy.feed(&original.snapshot());
        original.resize(40, 5);
        copy.resize(40, 5);
        assert_eq!(text(&mut original), "one two three four five six seven");
        assert_eq!(text(&mut copy), text(&mut original));
    }

    #[test]
    fn snapshot_keeps_wide_and_combining_characters() {
        let input = "日本語 e\u{301} 🎉 日本語日本語日本語日本語".as_bytes();
        assert_copy_matches(input, "語".as_bytes());
    }

    #[test]
    fn snapshot_keeps_both_screens() {
        assert_copy_matches(
            b"shell text\r\n\x1b[?1049h\x1b[H\x1b[42mfull screen\x1b[?25l\x1b[?1000;1006h",
            b"\x1b[?1049l$ ",
        );
    }

    #[test]
    fn snapshot_keeps_modes_and_saved_cursor() {
        assert_copy_matches(b"ab\x1b7\x1b[4;4Hcd\x1b[?1h\x1b[?2004h\x1b[?7l", b"\x1b8Z");
    }

    #[test]
    fn snapshot_in_the_middle_of_a_sequence() {
        for (before, after) in [
            (&b"a\x1b[3"[..], &b"1mred"[..]),
            (b"a\x1b", b"[31mred"),
            (b"a\x1b]0;ti", b"tle\x07b"),
            (b"a\x1b]0;title\x1b", b"\\b"),
            (b"a\xe6\x97", b"\xa5b"),
            (b"a\x1b[?2026hhidden", b"shown\x1b[?2026l"),
        ] {
            let mut original = Screen::new(20, 5);
            original.feed(before);
            let mut copy = Screen::new(20, 5);
            copy.feed(&original.snapshot());
            original.feed(after);
            copy.feed(after);
            assert_eq!(draw(&mut original), draw(&mut copy), "split after {before:?}");
        }
    }

    #[test]
    fn answers_cursor_position_query() {
        let mut screen = Screen::new(20, 5);
        screen.feed(b"abc\x1b[6n");
        assert_eq!(screen.take_replies(), b"\x1b[1;4R");
        assert!(screen.take_replies().is_empty());
    }

    #[test]
    fn scrolled_view_stays_put_when_output_arrives() {
        let mut screen = Screen::new(20, 2);
        screen.feed(b"1\r\n2\r\n3\r\n4");
        screen.scroll(1);
        assert_eq!(text(&mut screen), "2\n3");
        screen.feed(b"\r\n5");
        assert_eq!(text(&mut screen), "2\n3");
        screen.scroll_to_bottom();
        assert_eq!(text(&mut screen), "4\n5");
    }
}
