use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

// ── TOML deserialization types ──────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
pub struct ConfigFile {
    #[serde(default)]
    pub keys: KeysSection,
    #[serde(default)]
    pub providers: ProvidersConfig,
    #[serde(default)]
    pub sessions: SessionsConfig,
}

#[derive(Debug, Default, Deserialize)]
pub struct SessionsConfig {
    #[serde(default)]
    pub backend: BackendKind,
}

/// What runs new sessions.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    #[default]
    Tmux,
    /// A background Herald process per session, without tmux.
    Native,
}

impl BackendKind {
    /// Apply the `HERALD_BACKEND` environment variable, which wins over the
    /// config file.
    pub fn with_override(self, value: Option<&str>) -> Self {
        match value {
            Some("native") => Self::Native,
            Some("tmux") => Self::Tmux,
            None | Some("") => self,
            Some(other) => {
                tracing::warn!("unknown HERALD_BACKEND '{}', ignoring it", other);
                self
            }
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ProvidersConfig {
    /// Default provider ID (e.g., "claude-code"). Used as the initial
    /// selection in the new session dialog.
    pub default: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct KeysSection {
    #[serde(default)]
    pub sidebar: SidebarSection,
    #[serde(default)]
    pub main_area: MainAreaSection,
    #[serde(default)]
    pub dialog: DialogSection,
    #[serde(default)]
    pub diff: DiffSection,
}

#[derive(Debug, Default, Deserialize)]
pub struct SidebarSection {
    pub quit: Option<OneOrMany>,
    pub new_session: Option<OneOrMany>,
    pub new_session_in: Option<OneOrMany>,
    pub move_down: Option<OneOrMany>,
    pub move_up: Option<OneOrMany>,
    pub select_session: Option<OneOrMany>,
    pub switch_to_main: Option<OneOrMany>,
    pub dismiss: Option<OneOrMany>,
    pub kill_session: Option<OneOrMany>,
    pub view_diff: Option<OneOrMany>,
    pub force_quit: Option<OneOrMany>,
}

#[derive(Debug, Default, Deserialize)]
pub struct MainAreaSection {
    pub return_to_sidebar: Option<OneOrMany>,
    pub new_session: Option<OneOrMany>,
    pub next_session: Option<OneOrMany>,
    pub previous_session: Option<OneOrMany>,
    pub insert_comments: Option<OneOrMany>,
    pub scroll_up: Option<OneOrMany>,
    pub scroll_down: Option<OneOrMany>,
}

#[derive(Debug, Default, Deserialize)]
pub struct DialogSection {
    pub close: Option<OneOrMany>,
    pub next_field: Option<OneOrMany>,
    pub submit: Option<OneOrMany>,
}

#[derive(Debug, Default, Deserialize)]
pub struct DiffSection {
    pub close: Option<OneOrMany>,
    pub move_down: Option<OneOrMany>,
    pub move_up: Option<OneOrMany>,
    pub page_down: Option<OneOrMany>,
    pub page_up: Option<OneOrMany>,
    pub next_file: Option<OneOrMany>,
    pub previous_file: Option<OneOrMany>,
    pub first_line: Option<OneOrMany>,
    pub last_line: Option<OneOrMany>,
    pub switch_scope: Option<OneOrMany>,
    pub refresh: Option<OneOrMany>,
    pub comment: Option<OneOrMany>,
    pub send_comments: Option<OneOrMany>,
    pub publish: Option<OneOrMany>,
}

/// Accepts either a single string or an array of strings in TOML.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    fn into_strings(self) -> Vec<String> {
        match self {
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        }
    }
}

// ── Runtime keybinding types ────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct KeyBindings {
    pub sidebar: SidebarKeys,
    pub main_area: MainAreaKeys,
    pub dialog: DialogKeys,
    pub diff: DiffKeys,
}

#[derive(Debug, Clone)]
pub struct SidebarKeys {
    pub quit: Vec<KeyEvent>,
    pub new_session: Vec<KeyEvent>,
    /// Choose the project and other options first.
    pub new_session_in: Vec<KeyEvent>,
    pub move_down: Vec<KeyEvent>,
    pub move_up: Vec<KeyEvent>,
    pub select_session: Vec<KeyEvent>,
    pub switch_to_main: Vec<KeyEvent>,
    pub dismiss: Vec<KeyEvent>,
    pub kill_session: Vec<KeyEvent>,
    pub view_diff: Vec<KeyEvent>,
    pub force_quit: Vec<KeyEvent>,
}

#[derive(Debug, Clone)]
pub struct MainAreaKeys {
    pub return_to_sidebar: Vec<KeyEvent>,
    pub new_session: Vec<KeyEvent>,
    /// These two also work in the sidebar.
    pub next_session: Vec<KeyEvent>,
    pub previous_session: Vec<KeyEvent>,
    /// Only taken from the session while there are comments for it.
    pub insert_comments: Vec<KeyEvent>,
    pub scroll_up: Vec<KeyEvent>,
    pub scroll_down: Vec<KeyEvent>,
}

#[derive(Debug, Clone)]
pub struct DialogKeys {
    pub close: Vec<KeyEvent>,
    pub next_field: Vec<KeyEvent>,
    pub submit: Vec<KeyEvent>,
}

#[derive(Debug, Clone)]
pub struct DiffKeys {
    pub close: Vec<KeyEvent>,
    pub move_down: Vec<KeyEvent>,
    pub move_up: Vec<KeyEvent>,
    pub page_down: Vec<KeyEvent>,
    pub page_up: Vec<KeyEvent>,
    pub next_file: Vec<KeyEvent>,
    pub previous_file: Vec<KeyEvent>,
    pub first_line: Vec<KeyEvent>,
    pub last_line: Vec<KeyEvent>,
    pub switch_scope: Vec<KeyEvent>,
    pub refresh: Vec<KeyEvent>,
    pub comment: Vec<KeyEvent>,
    pub send_comments: Vec<KeyEvent>,
    pub publish: Vec<KeyEvent>,
}

// ── Defaults ────────────────────────────────────────────────────────
//
// Where a web browser has a key for the same thing, that key comes first, since
// the first one is shown. Terminals keep Cmd for themselves, so it is Ctrl here.

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

impl Default for SidebarKeys {
    fn default() -> Self {
        Self {
            quit: vec![ctrl('q'), KeyEvent::from(KeyCode::Char('q'))],
            new_session: vec![ctrl('t'), KeyEvent::from(KeyCode::Char('n')), ctrl('\\')],
            new_session_in: vec![ctrl('n'), KeyEvent::from(KeyCode::Char('N'))],
            move_down: vec![
                KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            ],
            move_up: vec![
                KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE),
                KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            ],
            select_session: vec![KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)],
            switch_to_main: vec![KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)],
            dismiss: vec![KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE)],
            kill_session: vec![
                ctrl('w'),
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
                KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
            ],
            view_diff: vec![KeyEvent::from(KeyCode::Char('v'))],
            force_quit: vec![KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)],
        }
    }
}

