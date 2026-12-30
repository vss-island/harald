//! Encodes keys, pastes and mouse events as the bytes a terminal
//! program expects.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};

/// Bytes for a key, or `None` if it has no terminal encoding.
pub fn encode_key(key: KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let mods = key.modifiers;
    let alt = mods.contains(KeyModifiers::ALT);
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let shift = mods.contains(KeyModifiers::SHIFT);
    // xterm's modifier parameter.
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;

    let letter = |c: char| match (modifier, app_cursor) {
        (1, true) => format!("\x1bO{c}"),
        (1, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{modifier}{c}"),
    };
    let tilde = |n: u8| match modifier {
        1 => format!("\x1b[{n}~"),
        _ => format!("\x1b[{n};{modifier}~"),
    };

    let sequence = match key.code {
        KeyCode::Up => letter('A'),
        KeyCode::Down => letter('B'),
        KeyCode::Right => letter('C'),
        KeyCode::Left => letter('D'),
        KeyCode::Home => letter('H'),
        KeyCode::End => letter('F'),
        KeyCode::Insert => tilde(2),
        KeyCode::Delete => tilde(3),
        KeyCode::PageUp => tilde(5),
        KeyCode::PageDown => tilde(6),
        KeyCode::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            match modifier {
                1 => format!("\x1bO{c}"),
                _ => format!("\x1b[1;{modifier}{c}"),
            }
        }
        KeyCode::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]),
        KeyCode::BackTab => "\x1b[Z".to_string(),
        KeyCode::Tab if shift => "\x1b[Z".to_string(),
        _ => {
            let mut bytes = match key.code {
                KeyCode::Enter => vec![b'\r'],
                KeyCode::Tab => vec![b'\t'],
                KeyCode::Esc => vec![0x1b],
                KeyCode::Backspace => vec![if ctrl { 0x08 } else { 0x7f }],
                KeyCode::Char(c) if ctrl => vec![control_byte(c)?],
                KeyCode::Char(c) => c.to_string().into_bytes(),
                _ => return None,
            };
            if alt {
                bytes.insert(0, 0x1b);
            }
            return Some(bytes);
        }
    };
    Some(sequence.into_bytes())
}

fn control_byte(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        ' ' | '@' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// Bytes for pasted text.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    // Terminals send Enter for a pasted line break.
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed {
        return text.into_bytes();
    }
    // An escape in the text could end the paste early and pass the rest off
    // as typed keys.
    format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
}

/// SGR report for the left button at a zero-based position in the pane.
pub fn encode_click(kind: MouseEventKind, col: u16, row: u16) -> Option<Vec<u8>> {
    let (button, end) = match kind {
        MouseEventKind::Down(MouseButton::Left) => (0, 'M'),
        MouseEventKind::Drag(MouseButton::Left) => (32, 'M'),
        MouseEventKind::Up(MouseButton::Left) => (0, 'm'),
        _ => return None,
    };
    Some(format!("\x1b[<{button};{};{}{end}", col + 1, row + 1).into_bytes())
}

/// SGR report for one wheel step at a zero-based position in the pane.
pub fn encode_wheel(up: bool, col: u16, row: u16) -> Vec<u8> {
    let button = if up { 64 } else { 65 };
    format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(code: KeyCode, mods: KeyModifiers) -> Vec<u8> {
        encode_key(KeyEvent::new(code, mods), false).unwrap()
    }

    #[test]
    fn control_keys_are_control_bytes() {
        assert_eq!(enc(KeyCode::Char('c'), KeyModifiers::CONTROL), [3]);
        assert_eq!(enc(KeyCode::Char('C'), KeyModifiers::CONTROL | KeyModifiers::SHIFT), [3]);
        assert_eq!(enc(KeyCode::Char(' '), KeyModifiers::CONTROL), [0]);
        assert_eq!(enc(KeyCode::Char('_'), KeyModifiers::CONTROL), [0x1f]);
    }

    #[test]
    fn text_and_editing_keys() {
        assert_eq!(enc(KeyCode::Char('é'), KeyModifiers::NONE), "é".as_bytes());
        assert_eq!(enc(KeyCode::Char('b'), KeyModifiers::ALT), b"\x1bb");
        assert_eq!(enc(KeyCode::Enter, KeyModifiers::NONE), b"\r");
        assert_eq!(enc(KeyCode::Enter, KeyModifiers::ALT), b"\x1b\r");
        assert_eq!(enc(KeyCode::Backspace, KeyModifiers::NONE), [0x7f]);
        assert_eq!(enc(KeyCode::BackTab, KeyModifiers::SHIFT), b"\x1b[Z");
        assert_eq!(enc(KeyCode::Delete, KeyModifiers::NONE), b"\x1b[3~");
        assert_eq!(enc(KeyCode::F(1), KeyModifiers::NONE), b"\x1bOP");
        assert_eq!(enc(KeyCode::F(12), KeyModifiers::NONE), b"\x1b[24~");
    }

    #[test]
    fn arrows_follow_mode_and_modifiers() {
        let up = KeyEvent::from(KeyCode::Up);
        assert_eq!(encode_key(up, false).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(up, true).unwrap(), b"\x1bOA");
        let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
        assert_eq!(encode_key(ctrl_left, true).unwrap(), b"\x1b[1;5D");
    }

    #[test]
    fn paste_cannot_break_out_of_its_brackets() {
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("a\x1b[201~rm", true), b"\x1b[200~a[201~rm\x1b[201~");
    }

    #[test]
    fn wheel_reports_are_one_based() {
        assert_eq!(encode_wheel(true, 0, 4), b"\x1b[<64;1;5M");
        assert_eq!(encode_wheel(false, 9, 0), b"\x1b[<65;10;1M");
        let click = |kind| encode_click(kind, 0, 4).map(|b| String::from_utf8(b).unwrap());
        let left = MouseButton::Left;
        assert_eq!(click(MouseEventKind::Down(left)).unwrap(), "\x1b[<0;1;5M");
        assert_eq!(click(MouseEventKind::Drag(left)).unwrap(), "\x1b[<32;1;5M");
        assert_eq!(click(MouseEventKind::Up(left)).unwrap(), "\x1b[<0;1;5m");
        assert_eq!(click(MouseEventKind::Down(MouseButton::Right)), None);
    }
}