impl Default for MainAreaKeys {
    fn default() -> Self {
        Self {
            return_to_sidebar: vec![KeyEvent::new(
                KeyCode::Char('g'),
                KeyModifiers::CONTROL,
            )],
            // Claude Code uses Ctrl+T too, to show or hide its task list, and
            // leaves Ctrl+\ unused. Ctrl+W is not here for closing a session,
            // because it deletes a word in the prompt.
            new_session: vec![ctrl('t'), ctrl('\\')],
            // Browsers on a Mac use Cmd+Shift+] and [, which with Option in
            // place of Cmd type these characters. Ctrl+Tab never gets here.
            next_session: vec![
                KeyEvent::new(KeyCode::Char('}'), KeyModifiers::ALT),
                KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL),
            ],
            previous_session: vec![
                KeyEvent::new(KeyCode::Char('{'), KeyModifiers::ALT),
                KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL),
            ],
            insert_comments: vec![KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)],
            scroll_up: vec![
                KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
                KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT),
            ],
            scroll_down: vec![
                KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
                KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT),
            ],
        }
    }
}

impl Default for DialogKeys {
    fn default() -> Self {
        Self {
            close: vec![KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)],
            next_field: vec![KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)],
            submit: vec![KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)],
        }
    }
}

impl Default for DiffKeys {
    fn default() -> Self {
        let keys = |codes: &[KeyCode]| codes.iter().map(|&c| KeyEvent::from(c)).collect();
        Self {
            close: keys(&[KeyCode::Esc, KeyCode::Char('q'), KeyCode::Char('v')]),
            move_down: keys(&[KeyCode::Char('j'), KeyCode::Down]),
            move_up: keys(&[KeyCode::Char('k'), KeyCode::Up]),
            page_down: keys(&[KeyCode::PageDown, KeyCode::Char(' ')]),
            page_up: keys(&[KeyCode::PageUp]),
            next_file: keys(&[KeyCode::Char('n')]),
            previous_file: keys(&[KeyCode::Char('p')]),
            first_line: keys(&[KeyCode::Char('g'), KeyCode::Home]),
            last_line: keys(&[KeyCode::Char('G'), KeyCode::End]),
            switch_scope: keys(&[KeyCode::Tab]),
            refresh: vec![ctrl('r'), KeyEvent::from(KeyCode::Char('r'))],
            comment: keys(&[KeyCode::Char('c')]),
            send_comments: keys(&[KeyCode::Char('s')]),
            publish: keys(&[KeyCode::Char('P')]),
        }
    }
}

// ── Key parsing ─────────────────────────────────────────────────────

/// Parse a key string like "ctrl+g", "shift+tab", "q" into a KeyEvent.
pub fn parse_key(s: &str) -> Result<KeyEvent, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty key string".to_string());
    }

    let parts: Vec<&str> = s.split('+').collect();
    let mut modifiers = KeyModifiers::NONE;

    for &part in &parts[..parts.len() - 1] {
        match part.to_lowercase().as_str() {
            "ctrl" | "c" => modifiers |= KeyModifiers::CONTROL,
            "shift" | "s" => modifiers |= KeyModifiers::SHIFT,
            "alt" | "a" => modifiers |= KeyModifiers::ALT,
            other => return Err(format!("unknown modifier: {}", other)),
        }
    }

    let key_part = parts.last().unwrap();
    let code = match key_part.to_lowercase().as_str() {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" | "bspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdown" | "pgdn" => KeyCode::PageDown,
        "space" => KeyCode::Char(' '),
        _ if key_part.len() == 1 => KeyCode::Char(key_part.chars().next().unwrap()),
        other => return Err(format!("unknown key: {}", other)),
    };

    Ok(KeyEvent::new(code, modifiers))
}

/// Format a KeyEvent for display (e.g., in status bar hints).
pub fn format_key(key: &KeyEvent) -> String {
    let mut text = String::new();
    if key.modifiers.contains(KeyModifiers::ALT) {
        text.push_str("Alt+");
    }
    if key.modifiers.contains(KeyModifiers::SHIFT) {
        text.push_str("Shift+");
    }
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        text.push('^');
    }

    let key_name = match key.code {
        KeyCode::Enter => "Enter".to_string(),
        KeyCode::Esc => "Esc".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::Backspace => "Bksp".to_string(),
        KeyCode::Delete => "Del".to_string(),
        KeyCode::Up => "Up".to_string(),
        KeyCode::Down => "Down".to_string(),
        KeyCode::Left => "Left".to_string(),
        KeyCode::Right => "Right".to_string(),
        KeyCode::Home => "Home".to_string(),
        KeyCode::End => "End".to_string(),
        KeyCode::PageUp => "PgUp".to_string(),
        KeyCode::PageDown => "PgDn".to_string(),
        KeyCode::Char(' ') => "Space".to_string(),
        KeyCode::Char(c) if ctrl => c.to_ascii_uppercase().to_string(),
        KeyCode::Char(c) => c.to_string(),
        _ => "?".to_string(),
    };

    text + &key_name
}

/// Check if a key event matches any of the configured bindings.
///
/// Terminals differ in when they report Shift, so an extra Shift is ignored.
/// Ctrl and Alt make it another key: Ctrl+N is not `n`.
pub fn key_matches(key: &KeyEvent, bindings: &[KeyEvent]) -> bool {
    bindings.iter().any(|b| {
        key_code(b) == key_code(key)
            && (key.modifiers == b.modifiers
                || key.modifiers == b.modifiers | KeyModifiers::SHIFT)
    })
}

/// Terminals send the same byte for Ctrl+\ and Ctrl+4, and so on up to 7, and
/// crossterm reports the digit.
fn key_code(key: &KeyEvent) -> KeyCode {
    match key.code {
        KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::CONTROL) => {
            KeyCode::Char(match c {
                '\\' => '4',
                ']' => '5',
                '^' => '6',
                '_' => '7',
                c => c,
            })
        }
        code => code,
    }
}

// ── Config loading ──────────────────────────────────────────────────

/// Parse a list of key strings, logging warnings for invalid ones.
fn parse_keys(strings: Vec<String>) -> Vec<KeyEvent> {
    strings
        .into_iter()
        .filter_map(|s| match parse_key(&s) {
            Ok(key) => Some(key),
            Err(e) => {
                tracing::warn!("invalid key binding '{}': {}", s, e);
                None
            }
        })
        .collect()
}

/// Parse an optional TOML field, falling back to defaults if absent or all invalid.
fn resolve(field: Option<OneOrMany>, defaults: Vec<KeyEvent>) -> Vec<KeyEvent> {
    match field {
        None => defaults,
        Some(val) => {
            let parsed = parse_keys(val.into_strings());
            if parsed.is_empty() {
                defaults
            } else {
                parsed
            }
        }
    }
}

/// Load full configuration from a TOML file, falling back to defaults.
pub fn load_config(path: &Path) -> (KeyBindings, ProvidersConfig, SessionsConfig) {
    let content = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(_) => return Default::default(),
    };

    let config: ConfigFile = match toml::from_str(&content) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("failed to parse {}: {}", path.display(), e);
            return Default::default();
        }
    };

    let providers = config.providers;
    let keybindings = resolve_keybindings(config.keys);
    (keybindings, providers, config.sessions)
}

/// Load keybindings from a TOML file, falling back to defaults.
#[cfg(test)]
pub fn load(path: &Path) -> KeyBindings {
    load_config(path).0
}

fn resolve_keybindings(keys: KeysSection) -> KeyBindings {
    let defaults = KeyBindings::default();
    let sb = keys.sidebar;
    let ma = keys.main_area;
    let dl = keys.dialog;
    let df = keys.diff;

    KeyBindings {
        sidebar: SidebarKeys {
            quit: resolve(sb.quit, defaults.sidebar.quit),
            new_session: resolve(sb.new_session, defaults.sidebar.new_session),
            new_session_in: resolve(sb.new_session_in, defaults.sidebar.new_session_in),
            move_down: resolve(sb.move_down, defaults.sidebar.move_down),
            move_up: resolve(sb.move_up, defaults.sidebar.move_up),
            select_session: resolve(sb.select_session, defaults.sidebar.select_session),
            switch_to_main: resolve(sb.switch_to_main, defaults.sidebar.switch_to_main),
            dismiss: resolve(sb.dismiss, defaults.sidebar.dismiss),
            kill_session: resolve(sb.kill_session, defaults.sidebar.kill_session),
            view_diff: resolve(sb.view_diff, defaults.sidebar.view_diff),
            force_quit: resolve(sb.force_quit, defaults.sidebar.force_quit),
        },
        main_area: MainAreaKeys {
            return_to_sidebar: resolve(
                ma.return_to_sidebar,
                defaults.main_area.return_to_sidebar,
            ),
            new_session: resolve(ma.new_session, defaults.main_area.new_session),
            next_session: resolve(ma.next_session, defaults.main_area.next_session),
            previous_session: resolve(
                ma.previous_session,
                defaults.main_area.previous_session,
            ),
            insert_comments: resolve(
                ma.insert_comments,
                defaults.main_area.insert_comments,
            ),
            scroll_up: resolve(ma.scroll_up, defaults.main_area.scroll_up),
            scroll_down: resolve(ma.scroll_down, defaults.main_area.scroll_down),
        },
        dialog: DialogKeys {
            close: resolve(dl.close, defaults.dialog.close),
            next_field: resolve(dl.next_field, defaults.dialog.next_field),
            submit: resolve(dl.submit, defaults.dialog.submit),
        },
        diff: DiffKeys {
            close: resolve(df.close, defaults.diff.close),
            move_down: resolve(df.move_down, defaults.diff.move_down),
            move_up: resolve(df.move_up, defaults.diff.move_up),
            page_down: resolve(df.page_down, defaults.diff.page_down),
            page_up: resolve(df.page_up, defaults.diff.page_up),
            next_file: resolve(df.next_file, defaults.diff.next_file),
            previous_file: resolve(df.previous_file, defaults.diff.previous_file),
            first_line: resolve(df.first_line, defaults.diff.first_line),
            last_line: resolve(df.last_line, defaults.diff.last_line),
            switch_scope: resolve(df.switch_scope, defaults.diff.switch_scope),
            refresh: resolve(df.refresh, defaults.diff.refresh),
            comment: resolve(df.comment, defaults.diff.comment),
            send_comments: resolve(df.send_comments, defaults.diff.send_comments),
            publish: resolve(df.publish, defaults.diff.publish),
        },
    }
}

// ── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // ── parse_key ──

    #[test]
    fn parse_plain_char() {
        let key = parse_key("q").unwrap();
        assert_eq!(key.code, KeyCode::Char('q'));
        assert_eq!(key.modifiers, KeyModifiers::NONE);
    }

    #[test]
    fn parse_named_keys() {
        assert_eq!(parse_key("enter").unwrap().code, KeyCode::Enter);
        assert_eq!(parse_key("esc").unwrap().code, KeyCode::Esc);
        assert_eq!(parse_key("tab").unwrap().code, KeyCode::Tab);
        assert_eq!(parse_key("backspace").unwrap().code, KeyCode::Backspace);
        assert_eq!(parse_key("delete").unwrap().code, KeyCode::Delete);
        assert_eq!(parse_key("up").unwrap().code, KeyCode::Up);
        assert_eq!(parse_key("down").unwrap().code, KeyCode::Down);
        assert_eq!(parse_key("space").unwrap().code, KeyCode::Char(' '));
        assert_eq!(parse_key("home").unwrap().code, KeyCode::Home);
        assert_eq!(parse_key("end").unwrap().code, KeyCode::End);
    }

    #[test]
    fn parse_ctrl_modifier() {
        let key = parse_key("ctrl+g").unwrap();
        assert_eq!(key.code, KeyCode::Char('g'));
        assert_eq!(key.modifiers, KeyModifiers::CONTROL);
    }

    #[test]
    fn parse_ctrl_shift() {
        let key = parse_key("ctrl+shift+a").unwrap();
        assert_eq!(key.code, KeyCode::Char('a'));
        assert!(key.modifiers.contains(KeyModifiers::CONTROL));
        assert!(key.modifiers.contains(KeyModifiers::SHIFT));
    }

    #[test]
    fn parse_modifier_case_insensitive() {
        // Modifier names are case-insensitive
        let k1 = parse_key("Ctrl+g").unwrap();
        let k2 = parse_key("ctrl+g").unwrap();
        assert_eq!(k1.code, k2.code);
        assert_eq!(k1.modifiers, k2.modifiers);
    }

    #[test]
    fn parse_named_key_case_insensitive() {
        let k1 = parse_key("Enter").unwrap();
        let k2 = parse_key("enter").unwrap();
        assert_eq!(k1.code, k2.code);
    }

    #[test]
    fn parse_char_preserves_case() {
        let k1 = parse_key("Q").unwrap();
        let k2 = parse_key("q").unwrap();
        assert_eq!(k1.code, KeyCode::Char('Q'));
        assert_eq!(k2.code, KeyCode::Char('q'));
    }

    #[test]
    fn parse_empty_errors() {
        assert!(parse_key("").is_err());
    }

    #[test]
    fn parse_unknown_key_errors() {
        assert!(parse_key("ctrl+").is_err());
        assert!(parse_key("unknownkey").is_err());
    }

    // ── format_key ──

    #[test]
    fn format_plain_char() {
        let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        assert_eq!(format_key(&key), "q");
    }

    #[test]
    fn format_ctrl_key() {
        let key = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(format_key(&key), "^G");
        assert_eq!(format_key(&parse_key("alt+}").unwrap()), "Alt+}");
    }

    #[test]
    fn format_named_key() {
        let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(format_key(&key), "Enter");
    }

    // ── key_matches ──

    #[test]
    fn matches_exact() {
        let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let bindings = vec![KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)];
        assert!(key_matches(&key, &bindings));
    }

    #[test]
    fn matches_modifier_superset() {
        // crossterm sometimes sends extra modifiers; contains() handles this
        let key = KeyEvent::new(
            KeyCode::Char('g'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        let bindings = vec![KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)];
        assert!(key_matches(&key, &bindings));
    }

    #[test]
    fn ctrl_and_alt_make_it_another_key() {
        let keys = SidebarKeys::default();
        assert!(!key_matches(&ctrl('n'), &keys.new_session));
        assert!(key_matches(&ctrl('n'), &keys.new_session_in));
        let page_down = KeyEvent::new(KeyCode::PageDown, KeyModifiers::CONTROL);
        assert!(!key_matches(&page_down, &MainAreaKeys::default().scroll_down));
    }

    #[test]
    fn no_match_different_key() {
        let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
        let bindings = vec![KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE)];
        assert!(!key_matches(&key, &bindings));
    }

    #[test]
    fn no_match_missing_modifier() {
        let key = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE);
        let bindings = vec![KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)];
        assert!(!key_matches(&key, &bindings));
    }

    #[test]
    fn matches_any_in_list() {
        let key = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        let bindings = vec![
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        ];
        assert!(key_matches(&key, &bindings));
    }

    // ── load ──

    #[test]
    fn load_missing_file_returns_defaults() {
        let kb = load(Path::new("/nonexistent/herald.toml"));
        assert_eq!(kb.sidebar.quit, SidebarKeys::default().quit);
    }

    #[test]
    fn load_empty_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("herald.toml");
        std::fs::write(&path, "").unwrap();
        let kb = load(&path);
        assert_eq!(kb.sidebar.quit[0].code, KeyCode::Char('q'));
        assert_eq!(kb.main_area.return_to_sidebar[0].code, KeyCode::Char('g'));
    }

    #[test]
    fn load_partial_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("herald.toml");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "[keys.sidebar]").unwrap();
        writeln!(f, "quit = \"Q\"").unwrap();
        writeln!(f, "[keys.main_area]").unwrap();
        writeln!(f, "return_to_sidebar = \"ctrl+b\"").unwrap();

        let kb = load(&path);
        // quit overridden to uppercase Q
        assert_eq!(kb.sidebar.quit[0].code, KeyCode::Char('Q'));
        // return_to_sidebar overridden to ctrl+b
        assert_eq!(kb.main_area.return_to_sidebar[0].code, KeyCode::Char('b'));
        assert!(kb.main_area.return_to_sidebar[0]
            .modifiers
            .contains(KeyModifiers::CONTROL));
        // Other defaults preserved
        assert_eq!(kb.sidebar.new_session, SidebarKeys::default().new_session);
    }

    #[test]
    fn load_array_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("herald.toml");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "[keys.sidebar]").unwrap();
        writeln!(f, "move_down = [\"j\", \"down\", \"ctrl+n\"]").unwrap();

        let kb = load(&path);
        assert_eq!(kb.sidebar.move_down.len(), 3);
        assert_eq!(kb.sidebar.move_down[0].code, KeyCode::Char('j'));
        assert_eq!(kb.sidebar.move_down[1].code, KeyCode::Down);
        assert_eq!(kb.sidebar.move_down[2].code, KeyCode::Char('n'));
        assert!(kb.sidebar.move_down[2]
            .modifiers
            .contains(KeyModifiers::CONTROL));
    }

    #[test]
    fn load_invalid_key_falls_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("herald.toml");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "[keys.sidebar]").unwrap();
        writeln!(f, "quit = \"not_a_real_key\"").unwrap();

        let kb = load(&path);
        // Invalid key → fallback to default
        assert_eq!(kb.sidebar.quit[0].code, KeyCode::Char('q'));
    }

    #[test]
    fn load_invalid_toml_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("herald.toml");
        std::fs::write(&path, "this is not valid toml {{{{").unwrap();
        let kb = load(&path);
        assert_eq!(kb.sidebar.quit[0].code, KeyCode::Char('q'));
    }

    #[test]
    fn backend_defaults_to_tmux_and_can_be_changed() {
        let parse = |s: &str| toml::from_str::<ConfigFile>(s).unwrap().sessions.backend;
        assert_eq!(parse(""), BackendKind::Tmux);
        assert_eq!(parse("[sessions]\nbackend = \"native\""), BackendKind::Native);

        let tmux = BackendKind::Tmux;
        assert_eq!(tmux.with_override(None), BackendKind::Tmux);
        assert_eq!(tmux.with_override(Some("native")), BackendKind::Native);
        assert_eq!(BackendKind::Native.with_override(Some("tmux")), BackendKind::Tmux);
        assert_eq!(BackendKind::Native.with_override(Some("typo")), BackendKind::Native);
    }

    #[test]
    fn ctrl_backslash_matches_what_terminals_send() {
        let sent = KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL);
        assert!(key_matches(&sent, &MainAreaKeys::default().new_session));
        assert!(key_matches(&sent, &[parse_key("ctrl+\\").unwrap()]));
        assert!(!key_matches(&KeyEvent::from(KeyCode::Char('4')), &MainAreaKeys::default().new_session));
        assert!(!key_matches(&KeyEvent::from(KeyCode::Char('4')), &[parse_key("\\").unwrap()]));
    }
}
