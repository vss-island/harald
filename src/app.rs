mod reply;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;
use tokio::sync::mpsc;

use crate::config::{self, DialogKeys, DiffKeys, KeyBindings, SidebarKeys};
use crate::diff::comment::{self, Comment};
use crate::diff::load::{self, LoadedDiff};
use crate::diff::publish;
use crate::diff::view::{DiffView, Move};
use crate::events::queue::AttentionQueue;
use crate::events::types::{HookEvent, HookEventName};
use crate::host::client::{HostClient, LinkState};
use crate::input::term_keys;
use crate::projects::{self, resolve_dir, Projects};
use crate::provider::registry::ProviderRegistry;
use crate::session::manager::SessionManager;
use crate::session::model::{Said, Session, SessionId, SessionStatus};
use crate::session::state_machine::{self, SessionEvent};
use crate::tui::dialogs::{DialogField, DialogKeyLabels, DialogTarget, NewSessionDialog, TextInput};
use crate::tui::layout::{self, Areas};
use crate::tui::main_area::{next_logo_change, HostedArea, MainArea};
use crate::tui::publish::{Progress, PublishDialog};
use crate::tui::reply::ReplyBox;
use crate::tui::sidebar::{Aside, ProjectGroup, Sidebar, SidebarTarget};
use crate::tui::status_bar::StatusBar;
use crate::tui::theme;

/// How long the user stops typing before keys count as commands again.
const TYPING_PAUSE: Duration = Duration::from_secs(1);

/// Which part of the UI has keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus {
    Sidebar,
    MainArea,
    Dialog,
    /// The changes of a session, drawn over the main area.
    Diff,
    /// The box to write to another session.
    Reply,
}

/// Resolved sidebar key action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarAction {
    Quit,
    NewSession,
    NewSessionIn,
    MoveDown,
    MoveUp,
    SelectSession,
    SwitchToMain,
    Dismiss,
    KillSession,
    ViewDiff,
    Reply,
    SetAside,
    ShowSetAside,
}

fn resolve_sidebar_action(key: &KeyEvent, kb: &SidebarKeys) -> Option<SidebarAction> {
    let bindings: &[(&[KeyEvent], SidebarAction)] = &[
        (&kb.force_quit, SidebarAction::Quit),
        (&kb.quit, SidebarAction::Quit),
        (&kb.new_session, SidebarAction::NewSession),
        (&kb.new_session_in, SidebarAction::NewSessionIn),
        (&kb.move_down, SidebarAction::MoveDown),
        (&kb.move_up, SidebarAction::MoveUp),
        (&kb.select_session, SidebarAction::SelectSession),
        (&kb.switch_to_main, SidebarAction::SwitchToMain),
        (&kb.dismiss, SidebarAction::Dismiss),
        (&kb.kill_session, SidebarAction::KillSession),
        (&kb.view_diff, SidebarAction::ViewDiff),
        (&kb.reply, SidebarAction::Reply),
        (&kb.set_aside, SidebarAction::SetAside),
        (&kb.show_set_aside, SidebarAction::ShowSetAside),
    ];
    bindings.iter()
        .find(|(keys, _)| config::key_matches(key, keys))
        .map(|(_, action)| *action)
}

/// Resolved diff view key action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffAction {
    Close,
    Move(Move),
    SwitchScope,
    Refresh,
    Comment,
    SendComments,
    Publish,
}

fn resolve_diff_action(key: &KeyEvent, dk: &DiffKeys) -> Option<DiffAction> {
    let bindings: &[(&[KeyEvent], DiffAction)] = &[
        (&dk.close, DiffAction::Close),
        (&dk.move_down, DiffAction::Move(Move::Lines(1))),
        (&dk.move_up, DiffAction::Move(Move::Lines(-1))),
        (&dk.page_down, DiffAction::Move(Move::Pages(1))),
        (&dk.page_up, DiffAction::Move(Move::Pages(-1))),
        (&dk.next_file, DiffAction::Move(Move::NextFile)),
        (&dk.previous_file, DiffAction::Move(Move::PreviousFile)),
        (&dk.first_line, DiffAction::Move(Move::Start)),
        (&dk.last_line, DiffAction::Move(Move::End)),
        (&dk.switch_scope, DiffAction::SwitchScope),
        (&dk.refresh, DiffAction::Refresh),
        (&dk.comment, DiffAction::Comment),
        (&dk.send_comments, DiffAction::SendComments),
        (&dk.publish, DiffAction::Publish),
    ];
    bindings.iter()
        .find(|(keys, _)| config::key_matches(key, keys))
        .map(|(_, action)| *action)
}

/// A session to start.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Launch {
    project: PathBuf,
    provider_id: String,
    worktree: bool,
    /// `None` to name it after its first message.
    name: Option<String>,
}

/// What clicking a hint in the status bar does.
#[derive(Debug, Clone, Copy)]
enum HintAction {
    /// The same as the key, whatever has the focus.
    Sidebar(KeyEvent),
    MainArea(KeyEvent),
    Diff(KeyEvent),
    /// Only the key does it, because a click is easily misplaced.
    KeyOnly,
}

/// Resolved dialog key action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogAction {
    Close,
    NextFieldOrComplete,
    Submit,
}

fn resolve_dialog_action(key: &KeyEvent, dk: &DialogKeys) -> Option<DialogAction> {
    let bindings: &[(&[KeyEvent], DialogAction)] = &[
        (&dk.close, DialogAction::Close),
        (&dk.next_field, DialogAction::NextFieldOrComplete),
        (&dk.submit, DialogAction::Submit),
    ];
    bindings.iter()
        .find(|(keys, _)| config::key_matches(key, keys))
        .map(|(_, action)| *action)
}

/// Central application state.
pub struct App {
    pub session_manager: SessionManager,
    pub attention_queue: AttentionQueue,
    pub active_session_id: Option<SessionId>,
    pub focus: Focus,
    /// The selected session's place in `session_ids`.
    pub sidebar_index: usize,
    /// Whether the sessions that are set aside are listed.
    show_set_aside: bool,
    pub dialog: NewSessionDialog,
    /// Where the focus was before the dialog opened.
    focus_before_dialog: Focus,
    /// Folders that sessions were started in.
    projects: Projects,
    /// Where the next session starts: the project of the last session the user
    /// opened, or at first the folder Harald was started in.
    project: PathBuf,
    /// Session to start, once the screen says so (processed in the event loop)
    pending_launch: Option<Launch>,
    /// Open while the focus is `Focus::Diff`.
    diff: Option<DiffView>,
    /// Drawn over the diff view.
    publish: Option<PublishDialog>,
    publish_runs: u64,
    /// Comments that were not sent before their diff view was closed.
    unsent_comments: HashMap<SessionId, Vec<Comment>>,
    /// Shown while the focus is `Focus::Reply`. It stays after that only until
    /// its message is sent.
    reply: Option<ReplyBox>,
    /// Messages that were not sent before their box was closed.
    reply_drafts: HashMap<SessionId, TextInput>,
    focus_before_reply: Focus,
    /// Since when the logo is on screen.
    logo_since: Option<Instant>,
    pub last_keypress: Instant,
    pub should_quit: bool,
    pub runtime_dir: PathBuf,
    /// Session ID pending kill (processed async in the event loop)
    pub pending_kill: Option<SessionId>,
    /// A session to kill once the user confirms it.
    confirming_kill: Option<SessionId>,
    /// When the user last typed after a session failed to start. What they type
    /// is meant for that session, so it must not work as commands here.
    typing_ahead: Option<Instant>,
    /// When a session last started, or the key for it was last pressed in a
    /// session. That key works again in the new session, so holding it down
    /// would start one after another.
    last_new_session: Option<Instant>,
    /// Shown in the status bar until the next key press.
    error: Option<String>,
    /// Channel for sending events into the main loop (used to spawn hook listeners)
    pub event_tx: Option<mpsc::UnboundedSender<crate::AppEvent>>,
    /// Receiver end — moved into the run_loop
    pub event_rx: mpsc::UnboundedReceiver<crate::AppEvent>,
    pub keybindings: KeyBindings,
    /// Where the active session is drawn, without its border.
    pane_area: Rect,
    /// The whole terminal.
    screen_area: Rect,
    /// The active session was told that the mouse button is down.
    mouse_held: bool,
    idle_threshold: Duration,
}

impl App {
    pub fn new(
        runtime_dir: PathBuf,
        keybindings: KeyBindings,
        registry: Arc<ProviderRegistry>,
    ) -> Self {
        // Create a dummy channel — main() will replace event_tx
        let (_tx, rx) = mpsc::unbounded_channel();
        Self {
            session_manager: SessionManager::new(runtime_dir.clone(), registry),
            attention_queue: AttentionQueue::new(),
            active_session_id: None,
            focus: Focus::Sidebar,
            sidebar_index: 0,
            show_set_aside: false,
            dialog: NewSessionDialog::default(),
            focus_before_dialog: Focus::Sidebar,
            projects: Projects::default(),
            project: std::env::current_dir().unwrap_or_default(),
            pending_launch: None,
            typing_ahead: None,
            last_new_session: None,
            diff: None,
            publish: None,
            publish_runs: 0,
            unsent_comments: HashMap::new(),
            reply: None,
            reply_drafts: HashMap::new(),
            focus_before_reply: Focus::Sidebar,
            logo_since: None,
            last_keypress: Instant::now(),
            should_quit: false,
            runtime_dir,
            pending_kill: None,
            confirming_kill: None,
            error: None,
            event_tx: None,
            event_rx: rx,
            keybindings,
            pane_area: Rect::default(),
            screen_area: Rect::default(),
            mouse_held: false,
            idle_threshold: Duration::from_secs(3),
        }
    }

    /// Process a hook event from a provider session.
    pub fn handle_hook_event(&mut self, mut event: HookEvent) {
        let session_id = event.session_id.clone();

        // Ignore events from sessions we don't manage (stale buffer events),
        // and late ones from sessions that have ended
        if self.session_manager.get(&session_id).is_none() || self.has_ended(&session_id) {
            return;
        }

        tracing::info!(
            session_id = %session_id,
            event = ?event.hook_event_name,
            tool = ?event.tool_name,
            "hook event received"
        );
        if event.is_idle_reminder() {
            return;
        }
        if event.asks_for_input() {
            // Only news if the session seemed to be working. Otherwise it is a
            // reminder, perhaps of a prompt the user has dismissed.
            let status = self.session_manager.get(&session_id).map(|s| &s.status);
            let working =
                matches!(status, Some(SessionStatus::Starting | SessionStatus::Running { .. }));
            if !working || self.attention_queue.get(&session_id).is_some() {
                return;
            }
            event.hook_event_name = HookEventName::PermissionRequest;
        }
        let brings_back = matches!(
            event.hook_event_name,
            HookEventName::UserPromptSubmit
                | HookEventName::PermissionRequest
                | HookEventName::PostToolUseFailure
                | HookEventName::Stop
                | HookEventName::StopFailure
        );
        if brings_back && self.is_set_aside(&session_id) {
            self.bring_back(&session_id);
        }
        let changed = self.attention_queue.process_event(&event);

        // Update session status via state machine
        let session_event = SessionEvent::Hook {
            name: event.hook_event_name.clone(),
            tool_name: event.tool_name.clone(),
            tool_use_id: event.tool_use_id.clone(),
        };
        if let Some(session) = self.session_manager.get_mut(&session_id) {
            if let Some(new_status) = state_machine::transition(
                &session.status,
                &session_event,
            ) {
                session.status = new_status;
            }
            if event.hook_event_name == HookEventName::PermissionRequest {
                session.asks = event.subject();
            }
        }

        if let Some(message) = &event.prompt {
            self.session_manager.first_message(&session_id, message);
            self.session_manager.set_last_said(&session_id, Said::new(true, message));
        }
        if let Some(message) = &event.last_assistant_message {
            self.session_manager.set_last_said(&session_id, Said::new(false, message));
        }

        // A finished tool call may have changed files.
        let may_change_files = matches!(
            event.hook_event_name,
            HookEventName::PostToolUse
                | HookEventName::PostToolUseFailure
                | HookEventName::Stop
                | HookEventName::StopFailure
        );
        if may_change_files && self.diff.as_ref().is_some_and(|v| v.session_id == session_id) {
            self.load_diff();
        }

        // Auto-switch to highest priority session if user is idle
        if changed {
            self.try_auto_switch();
        }
    }

    /// The connection to the active session's background process.
    pub fn active_hosted(&self) -> Option<&HostClient> {
        self.session_manager.hosted(self.active_session_id.as_ref()?)
    }

    /// Whether the session's program is known to have ended.
    ///
    /// The status does not tell, because dismissing a finished turn also sets
    /// it to stopped.
    fn has_ended(&self, id: &SessionId) -> bool {
        self.session_manager
            .hosted(id)
            .is_some_and(|client| client.state() != LinkState::Running)
    }

    /// Fit sessions to a terminal of this size.
    pub fn set_terminal_size(&mut self, area: Rect) {
        self.screen_area = area;
        self.pane_area = crate::tui::main_area::inner_area(content_area(area));
        if let Some(view) = &mut self.diff {
            view.set_height(self.pane_area.height);
        }
        self.session_manager.set_pane_size(self.pane_area.width, self.pane_area.height);
    }

    /// A session has new output or has ended.
    ///
    /// Returns whether the screen needs drawing.
    pub fn handle_session_update(&mut self, id: &SessionId) -> bool {
        let ended = self.has_ended(id);
        let mut status_changed = false;
        if ended {
            // Nobody can answer it any more.
            status_changed = self.attention_queue.remove(id);
            let in_a_turn = self.session_manager.get(id).is_some_and(|s| s.status.is_in_a_turn());
            if in_a_turn && self.is_set_aside(id) {
                self.bring_back(id);
            }
            if let Some(session) = self.session_manager.get_mut(id) {
                if !matches!(session.status, SessionStatus::Stopped) {
                    if let Some(status) =
                        state_machine::transition(&session.status, &SessionEvent::ProcessExited)
                    {
                        session.status = status;
                        status_changed = true;
                    }
                }
            }
        }
        status_changed || self.active_session_id.as_ref() == Some(id)
    }

    /// Scroll the active session; positive goes back in history.
    fn scroll(&mut self, lines: i16) {
        if let Some(client) = self.active_hosted() {
            client.screen().scroll(lines as i32);
        }
    }

    /// Where the terminal cursor belongs, if a session wants it shown.
    pub fn cursor_position(&self) -> Option<(u16, u16)> {
        if self.focus != Focus::MainArea {
            return None;
        }
        let (x, y) = self.active_hosted()?.screen().cursor()?;
        (x < self.pane_area.width && y < self.pane_area.height)
            .then_some((self.pane_area.x + x, self.pane_area.y + y))
    }

    /// Whether to ignore input, because the user is still writing to a session
    /// that did not start. That ends with a pause.
    fn is_typing_ahead(&mut self) -> bool {
        let now = Instant::now();
        let ignore = self.typing_ahead.is_some_and(|last| now - last < TYPING_PAUSE);
        self.typing_ahead = ignore.then_some(now);
        ignore
    }

    /// Handle pasted text.
    pub fn handle_paste(&mut self, text: &str) {
        if self.is_typing_ahead() {
            return;
        }
        self.last_keypress = Instant::now();
        if self.confirming_kill.take().is_some() {
            return;
        }
        match self.focus {
            Focus::Sidebar => {}
            Focus::Reply => self.paste_into_reply(text),
            Focus::Diff => {
                if let Some(dialog) = &mut self.publish {
                    if matches!(dialog.progress, Progress::Editing) {
                        paste_into_field(&mut dialog.title, text);
                    }
                } else if let Some(input) = self.diff.as_mut().and_then(|v| v.comment_input()) {
                    paste_into_field(input, text);
                }
            }
            Focus::Dialog => {
                if let Some(input) = self.dialog.active_input() {
                    paste_into_field(input, text);
                    self.search_projects();
                }
            }
            Focus::MainArea => {
                if let Some(client) = self.active_hosted() {
                    let bracketed = {
                        let mut screen = client.screen();
                        screen.scroll_to_bottom();
                        screen.bracketed_paste()
                    };
                    client.send_input(term_keys::encode_paste(text, bracketed));
                }
            }
        }
    }

    /// Handle a keyboard event.
    ///
    /// When main area is focused, keys go to the session, except the few that
    /// Harald uses itself.
    /// When sidebar is focused, keys control harald (n/x/q/j/k/Enter/etc).
    /// Ctrl-C only quits harald from the sidebar — in the main area it goes to Claude.
    pub async fn handle_key(&mut self, key: KeyEvent) {
        if self.is_typing_ahead() {
            return;
        }
        self.note_seen();
        self.error = None;
        self.last_keypress = Instant::now();
        if let Some(id) = self.confirming_kill.take() {
            // Any other key only answers the question.
            if key.code == KeyCode::Char('y') && key.modifiers.is_empty() {
                self.pending_kill = Some(id);
            }
            return;
        }

        match self.focus {
            Focus::MainArea => self.handle_main_area_key(key),
            Focus::Dialog => self.handle_dialog_key(key),
            Focus::Diff => self.handle_diff_key(key),
            Focus::Reply => self.handle_reply_key(key),
            Focus::Sidebar => self.handle_sidebar_key(key),
        }
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        let Some(action) = resolve_sidebar_action(&key, &self.keybindings.sidebar) else {
            // Nothing is typed here, so the number is enough.
            let key = match key.code {
                KeyCode::Char('1'..='9') if key.modifiers.is_empty() => KeyEvent::new(key.code, KeyModifiers::ALT),
                _ => key,
            };
            self.switch_session(&key);
            return;
        };
        match action {
            SidebarAction::Quit => {
                self.should_quit = true;
            }
            SidebarAction::NewSession => self.new_session(),
            SidebarAction::NewSessionIn => self.open_new_session_dialog(),
            SidebarAction::MoveDown => {
                let count = self.session_ids().len();
                if count > 0 {
                    self.sidebar_index = (self.sidebar_index + 1) % count;
                    self.use_selected_project();
                }
            }
            SidebarAction::MoveUp => {
                let count = self.session_ids().len();
                if count > 0 {
                    self.sidebar_index = (self.sidebar_index + count - 1) % count;
                    self.use_selected_project();
                }
            }
            SidebarAction::SelectSession => {
                if let Some(id) = self.session_ids().get(self.sidebar_index).cloned() {
                    self.open_session(id);
                }
            }
            SidebarAction::SwitchToMain => {
                if self.active_session_id.is_some() {
                    self.focus = Focus::MainArea;
                }
            }
            SidebarAction::Dismiss => {
                if let Some(id) = self.session_ids().get(self.sidebar_index).cloned() {
                    if let Some(session) = self.session_manager.get_mut(&id) {
                        if let Some(new_status) = state_machine::transition(
                            &session.status,
                            &SessionEvent::UserDismiss,
                        ) {
                            session.status = new_status;
                        }
                    }
                    self.attention_queue.dismiss_completion(&id);
                    self.attention_queue.dismiss_error(&id);
                }
            }
            SidebarAction::KillSession => {
                // Always ask: this cannot be undone, and people press Ctrl+W
                // out of habit, because it deletes a word in Claude Code.
                self.confirming_kill = self.session_ids().get(self.sidebar_index).cloned();
            }
            SidebarAction::ViewDiff => self.open_diff(),
            SidebarAction::Reply => self.reply_to_selected(),
            SidebarAction::SetAside => self.toggle_selected_aside(),
            SidebarAction::ShowSetAside => self.toggle_show_set_aside(),
        }
    }

    /// Set the selected session aside and go on with the next one, or bring it
    /// back if it is set aside.
    fn toggle_selected_aside(&mut self) {
        let Some(id) = self.session_ids().get(self.sidebar_index).cloned() else { return };
        if self.is_set_aside(&id) {
            self.bring_back(&id);
            return;
        }
        // What a session waits for is not known after a restart, so one that
        // waits for an answer must be in the list then. The status does not
        // tell once the user has dismissed the prompt.
        let waits = self.attention_queue.get(&id).is_some_and(|entry| entry.waits_for_answer())
            || self.session_manager.get(&id).is_some_and(|s| s.status.waits_for_answer());
        self.session_manager.set_aside(&id, true, !waits);
        // The user has seen what it had to say. A prompt still counts, because
        // the session can't go on without an answer.
        self.attention_queue.dismiss_completion(&id);
        self.attention_queue.dismiss_error(&id);
        self.attention_queue.mark_seen(&id);

        let open = self.open_session_ids();
        self.sidebar_index = self.sidebar_index.min(open.len().saturating_sub(1));
        if self.active_session_id.as_ref() == Some(&id) {
            self.active_session_id = open.get(self.sidebar_index).cloned();
        }
        self.use_selected_project();
    }

    fn is_set_aside(&self, id: &SessionId) -> bool {
        self.session_manager.get(id).is_some_and(|s| s.set_aside.is_some())
    }

    fn bring_back(&mut self, id: &SessionId) {
        self.keep_selection(|app| app.session_manager.set_aside(id, false, true));
    }

    fn toggle_show_set_aside(&mut self) {
        self.keep_selection(|app| app.show_set_aside = !app.show_set_aside);
        self.use_selected_project();
    }

    /// Do something that changes the list, with the same session selected
    /// after it if that is still listed.
    fn keep_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let selected = self.session_ids().get(self.sidebar_index).cloned();
        change(self);
        let ids = self.session_ids();
        self.sidebar_index = selected
            .and_then(|id| ids.iter().position(|other| *other == id))
            .unwrap_or(self.sidebar_index.min(ids.len().saturating_sub(1)));
    }

    /// Open another session if the key asks for one, the way browsers switch
    /// tabs: the next, the previous, or one by number, where 9 is the last.
    fn switch_session(&mut self, key: &KeyEvent) -> bool {
        let keys = &self.keybindings.main_area;
        // The ones set aside are out of the way here too.
        let ids = self.open_session_ids();
        let count = ids.len();
        let current = match self.focus {
            Focus::MainArea => ids.iter().position(|id| Some(id) == self.active_session_id.as_ref()),
            _ => Some(self.sidebar_index).filter(|&i| i < count),
        };
        let index = if config::key_matches(key, &keys.next_session) {
            current.map_or(0, |i| (i + 1) % count.max(1))
        } else if config::key_matches(key, &keys.previous_session) {
            current.map_or(count.saturating_sub(1), |i| (i + count - 1) % count)
        } else {
            match key.code {
                KeyCode::Char('9') if key.modifiers == KeyModifiers::ALT => count.saturating_sub(1),
                KeyCode::Char(c @ '1'..='8') if key.modifiers == KeyModifiers::ALT => {
                    c as usize - '1' as usize
                }
                _ => return false,
            }
        };
        if let Some(id) = ids.get(index).cloned() {
            if self.focus != Focus::MainArea || self.active_session_id.as_ref() != Some(&id) {
                self.open_session(id);
            }
        }
        true
    }

    /// Show a session, and make its project the one for new sessions.
    fn open_session(&mut self, id: SessionId) {
        self.active_session_id = Some(id);
        self.select_active_session();
        self.use_selected_project();
        self.focus = Focus::MainArea;
    }

    /// Start new sessions where the selected session works.
    fn use_selected_project(&mut self) {
        let id = self.session_ids().get(self.sidebar_index).cloned();
        if let Some(session) = id.and_then(|id| self.session_manager.get(&id)) {
            if session.working_dir.is_dir() {
                self.project = session.working_dir.clone();
            }
        }
    }

    /// Remember projects in this file, and choose the one to start with.
    pub fn load_projects(&mut self, file: PathBuf) {
        self.projects = Projects::load(file);
        // Harald may be started from anywhere, such as the home folder.
        if self.project.ancestors().any(|dir| dir.join(".git").exists()) {
            return;
        }
        if let Some(recent) = self.projects.iter().find(|p| p.path.is_dir()) {
            self.project = recent.path.clone();
        }
    }

    /// Start a session in the current project, the way the last one there was
    /// started.
    pub fn new_session(&mut self) {
        let index = self.session_manager.default_provider_index();
        self.pending_launch = Some(Launch {
            project: self.project.clone(),
            provider_id: self.session_manager.provider_id_at(index).unwrap_or_default(),
            worktree: self.projects.get(&self.project).is_some_and(|p| p.worktree),
            name: None,
        });
    }

    /// Let the user choose where and how to start a session.
    pub fn open_new_session_dialog(&mut self) {
        self.projects.reload();
        let mut known: Vec<PathBuf> = vec![self.project.clone()];
        let sessions = self.session_manager.sessions().map(|s| &s.working_dir);
        for path in self.projects.iter().map(|p| &p.path).chain(sessions) {
            if !known.contains(path) && path.is_dir() {
                known.push(path.clone());
            }
        }
        let keys = &self.keybindings.dialog;
        self.dialog.key_labels = DialogKeyLabels {
            submit: config::format_key(&keys.submit[0]),
            next_field: config::format_key(&keys.next_field[0]),
            close: config::format_key(&keys.close[0]),
        };
        self.dialog.open(known, &self.project);
        self.dialog.provider_names = self.session_manager.provider_names();
        self.dialog.provider_index = self.session_manager.default_provider_index();
        self.dialog_project_changed();
        if self.focus != Focus::Dialog {
            self.focus_before_dialog = self.focus;
        }
        self.focus = Focus::Dialog;
    }

    fn close_dialog(&mut self) {
        self.dialog.visible = false;
        self.focus = self.focus_before_dialog;
    }

    /// Offer what is possible in the highlighted project, and choose what was
    /// used there last.
    fn dialog_project_changed(&mut self) {
        let Some(project) = self.dialog.project().cloned() else {
            self.dialog.worktree_available = false;
            self.dialog.use_worktree = false;
            return;
        };
        self.dialog.worktree_available =
            crate::worktree::WorktreeManager::can_create_worktree_sync(&project);
        self.dialog.set_worktree(self.projects.get(&project).is_some_and(|p| p.worktree));
    }

    /// Do something that may highlight another project.
    fn change_dialog_project(&mut self, change: impl FnOnce(&mut NewSessionDialog)) {
        let before = self.dialog.project().cloned();
        change(&mut self.dialog);
        if self.dialog.project() != before.as_ref() {
            self.dialog_project_changed();
        }
    }

    /// The text of a field in the dialog changed.
    fn search_projects(&mut self) {
        if self.dialog.active_field == DialogField::Project {
            self.change_dialog_project(NewSessionDialog::update_choices);
        }
    }

    fn submit_dialog(&mut self) {
        let Some(project) = self.dialog.project().cloned() else {
            self.error = Some(match resolve_dir(&self.dialog.query.text) {
                Ok(_) => "Choose a project".to_string(),
                Err(e) => e.to_string(),
            });
            self.dialog.active_field = DialogField::Project;
            return;
        };
        let name = self.dialog.name.text.trim();
        let index = self.dialog.provider_index;
        self.dialog.starting = true;
        self.pending_launch = Some(Launch {
            project,
            provider_id: self.session_manager.provider_id_at(index).unwrap_or_default(),
            worktree: self.dialog.use_worktree,
            name: (!name.is_empty()).then(|| name.to_string()),
        });
    }

    pub fn has_pending_launch(&self) -> bool {
        self.pending_launch.is_some()
    }

    /// Start the session that was asked for.
    pub async fn process_pending_launch(&mut self) {
        let Some(launch) = self.pending_launch.take() else { return };
        tracing::info!(?launch, "launching new session");
        self.dialog.starting = false;
        let launched = if launch.project.is_dir() {
            let name = launch.name.as_deref();
            self.session_manager
                .launch(name, &launch.project, &launch.provider_id, launch.worktree)
                .await
        } else {
            Err(anyhow::anyhow!("Not a directory: {:?}", launch.project))
        };
        let id = match launched {
            Ok(id) => id,
            Err(e) => {
                tracing::error!("failed to launch session: {:#}", e);
                // One line, because git explains itself on several.
                let message = format!("{e:#}").replace('\n', " ");
                self.error = Some(format!("Not started: {message}"));
                self.typing_ahead = Some(Instant::now());
                return;
            }
        };
        tracing::info!(session_id = %id, "session launched");
        if let Some(tx) = &self.event_tx {
            crate::spawn_hook_listener(&self.runtime_dir, &id, tx.clone());
        }
        if let Err(e) = self.projects.record(&launch.project, launch.worktree) {
            tracing::warn!("could not remember the project: {e:#}");
        }
        self.dialog.visible = false;
        self.open_session(id);
        // Keys pressed while it started are handled after this.
        self.last_new_session = Some(Instant::now());
    }

    /// Show what the selected session has changed.
    fn open_diff(&mut self) {
        let Some(id) = self.session_ids().get(self.sidebar_index).cloned() else {
            return;
        };
        let Some(session) = self.session_manager.get(&id) else {
            return;
        };
        let comments = self.unsent_comments.remove(&id).unwrap_or_default();
        let mut view = DiffView::new(id, session.nickname.clone(), comments);
        view.set_height(self.pane_area.height);
        self.diff = Some(view);
        self.focus = Focus::Diff;
        self.load_diff();
    }

    /// Load the open diff view's changes in the background.
    fn load_diff(&mut self) {
        let (Some(view), Some(tx)) = (&mut self.diff, &self.event_tx) else {
            return;
        };
        let Some(session) = self.session_manager.get(&view.session_id) else {
            return;
        };
        let Some(request) = view.begin_load() else {
            return;
        };
        let dir = session.worktree_path.clone().unwrap_or_else(|| session.working_dir.clone());
        let source = session.repo_path.clone();
        let (scope, id, tx) = (view.scope(), view.session_id.clone(), tx.clone());
        tokio::spawn(async move {
            let result = load::load(&dir, source.as_deref(), scope)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(crate::AppEvent::Diff { id, request, result });
        });
    }

    pub fn handle_diff_loaded(
        &mut self,
        id: &SessionId,
        request: u64,
        result: Result<LoadedDiff, String>,
    ) {
        let reload = match &mut self.diff {
            Some(view) if view.session_id == *id => view.finish_load(request, result),
            _ => false,
        };
        if reload {
            self.load_diff();
        }
    }

    /// Close the diff view, keeping comments for when it opens again.
    fn close_diff(&mut self) {
        if let Some(view) = self.diff.take() {
            let id = view.session_id.clone();
            let comments = view.into_comments();
            if !comments.is_empty() {
                self.unsent_comments.insert(id, comments);
            }
        }
    }

    /// Open the session that the comments are for.
    ///
    /// They are not inserted yet. The session may be asking a question, which
    /// the text could answer, and only the user can reliably see that.
    fn send_comments(&mut self) {
        let Some(view) = &self.diff else { return };
        if view.comments().is_empty() {
            self.error = Some("No comments to send".to_string());
            return;
        }
        let id = view.session_id.clone();
        self.close_diff();
        self.active_session_id = Some(id);
        self.focus = Focus::MainArea;
    }

    /// Comments waiting to be inserted into the session on screen.
    fn waiting_comments(&self) -> &[Comment] {
        let id = self.active_session_id.as_ref();
        id.and_then(|id| self.unsent_comments.get(id)).map_or(&[], Vec::as_slice)
    }

    /// Put the comments in the prompt of the session on screen, for the user to
    /// look over and submit.
    fn insert_comments(&mut self) {
        let Some(id) = self.active_session_id.clone() else { return };
        let prompt = comment::to_prompt(self.waiting_comments());
        match self.insert_prompt(&id, &prompt) {
            Ok(()) => {
                self.unsent_comments.remove(&id);
            }
            Err(e) => self.error = Some(format!("Not inserted: {e:#}")),
        }
    }

    /// Paste text into a session without submitting it.
    fn insert_prompt(&mut self, id: &SessionId, text: &str) -> anyhow::Result<()> {
        if self.has_ended(id) {
            anyhow::bail!("the session has ended");
        }
        let client = self.session_manager.hosted(id).context("the session is gone")?;
        let mut screen = client.screen();
        // Without this mode, each line break would submit what came before.
        if !screen.bracketed_paste() {
            anyhow::bail!("the session is not ready");
        }
        screen.scroll_to_bottom();
        client.send_input(term_keys::encode_paste(text, true));
        Ok(())
    }

    /// Ask how to publish the changes on screen.
    fn open_publish(&mut self) {
        let Some(id) = self.diff.as_ref().map(|v| v.session_id.clone()) else { return };
        let Some(session) = self.session_manager.get(&id) else { return };
        let suggestion = match session.prompt.trim() {
            "" => &session.nickname,
            prompt => prompt,
        };
        let busy = matches!(session.status, SessionStatus::Running { .. });
        self.publish = Some(PublishDialog::new(id, suggestion, busy));
        self.load_diff();
    }

    /// Find out what publishing would do, to show it first.
    fn check_publish(&mut self) {
        let (Some(dialog), Some(tx)) = (&mut self.publish, &self.event_tx) else { return };
        let title = dialog.title.text.trim().to_string();
        if title.is_empty() {
            self.error = Some("The commit needs a title".to_string());
            return;
        }
        let Some(session) = self.session_manager.get(&dialog.session_id) else { return };
        let dir = session.worktree_path.clone().unwrap_or_else(|| session.working_dir.clone());
        self.publish_runs += 1;
        let (step, tx, run) = (dialog.step(), tx.clone(), self.publish_runs);
        let task = tokio::spawn(async move {
            let result =
                publish::prepare(&dir, &title, step).await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(crate::AppEvent::PublishPlanned { run, result });
        });
        dialog.run = run;
        dialog.progress = Progress::Checking(task.abort_handle());
    }

    pub fn handle_publish_planned(&mut self, run: u64, result: Result<publish::Plan, String>) {
        if let Some(dialog) = self.publish.as_mut().filter(|d| d.run == run) {
            dialog.progress = match result {
                Ok(plan) => Progress::Confirming(plan),
                Err(message) => Progress::Done(Err(message)),
            };
        }
    }

    fn start_publish(&mut self, plan: publish::Plan) {
        let (Some(dialog), Some(tx)) = (&mut self.publish, &self.event_tx) else { return };
        let session = self.session_manager.get(&dialog.session_id);
        let source = session.and_then(|s| s.repo_path.clone());
        self.publish_runs += 1;
        let (tx, run, log) = (tx.clone(), self.publish_runs, publish::Log::default());
        let task_log = log.clone();
        let task = tokio::spawn(async move {
            let result = publish::publish(&plan, source.as_deref(), &task_log).await;
            let done = task_log.lock().unwrap().join("\n");
            let result = match result {
                Ok(()) => Ok(done),
                Err(e) => Err(format!("{done}\n{e:#}").trim().to_string()),
            };
            let _ = tx.send(crate::AppEvent::Published { run, result });
        });
        dialog.run = run;
        dialog.progress = Progress::Working(task.abort_handle(), log);
    }

    pub fn handle_published(&mut self, run: u64, result: Result<String, String>) {
        if let Some(dialog) = self.publish.as_mut().filter(|d| d.run == run) {
            dialog.progress = Progress::Done(result);
            self.load_diff();
        }
    }

    fn handle_publish_key(&mut self, key: KeyEvent) {
        let Some(dialog) = &mut self.publish else { return };
        match (&dialog.progress, key.code) {
            (Progress::Working(..), KeyCode::Esc) => {
                dialog.stop();
                // A result that is already on its way must not replace that.
                dialog.run = 0;
            }
            (_, KeyCode::Esc) | (Progress::Done(_), KeyCode::Enter) => {
                self.publish = None;
                self.load_diff();
            }
            (Progress::Editing, KeyCode::Enter) => self.check_publish(),
            (Progress::Confirming(plan), KeyCode::Enter) => {
                let plan = plan.clone();
                self.start_publish(plan);
            }
            (Progress::Editing, KeyCode::Down | KeyCode::Tab) => dialog.next_step(),
            (Progress::Editing, KeyCode::Up | KeyCode::BackTab) => dialog.previous_step(),
            (Progress::Editing, _) => edit_text(&mut dialog.title, &key),
            _ => {}
        }
    }

    fn handle_diff_key(&mut self, key: KeyEvent) {
        if self.publish.is_some() {
            return self.handle_publish_key(key);
        }
        if let Some(input) = self.diff.as_mut().and_then(|v| v.comment_input()) {
            let save = match key.code {
                KeyCode::Enter => true,
                KeyCode::Esc => false,
                _ => return edit_text(input, &key),
            };
            if let Some(view) = &mut self.diff {
                view.finish_comment(save);
            }
            return;
        }
        let Some(action) = resolve_diff_action(&key, &self.keybindings.diff) else {
            return;
        };
        let Some(view) = &mut self.diff else {
            return;
        };
        match action {
            DiffAction::Close => {
                self.close_diff();
                self.focus = Focus::Sidebar;
            }
            DiffAction::Comment => {
                if !view.start_comment() {
                    self.error = Some("Choose a line or a file to comment on".to_string());
                }
            }
            DiffAction::SendComments => self.send_comments(),
            DiffAction::Publish => self.open_publish(),
            DiffAction::Move(step) => view.move_cursor(step),
            DiffAction::SwitchScope => {
                view.toggle_scope();
                self.load_diff();
            }
            DiffAction::Refresh => self.load_diff(),
        }
    }

    /// Handle a mouse event.
    pub async fn handle_mouse(&mut self, mouse: MouseEvent) {
        let at = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                self.note_seen();
                let error = self.error.take().is_some() | self.confirming_kill.take().is_some();
                self.last_keypress = Instant::now();
                let status = layout::split(self.screen_area).status;
                // An error or question covers the hints. Clicking it only dismisses it.
                if !(error && status.contains(at)) {
                    self.click(at, mouse).await;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
                if self.mouse_held =>
            {
                self.pass_click_on(mouse);
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => self.wheel(mouse),
            _ => {}
        }
    }

    async fn click(&mut self, at: Position, mouse: MouseEvent) {
        if self.focus == Focus::Dialog {
            return self.click_dialog(at);
        }
        let Areas { content, sidebar, status } = layout::split(self.screen_area);
        if let Some(dialog) = &mut self.publish {
            // Nothing else until it is closed.
            if let Some(code) = dialog.click(content, at) {
                self.handle_publish_key(code.into());
            }
            return;
        }
        if self.focus == Focus::Reply {
            let target = self.with_sidebar(|widget| widget.target_at(sidebar, at));
            if let Some(SidebarTarget::Session(index)) = target {
                if let Some(id) = self.session_ids().get(index).cloned() {
                    self.reply_to(id);
                }
            } else if let Some(code) = self.reply_view().and_then(|v| v.click(content, at)) {
                self.handle_reply_key(code.into());
            }
            return;
        }
        if sidebar.contains(at) {
            match self.with_sidebar(|sidebar_widget| sidebar_widget.target_at(sidebar, at)) {
                Some(SidebarTarget::Session(index)) => {
                    if let Some(id) = self.session_ids().get(index).cloned() {
                        self.leave_diff();
                        self.open_session(id);
                    }
                }
                Some(SidebarTarget::Group(index)) => {
                    if let Some((project, _)) = self.projects_with_sessions().into_iter().nth(index)
                    {
                        self.leave_diff();
                        self.project = project;
                        self.new_session();
                    }
                }
                Some(SidebarTarget::Aside) => self.toggle_show_set_aside(),
                Some(SidebarTarget::Button) => {
                    self.leave_diff();
                    self.open_new_session_dialog();
                }
                None => {}
            }
        } else if status.contains(at) {
            let action = self
                .with_status_bar(|bar| bar.hint_at(at.x - status.x, status.width))
                .and_then(|index| self.hints().get(index).map(|(_, action)| *action));
            match action {
                Some(HintAction::Sidebar(key)) => {
                    if self.focus == Focus::MainArea {
                        // The user means the session they are looking at.
                        self.select_active_session();
                    }
                    self.handle_sidebar_key(key);
                }
                Some(HintAction::MainArea(key)) if self.focus == Focus::MainArea => {
                    self.handle_main_area_key(key);
                }
                Some(HintAction::Diff(key)) => {
                    // Not a key for the comment being written.
                    if let Some(view) = &mut self.diff {
                        view.finish_comment(true);
                    }
                    self.handle_diff_key(key);
                }
                Some(HintAction::MainArea(_) | HintAction::KeyOnly) | None => {}
            }
        } else if self.pane_area.contains(at) {
            if let Some(view) = &mut self.diff {
                view.click(at.y - self.pane_area.y);
            } else if self.focus == Focus::MainArea {
                self.pass_click_on(mouse);
            } else if self.active_session_id.is_some() {
                self.focus = Focus::MainArea;
            }
        }
    }

    /// Close the diff view, if it is open, keeping what the user wrote.
    fn leave_diff(&mut self) {
        if let Some(view) = &mut self.diff {
            view.finish_comment(true);
            self.close_diff();
            self.focus = Focus::Sidebar;
        }
    }

    /// Tell the active session about the mouse button, if it wants to know.
    fn pass_click_on(&mut self, mouse: MouseEvent) {
        self.mouse_held = matches!(mouse.kind, MouseEventKind::Down(_) | MouseEventKind::Drag(_));
        let Some(client) = self.active_hosted() else { return };
        let area = self.pane_area;
        let col = mouse.column.clamp(area.x, area.right().saturating_sub(1).max(area.x)) - area.x;
        let row = mouse.row.clamp(area.y, area.bottom().saturating_sub(1).max(area.y)) - area.y;
        let wanted = {
            let screen = client.screen();
            screen.wants_mouse()
                && (screen.wants_drag() || !matches!(mouse.kind, MouseEventKind::Drag(_)))
        };
        if let Some(input) = term_keys::encode_click(mouse.kind, col, row).filter(|_| wanted) {
            client.send_input(input);
        }
    }

    fn click_dialog(&mut self, at: Position) {
        let Some(target) = self.dialog.target_at(self.screen_area, at) else { return };
        match target {
            DialogTarget::Query => self.dialog.active_field = DialogField::Project,
            DialogTarget::Choice(index) => {
                self.dialog.active_field = DialogField::Project;
                self.change_dialog_project(|dialog| dialog.select(index));
            }
            DialogTarget::Here | DialogTarget::Worktree if self.dialog.worktree_available => {
                self.dialog.active_field = DialogField::Place;
                self.dialog.set_worktree(target == DialogTarget::Worktree);
            }
            DialogTarget::Here | DialogTarget::Worktree => {}
            DialogTarget::Provider(index) => {
                self.dialog.active_field = DialogField::Provider;
                self.dialog.provider_index = index;
            }
            DialogTarget::Name => self.dialog.active_field = DialogField::Name,
            DialogTarget::Start => self.submit_dialog(),
            DialogTarget::Cancel => self.close_dialog(),
        }
    }

    fn wheel(&mut self, mouse: MouseEvent) {
        if self.focus == Focus::Dialog {
            let down = mouse.kind == MouseEventKind::ScrollDown;
            self.change_dialog_project(|dialog| dialog.move_choice(down));
            return;
        }
        if let Some(view) = &mut self.diff {
            match mouse.kind {
                MouseEventKind::ScrollUp => view.move_cursor(Move::Lines(-3)),
                MouseEventKind::ScrollDown => view.move_cursor(Move::Lines(3)),
                _ => {}
            }
            return;
        }
        if self.focus == Focus::Reply {
            self.scroll_reply(if mouse.kind == MouseEventKind::ScrollUp { 3 } else { -3 });
            return;
        }
        if self.focus != Focus::MainArea {
            return;
        }
        let up = match mouse.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            _ => return,
        };
        // Full-screen programs scroll their own content.
        if let Some(client) = self.active_hosted() {
            let screen = client.screen();
            let input = if screen.wants_mouse() {
                let col = mouse.column.saturating_sub(self.pane_area.x);
                let row = mouse.row.saturating_sub(self.pane_area.y);
                Some(term_keys::encode_wheel(up, col, row))
            } else if screen.alternate_screen() {
                let code = if up { KeyCode::Up } else { KeyCode::Down };
                term_keys::encode_key(code.into(), screen.app_cursor_keys())
                    .map(|key| key.repeat(3))
            } else {
                None
            };
            drop(screen);
            if let Some(input) = input {
                client.send_input(input);
                return;
            }
        }
        self.scroll(if up { 3 } else { -3 });
    }

    fn handle_main_area_key(&mut self, key: KeyEvent) {
        // Configurable key returns to sidebar (default: Ctrl+G)
        if !self.waiting_comments().is_empty()
            && config::key_matches(&key, &self.keybindings.main_area.insert_comments)
        {
            self.insert_comments();
            return;
        }
        if config::key_matches(&key, &self.keybindings.main_area.return_to_sidebar) {
            self.focus = Focus::Sidebar;
            return;
        }

        if config::key_matches(&key, &self.keybindings.main_area.new_session) {
            let now = Instant::now();
            let last = self.last_new_session.replace(now);
            if last.is_some_and(|last| now - last < TYPING_PAUSE) {
                return;
            }
            // The session on screen may not be the one selected in the sidebar.
            // If its folder is gone, starting there fails, and says so.
            self.select_active_session();
            let id = self.active_session_id.as_ref();
            if let Some(session) = id.and_then(|id| self.session_manager.get(id)) {
                self.project = session.working_dir.clone();
            }
            self.new_session();
            return;
        }

        if config::key_matches(&key, &self.keybindings.main_area.reply) {
            self.reply_to_another();
            return;
        }

        if self.switch_session(&key) {
            return;
        }

        // Scroll keybindings — intercepted, not forwarded, unless a full-screen
        // program is showing: it has no scrollback, so it gets the key.
        let full_screen = self.active_hosted().is_some_and(|c| c.screen().alternate_screen());
        if !full_screen && config::key_matches(&key, &self.keybindings.main_area.scroll_up) {
            self.scroll(5);
            return;
        }
        if !full_screen && config::key_matches(&key, &self.keybindings.main_area.scroll_down) {
            self.scroll(-5);
            return;
        }

        // Any other key goes to the session, and shows the latest output.
        if let Some(client) = self.active_hosted() {
            let app_cursor = {
                let mut screen = client.screen();
                screen.scroll_to_bottom();
                screen.app_cursor_keys()
            };
            if let Some(bytes) = term_keys::encode_key(key, app_cursor) {
                client.send_input(bytes);
            }
        }
    }

    fn handle_dialog_key(&mut self, key: KeyEvent) {
        let field = self.dialog.active_field;
        match resolve_dialog_action(&key, &self.keybindings.dialog) {
            Some(DialogAction::Close) => return self.close_dialog(),
            Some(DialogAction::NextFieldOrComplete) => {
                let mut completed = false;
                if field == DialogField::Project {
                    self.change_dialog_project(|dialog| completed = dialog.complete_path());
                }
                if !completed {
                    self.dialog.next_field();
                }
                return;
            }
            Some(DialogAction::Submit) => return self.submit_dialog(),
            None => {}
        }
        match (field, key.code) {
            (_, KeyCode::BackTab) => self.dialog.previous_field(),
            (DialogField::Project, KeyCode::Up | KeyCode::Down) => {
                let down = key.code == KeyCode::Down;
                self.change_dialog_project(|dialog| dialog.move_choice(down));
            }
            (_, KeyCode::Up) => self.dialog.previous_field(),
            (_, KeyCode::Down) => self.dialog.next_field(),
            (DialogField::Place, KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right) => {
                self.dialog.set_worktree(!self.dialog.use_worktree);
            }
            (DialogField::Provider, KeyCode::Left) => self.dialog.step_provider(-1),
            (DialogField::Provider, KeyCode::Right | KeyCode::Char(' ')) => {
                self.dialog.step_provider(1);
            }
            _ => {
                let Some(input) = self.dialog.active_input() else { return };
                let before = input.text.clone();
                edit_text(input, &key);
                if input.text != before {
                    self.search_projects();
                }
            }
        }
    }

    /// Process any pending session kill.
    pub async fn process_pending_kill(&mut self) {
        let Some(id) = self.pending_kill.take() else {
            return;
        };
        tracing::info!(session_id = %id, "killing session");
        // Transition state before killing the session
        let old_status = self.session_manager.get(&id).map(|s| s.status.clone());
        if let Some(session) = self.session_manager.get_mut(&id) {
            if let Some(new_status) = state_machine::transition(
                &session.status,
                &SessionEvent::UserKill,
            ) {
                session.status = new_status;
            }
        }
        if let Err(e) = self.session_manager.kill(&id).await {
            tracing::error!(session_id = %id, "failed to kill session: {:#}", e);
            self.error = Some(format!("Not killed: {e:#}"));
            if let (Some(session), Some(status)) = (self.session_manager.get_mut(&id), old_status) {
                session.status = status;
            }
            return;
        }
        self.attention_queue.remove(&id);
        self.unsent_comments.remove(&id);
        self.reply_drafts.remove(&id);

        // Fix active session and sidebar index
        if self.active_session_id.as_ref() == Some(&id) {
            self.active_session_id = self.open_session_ids().first().cloned();
        }
        let count = self.session_ids().len();
        self.sidebar_index = self.sidebar_index.min(count.saturating_sub(1));
    }

    /// Drain buffer files for all sessions — fallback for when socket delivery fails.
    pub async fn drain_all_buffers(&mut self) {
        let session_ids: Vec<SessionId> = self
            .session_manager
            .sessions()
            .map(|s| s.id.clone())
            .collect();

        for sid in session_ids {
            let listener = crate::events::hook_listener::HookListener::new(
                self.session_manager.runtime_dir(),
                &sid,
            );
            match listener.drain_buffer().await {
                Ok(events) if !events.is_empty() => {
                    tracing::info!(session_id = %sid, count = events.len(), "drained buffer events");
                    for event in events {
                        self.handle_hook_event(event);
                    }
                }
                _ => {}
            }
        }
        // Check if any drained events should trigger auto-switch
        self.try_auto_switch();
    }

    /// Auto-switch to a session that needs attention.
    /// Only switches if: user is idle AND not manually viewing a session.
    /// This prevents yanking the user away from a session they deliberately selected.
    fn try_auto_switch(&mut self) {
        if self.focus == Focus::Dialog {
            return;
        }
        // Don't auto-switch if user is in the main area or reading a diff
        // (they chose to be there)
        if matches!(self.focus, Focus::MainArea | Focus::Diff | Focus::Reply) {
            return;
        }
        // The answer to an open question must not be meant for another session.
        if self.confirming_kill.is_some() {
            return;
        }
        // Only auto-switch if user is idle
        if !self.is_idle() {
            return;
        }
        if let Some(id) = self.attention_queue.next_to_show().map(|e| e.session_id.clone()) {
            self.attention_queue.mark_switched(&id);
            self.active_session_id = Some(id);
            self.select_active_session();
            self.use_selected_project();
            self.focus = Focus::MainArea;
        }
    }

    /// Remember that the user has seen what the session on screen waits for, so
    /// that they are not taken back to it after leaving it.
    fn note_seen(&mut self) {
        if self.focus == Focus::MainArea {
            if let Some(id) = &self.active_session_id {
                self.attention_queue.mark_seen(id);
            }
        }
    }

    fn is_idle(&self) -> bool {
        Instant::now().duration_since(self.last_keypress) > self.idle_threshold
    }

    /// Show the first session in the list when Harald starts.
    pub fn show_first_session(&mut self) {
        self.active_session_id = self.open_session_ids().first().cloned();
        self.select_active_session();
    }

    /// Point the sidebar at the session that is on screen.
    pub fn select_active_session(&mut self) {
        if self.active_session_id.as_ref().is_some_and(|id| self.is_set_aside(id)) {
            // Otherwise, a key would do something to another session.
            self.show_set_aside = true;
        }
        let ids = self.session_ids();
        if let Some(index) = ids.iter().position(|id| self.active_session_id.as_ref() == Some(id)) {
            self.sidebar_index = index;
        }
    }

    /// Projects and their sessions, both in the order they were started, without
    /// the sessions that are set aside. The current project is always there.
    fn projects_with_sessions(&self) -> Vec<(PathBuf, Vec<SessionId>)> {
        let mut sessions: Vec<_> =
            self.session_manager.sessions().filter(|s| s.set_aside.is_none()).collect();
        sessions.sort_by_key(|s| (s.created_at, &s.id.0));
        let mut projects: Vec<(PathBuf, Vec<SessionId>)> = Vec::new();
        for session in sessions {
            match projects.iter_mut().find(|(path, _)| *path == session.working_dir) {
                Some((_, ids)) => ids.push(session.id.clone()),
                None => projects.push((session.working_dir.clone(), vec![session.id.clone()])),
            }
        }
        if !projects.iter().any(|(path, _)| *path == self.project) {
            projects.push((self.project.clone(), Vec::new()));
        }
        projects
    }

    /// The sessions listed in the sidebar, from top to bottom.
    fn session_ids(&self) -> Vec<SessionId> {
        let mut ids = self.open_session_ids();
        if self.show_set_aside {
            ids.extend(self.set_aside_sessions().iter().map(|s| s.id.clone()));
        }
        ids
    }

    /// The sessions that are not set aside, in the order of the sidebar.
    fn open_session_ids(&self) -> Vec<SessionId> {
        self.projects_with_sessions().into_iter().flat_map(|(_, ids)| ids).collect()
    }

    /// The sessions that are set aside, the latest first.
    fn set_aside_sessions(&self) -> Vec<&Session> {
        let mut sessions: Vec<_> =
            self.session_manager.sessions().filter(|s| s.set_aside.is_some()).collect();
        sessions.sort_by_key(|s| std::cmp::Reverse((s.set_aside, s.created_at, &s.id.0)));
        sessions
    }

    /// Note whether the logo is on screen in this area, and return how long
    /// until it moves. Call this before drawing.
    pub fn update_logo(&mut self, area: Rect) -> Option<Duration> {
        if self.active_session_id.is_some() || self.dialog.visible {
            self.logo_since = None;
            return None;
        }
        let since = *self.logo_since.get_or_insert_with(Instant::now);
        next_logo_change(layout::split(area).content, since.elapsed())
    }

    /// Render the full UI.
    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        let Areas { content, sidebar, status } = layout::split(area);

        self.with_sidebar(|widget| Widget::render(widget, sidebar, buf));

        // Render main area
        let harald = || Line::from(theme::title("harald"));
        let title = if let Some(ref id) = self.active_session_id {
            self.session_manager
                .get(id)
                .map(|s| {
                    let age = format_elapsed(s.created_at.elapsed());
                    let dir = short_path(&s.working_dir);
                    let mut details = [String::new(), dir, age].join(theme::DOT);
                    if !s.prompt.is_empty() {
                        let mut prompt: String = s.prompt.chars().take(40).collect();
                        if s.prompt.chars().nth(40).is_some() {
                            prompt.pop();
                            prompt.push('…');
                        }
                        details.push_str(&format!("{}\"{prompt}\"", theme::DOT));
                    }
                    let details = Span::styled(details, theme::dim());
                    Line::from(vec![theme::title(s.nickname.clone()), details])
                })
                .unwrap_or_else(harald)
        } else {
            harald()
        };
        let focused = self.focus == Focus::MainArea;
        if let Some(view) = &self.diff {
            view.render(content, buf);
            if let Some(dialog) = &self.publish {
                Widget::render(dialog, content, buf);
            }
        } else if let Some(client) = self.active_hosted() {
            client.clear_dirty();
            let mut screen = client.screen();
            HostedArea::new(&mut screen, title, focused).render(content, buf);
        } else {
            // Spelled out, for those who don't know what ^ means.
            let new_key = config::format_key(&self.keybindings.sidebar.new_session[0]);
            let main = MainArea::new(title)
                .focused(focused)
                .covered(self.dialog.visible)
                .shown_for(self.logo_since.map_or(Duration::ZERO, |since| since.elapsed()))
                .new_session_key(new_key.replace('^', "Ctrl+"));
            Widget::render(main, content, buf);
        }

        if let Some(view) = self.reply_view() {
            Widget::render(view, content, buf);
        }

        // Render dialog overlay if visible
        if self.dialog.visible {
            Widget::render(&self.dialog, area, buf);
        }

        self.with_status_bar(|bar| Widget::render(bar, status, buf));
    }

    /// The sidebar as it is now, for drawing it or for finding what was clicked.
    fn with_sidebar<T>(&self, f: impl FnOnce(Sidebar) -> T) -> T {
        let ids = self.open_session_ids();
        let sessions: Vec<_> = ids.iter().filter_map(|id| self.session_manager.get(id)).collect();
        let keys = &self.keybindings.sidebar;
        let projects = self.projects_with_sessions();
        let groups: Vec<_> = projects
            .iter()
            .map(|(path, ids)| {
                let same = projects.iter().filter(|(p, _)| p.file_name() == path.file_name());
                let name = if path.as_os_str().is_empty() {
                    "unknown folder".to_string()
                } else if same.count() > 1 {
                    projects::short_path(path)
                } else {
                    projects::folder_name(path)
                };
                let current = *path == self.project;
                let mut action = "+".to_string();
                if self.projects.get(path).is_some_and(|p| p.worktree) {
                    action.push_str(" worktree");
                }
                if current {
                    action = format!("{action} {}", config::format_key(&keys.new_session[0]));
                }
                if self.pending_launch.as_ref().is_some_and(|l| l.project == *path) {
                    action = "Starting…".to_string();
                }
                ProjectGroup { name, action, current, sessions: ids.len() }
            })
            .collect();
        let other_key = config::format_key(&keys.new_session_in[0]);
        let sidebar = Sidebar::new(
            &sessions,
            self.active_session_id.as_ref().map(|id| id.as_str()),
            // While writing to a session, that one is marked.
            self.reply_view()
                .and_then(|view| {
                    self.session_ids().iter().position(|id| *id == view.reply.target)
                })
                .unwrap_or(self.sidebar_index),
            self.focus == Focus::Sidebar,
        );
        let aside = self.set_aside_sessions();
        let aside = Aside {
            sessions: &aside,
            shown: self.show_set_aside,
            action: format!(
                "{} {}",
                if self.show_set_aside { "hide" } else { "show" },
                config::format_key(&keys.show_set_aside[0]),
            ),
        };
        f(sidebar.groups(&groups).aside(aside).button("+ Other project…", &other_key))
    }

    /// Keys shown in the status bar, and what clicking them does.
    fn hints(&self) -> Vec<(String, HintAction)> {
        let hint = |keys: &[KeyEvent], label: &str, action: fn(KeyEvent) -> HintAction| {
            (format!("{}:{label}", config::format_key(&keys[0])), action(keys[0]))
        };
        let sidebar = &self.keybindings.sidebar;
        let main_area = &self.keybindings.main_area;
        if self.focus == Focus::Diff {
            let keys = &self.keybindings.diff;
            vec![
                hint(&keys.close, "close", HintAction::Diff),
                hint(&keys.comment, "comment", HintAction::Diff),
                hint(&keys.send_comments, "send", HintAction::Diff),
                hint(&keys.publish, "publish", HintAction::Diff),
                hint(&keys.switch_scope, "scope", HintAction::Diff),
            ]
        } else if self.focus == Focus::Reply {
            // They are on the box.
            Vec::new()
        } else if self.focus == Focus::MainArea && !self.waiting_comments().is_empty() {
            vec![
                hint(&main_area.insert_comments, "insert comments", HintAction::MainArea),
                hint(&main_area.return_to_sidebar, "sidebar", HintAction::MainArea),
            ]
        } else {
            let mut hints = vec![
                hint(&sidebar.quit, "quit", |_| HintAction::KeyOnly),
                hint(&sidebar.new_session, "new", HintAction::Sidebar),
                hint(&sidebar.kill_session, "kill", |_| HintAction::KeyOnly),
                hint(&sidebar.view_diff, "changes", HintAction::Sidebar),
                hint(&sidebar.reply, "reply", HintAction::Sidebar),
                hint(&main_area.return_to_sidebar, "sidebar", HintAction::MainArea),
            ];
            if self.focus == Focus::MainArea {
                hints.retain(|(text, _)| !text.ends_with(":reply"));
                // Only the keys that work there, except for the changes, which
                // can be clicked. Claude Code has its own Ctrl+W and Ctrl+Q.
                hints.retain(|(_, action)| !matches!(action, HintAction::KeyOnly));
                hints[0] = hint(&main_area.new_session, "new", HintAction::MainArea);
                hints.rotate_right(1);
                if self.open_session_ids().len() > 1 {
                    hints.insert(2, hint(&main_area.next_session, "next", HintAction::MainArea));
                    hints.insert(3, hint(&main_area.reply, "reply", HintAction::MainArea));
                }
            } else {
                let selected = self.session_ids().get(self.sidebar_index).cloned();
                let aside = selected.is_some_and(|id| self.is_set_aside(&id));
                let label = if aside { "bring back" } else { "aside" };
                hints.insert(4, hint(&sidebar.set_aside, label, HintAction::Sidebar));
            }
            hints
        }
    }

    /// The status bar as it is now, for drawing it or for finding what was
    /// clicked.
    fn with_status_bar<T>(&self, f: impl FnOnce(StatusBar) -> T) -> T {
        let focus_label = match self.focus {
            Focus::Sidebar => "SIDEBAR",
            Focus::MainArea => "TERMINAL",
            Focus::Dialog => "NEW SESSION",
            Focus::Diff => "CHANGES",
            Focus::Reply => "REPLY",
        };
        let attention_count = self.attention_queue.entries_sorted().iter()
            .filter(|e| self.session_manager.get(&e.session_id).is_some())
            .count();
        let hints: Vec<String> = self.hints().into_iter().map(|(text, _)| text).collect();
        let bar = StatusBar::new(focus_label, attention_count, &hints);
        let question = self
            .confirming_kill
            .as_ref()
            .and_then(|id| self.session_manager.get(id))
            .map(|s| {
                let kill = if self.session_manager.kill_deletes_worktree(&s.id) {
                    "kill and delete worktree and branch of"
                } else {
                    "kill"
                };
                format!("y: {kill} {}, other keys: keep", s.nickname)
            });
        f(bar.error(question.as_deref().or(self.error.as_deref())))
    }
}

/// Apply a key press to a text field.
fn edit_text(input: &mut TextInput, key: &KeyEvent) {
    match key.code {
        KeyCode::Backspace => input.backspace(),
        KeyCode::Delete => input.delete(),
        KeyCode::Left => input.move_left(),
        KeyCode::Right => input.move_right(),
        KeyCode::Home => input.home(),
        KeyCode::End => input.end(),
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => input.clear(),
        KeyCode::Char(_) if key.modifiers.contains(KeyModifiers::CONTROL) => {}
        KeyCode::Char(c) => input.insert(c),
        _ => {}
    }
}

/// Text fields hold a single line.
fn paste_into_field(input: &mut TextInput, text: &str) {
    for c in text.trim_end().chars() {
        input.insert(if c.is_control() { ' ' } else { c });
    }
}

/// The part of the terminal that shows the active session, with its border.
fn content_area(area: Rect) -> Rect {
    layout::split(area).content
}

fn format_elapsed(d: Duration) -> String {
    let secs = d.as_secs();
    if secs < 60 {
        format!("{}s", secs)
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h", secs / 3600)
    }
}

fn short_path(path: &std::path::Path) -> String {
    let components: Vec<_> = path.components().collect();
    if components.len() <= 2 {
        path.display().to_string()
    } else {
        let last_two: std::path::PathBuf = components[components.len() - 2..]
            .iter()
            .collect();
        format!("…/{}", last_two.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_registry() -> Arc<crate::provider::registry::ProviderRegistry> {
        let mut registry = crate::provider::registry::ProviderRegistry::new();
        registry.register(Box::new(crate::provider::claude_code::ClaudeCodeProvider));
        Arc::new(registry)
    }

    pub(super) fn make_app() -> App {
        let mut app = App::new(
            PathBuf::from("/tmp/harald-test"),
            crate::config::KeyBindings::default(),
            test_registry(),
        );
        app.project = PathBuf::from("/code/harald");
        app
    }

    pub(super) fn sid(s: &str) -> SessionId {
        SessionId(s.to_string())
    }

    pub(super) fn add_fake_session(app: &mut App, session_id: &str) {
        use crate::session::model::Session;
        let s = Session::new(
            sid(session_id),
            "test".to_string(),
            "prompt".to_string(),
            PathBuf::from("/tmp"),
            "claude-code".to_string(),
        );
        app.session_manager.insert_test_session(s);
    }

    pub(super) fn make_hook(session_id: &str, name: HookEventName) -> HookEvent {
        HookEvent {
            session_id: sid(session_id),
            hook_event_name: name,
            tool_name: Some("Edit".to_string()),
            tool_use_id: Some("t1".to_string()),
            tool_input: None,
            cwd: None,
            notification_type: None,
            prompt: None,
            last_assistant_message: None,
        }
    }

    #[test]
    fn initial_state() {
        let app = make_app();
        assert!(app.active_session_id.is_none());
        assert_eq!(app.focus, Focus::Sidebar);
        assert!(!app.should_quit);
    }

    #[tokio::test]
    async fn quit_on_q() {
        let mut app = make_app();
        app.handle_key(KeyEvent::from(KeyCode::Char('q'))).await;
        assert!(app.should_quit);
    }

    #[tokio::test]
    async fn quit_on_ctrl_c() {
        let mut app = make_app();
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)).await;
        assert!(app.should_quit);
    }

    fn click(column: u16, row: u16) -> MouseEvent {
        let kind = MouseEventKind::Down(MouseButton::Left);
        MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }
    }

    #[tokio::test]
    async fn n_starts_a_session_in_the_current_project() {
        let mut app = make_app();
        app.project = "/code/harald".into();
        app.projects.record(&app.project, true).unwrap();
        app.handle_key(KeyEvent::from(KeyCode::Char('n'))).await;
        let wanted = Launch {
            project: "/code/harald".into(),
            provider_id: "claude-code".into(),
            worktree: true,
            name: None,
        };
        assert_eq!(app.pending_launch, Some(wanted));
    }

    #[tokio::test]
    async fn a_key_in_a_session_starts_another_in_its_project() {
        let mut app = make_app();
        let dir = tempfile::tempdir().unwrap();
        for id in ["one", "two"] {
            let path = dir.path().join(id);
            std::fs::create_dir(&path).unwrap();
            add_fake_session(&mut app, id);
            app.session_manager.get_mut(&sid(id)).unwrap().working_dir = path;
        }
        // The first is on screen while the second is selected.
        app.open_session(sid("one"));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::from(KeyCode::Char('j'))).await;
        app.handle_key(KeyEvent::from(KeyCode::Tab)).await;
        assert_eq!(app.project, dir.path().join("two"));
        assert!(app.hints()[1].0.contains("^T:new"));

        app.handle_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.pending_launch.take().unwrap().project, dir.path().join("one"));

        // Holding the key down does nothing more, until it is released.
        app.handle_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL)).await;
        assert!(app.pending_launch.is_none());
        app.last_new_session = Instant::now().checked_sub(TYPING_PAUSE);
        std::fs::remove_dir(dir.path().join("one")).unwrap();
        app.project = dir.path().join("two");
        app.handle_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.pending_launch.as_ref().unwrap().project, dir.path().join("one"));
        app.process_pending_launch().await;
        assert!(app.error.unwrap().contains("Not a directory"));
    }

    #[tokio::test]
    async fn sessions_are_switched_like_browser_tabs() {
        let mut app = make_app();
        let next = KeyEvent::new(KeyCode::Char('}'), KeyModifiers::ALT);
        let previous = KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL);
        let number = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
        for key in [next, previous, number('1'), number('9')] {
            app.handle_key(key).await;
            assert_eq!((app.focus, &app.active_session_id), (Focus::Sidebar, &None));
        }
        for id in ["one", "two", "three"] {
            add_fake_session(&mut app, id);
        }
        let ids = app.session_ids();
        // Terminals send Ctrl+] as Ctrl+5, and so on, which are not numbers.
        for c in '1'..='9' {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)).await;
            assert_eq!((app.focus, &app.active_session_id), (Focus::Sidebar, &None));
            // Ctrl+4 is Ctrl+\, which starts a session, as it does inside Claude.
            assert_eq!(app.pending_launch.take().is_some(), c == '4');
        }
        // From the sidebar, a number is enough.
        app.handle_key(KeyEvent::from(KeyCode::Char('2'))).await;
        assert_eq!((app.focus, app.active_session_id.as_ref()), (Focus::MainArea, Some(&ids[1])));

        let steps = [
            (next, 2), (next, 0), (previous, 2), (number('1'), 0), (number('9'), 2), (number('5'), 2),
        ];
        for (key, index) in steps {
            app.handle_key(key).await;
            assert_eq!((app.active_session_id.as_ref(), app.sidebar_index), (Some(&ids[index]), index));
        }
        assert_eq!(app.focus, Focus::MainArea);

        // A key chosen for new sessions goes before the numbers.
        app.keybindings.main_area.new_session = vec![number('1')];
        app.handle_key(number('1')).await;
        assert_eq!(app.active_session_id.as_ref(), Some(&ids[2]));
        assert!(app.pending_launch.take().is_some());

        // Claude Code gets the plain number, and Ctrl+W, which deletes a word.
        app.handle_key(KeyEvent::from(KeyCode::Char('1'))).await;
        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.active_session_id.as_ref(), Some(&ids[2]));
        assert!(app.pending_kill.is_none() && app.confirming_kill.is_none());
        assert!(!app.hints().iter().any(|(text, _)| text.contains("kill")));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.confirming_kill.as_ref(), Some(&ids[2]));
    }

    #[tokio::test]
    async fn a_session_that_does_not_start_leaves_the_dialog_open() {
        let mut app = make_app();
        app.handle_key(KeyEvent::from(KeyCode::Char('N'))).await;
        assert_eq!(app.focus, Focus::Dialog);
        app.dialog.name.set("mine".into());
        app.handle_key(KeyEvent::from(KeyCode::Enter)).await;
        app.pending_launch.as_mut().unwrap().project = "/does/not/exist".into();
        app.process_pending_launch().await;
        assert!(app.dialog.visible && !app.dialog.starting);
        assert_eq!(app.dialog.name.text, "mine");
        assert!(app.error.as_ref().unwrap().starts_with("Not started: Not a directory"));
    }

    #[tokio::test]
    async fn typing_ahead_of_a_failed_start_does_nothing() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.handle_key(KeyEvent::from(KeyCode::Char('n'))).await;
        app.pending_launch.as_mut().unwrap().project = "/does/not/exist".into();
        app.process_pending_launch().await;
        for c in "fix the queue".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(c))).await;
        }
        app.handle_paste("x");
        assert!(app.pending_kill.is_none() && !app.should_quit);
        assert!(app.error.is_some());

        // After a pause, keys are commands again.
        app.typing_ahead = Instant::now().checked_sub(TYPING_PAUSE);
        app.handle_key(KeyEvent::from(KeyCode::Char('x'))).await;
        assert!(app.confirming_kill.is_some());
    }

    #[tokio::test]
    async fn killing_any_session_asks_first() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        for key in [
            KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
            KeyEvent::from(KeyCode::Char('x')),
            KeyEvent::from(KeyCode::Delete),
        ] {
            app.handle_key(key).await;
            let text = render_app(&app);
            assert!(text.contains("y: kill test, other keys: keep"), "{text}");
            // Pressed twice, it keeps the session.
            app.handle_key(key).await;
            assert!(app.pending_kill.is_none() && app.confirming_kill.is_none());

            app.handle_key(key).await;
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL)).await;
            assert!(app.pending_kill.is_none() && app.confirming_kill.is_none());

            app.handle_key(key).await;
            app.handle_key(KeyEvent::from(KeyCode::Char('y'))).await;
            assert_eq!(app.pending_kill.take(), Some(sid("s1")));
        }
    }

    #[tokio::test]
    async fn killing_asks_before_deleting_a_worktree() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.set_terminal_size(Rect::new(0, 0, 140, 24));
        let press = |c| KeyEvent::from(KeyCode::Char(c));
        let session = app.session_manager.get_mut(&sid("s1")).unwrap();
        session.worktree_path = Some("/worktree".into());
        session.repo_path = Some("/repo".into());

        app.handle_key(press('x')).await;
        assert!(app.pending_kill.is_none() && app.confirming_kill.is_some());
        // Another key keeps the session, and does nothing else.
        app.handle_key(press('q')).await;
        assert!(app.pending_kill.is_none() && app.confirming_kill.is_none() && !app.should_quit);
        app.handle_key(press('y')).await;
        assert!(app.pending_kill.is_none());

        for column in 0..98 {
            app.handle_key(press('x')).await;
            app.handle_mouse(click(column, 23)).await;
            assert!(app.confirming_kill.is_none() && app.pending_launch.is_none());
        }
        app.handle_key(press('x')).await;
        app.handle_paste("y");
        assert!(app.confirming_kill.is_none() && app.pending_kill.is_none());

        app.handle_key(press('x')).await;
        app.handle_key(press('y')).await;
        assert_eq!(app.pending_kill, Some(sid("s1")));
    }

    fn press(key: char) -> KeyEvent {
        KeyEvent::from(KeyCode::Char(key))
    }

    /// An app with the finished sessions s1 to s3, showing s2.
    fn app_with_finished_sessions() -> App {
        let mut app = make_app();
        for id in ["s1", "s2", "s3"] {
            add_fake_session(&mut app, id);
            app.handle_hook_event(make_hook(id, HookEventName::Stop));
        }
        app.active_session_id = Some(sid("s2"));
        app.select_active_session();
        app
    }

    #[tokio::test]
    async fn a_session_set_aside_makes_way_for_the_next() {
        let mut app = app_with_finished_sessions();
        app.handle_key(press('s')).await;
        assert_eq!(app.session_ids(), [sid("s1"), sid("s3")]);
        assert_eq!((app.sidebar_index, app.active_session_id.clone()), (1, Some(sid("s3"))));
        assert!(app.attention_queue.get(&sid("s2")).is_none());
        // The list with it is hidden until the user asks for it.
        app.handle_key(press('S')).await;
        assert_eq!(app.session_ids(), [sid("s1"), sid("s3"), sid("s2")]);
        // Numbers and next/previous leave it out.
        app.handle_key(press('9')).await;
        assert_eq!(app.active_session_id, Some(sid("s3")));
        let next = app.keybindings.main_area.next_session[0];
        app.handle_key(next).await;
        assert_eq!(app.active_session_id, Some(sid("s1")));

        // The same key brings it back, and it stays selected.
        app.focus = Focus::Sidebar;
        app.sidebar_index = 2;
        app.handle_key(press('s')).await;
        assert_eq!(app.session_ids(), [sid("s1"), sid("s2"), sid("s3")]);
        assert_eq!(app.sidebar_index, 1);

        // With all of them set aside, there is nothing on screen.
        app.handle_key(press('S')).await;
        for _ in 0..4 {
            app.handle_key(press('s')).await;
        }
        assert!(app.session_ids().is_empty() && app.active_session_id.is_none());
    }

    #[tokio::test]
    async fn a_session_set_aside_comes_back_when_something_happens() {
        use HookEventName::*;
        for (event, comes_back) in [
            (UserPromptSubmit, true),
            (PermissionRequest, true),
            (PostToolUseFailure, true),
            (Stop, true),
            (StopFailure, true),
            (Notification, false),
            (PostToolUse, false),
        ] {
            let mut app = app_with_finished_sessions();
            app.sidebar_index = 0;
            app.handle_key(press('s')).await;
            // Now s2 is selected, and stays so.
            app.last_keypress = Instant::now();
            app.handle_hook_event(make_hook("s1", event.clone()));
            assert_eq!(app.session_ids().contains(&sid("s1")), comes_back, "{event:?}");
            assert_eq!(app.session_ids()[app.sidebar_index], sid("s2"), "{event:?}");
        }
    }

    #[tokio::test]
    async fn a_session_set_aside_comes_back_when_its_program_ends_during_a_turn() {
        use HookEventName::*;
        for (event, comes_back) in
            [(UserPromptSubmit, true), (PermissionRequest, true), (Stop, false)]
        {
            let mut app = app_with_finished_sessions();
            app.last_keypress = Instant::now();
            app.handle_hook_event(make_hook("s1", event.clone()));
            app.sidebar_index = 0;
            app.handle_key(press('s')).await;
            assert!(app.is_set_aside(&sid("s1")));

            let paths = crate::host::spec::HostPaths::new(std::path::Path::new("/tmp"), "s1");
            app.session_manager.insert_test_client(sid("s1"), HostClient::lost(&paths, ""));
            app.handle_session_update(&sid("s1"));
            assert_eq!(app.is_set_aside(&sid("s1")), !comes_back, "{event:?}");
        }
    }

    #[tokio::test]
    async fn a_prompt_in_a_session_set_aside_still_counts() {
        let mut app = app_with_finished_sessions();
        app.last_keypress = Instant::now();
        app.handle_hook_event(make_hook("s1", HookEventName::PermissionRequest));
        app.sidebar_index = 0;
        app.handle_key(press('s')).await;
        assert!(app.attention_queue.get(&sid("s1")).is_some());
        // But it does not pull the user back.
        assert_ne!(app.attention_queue.next_to_show().map(|e| &e.session_id), Some(&sid("s1")));
    }

    #[tokio::test]
    async fn the_session_on_screen_is_listed_before_a_key_acts_on_it() {
        let mut app = app_with_finished_sessions();
        app.handle_key(press('s')).await;
        app.active_session_id = Some(sid("s2"));
        app.select_active_session();
        assert_eq!(app.session_ids()[app.sidebar_index], sid("s2"));
    }

    #[tokio::test]
    async fn no_other_session_comes_up_while_asking_about_a_kill() {
        let mut app = make_app();
        for id in ["s1", "s2"] {
            add_fake_session(&mut app, id);
        }
        app.confirming_kill = Some(sid("s1"));
        app.last_keypress = Instant::now().checked_sub(Duration::from_secs(4)).unwrap();
        app.handle_hook_event(make_hook("s2", HookEventName::PermissionRequest));
        assert_eq!(app.focus, Focus::Sidebar);

        // It does once the question is answered.
        app.confirming_kill = None;
        app.drain_all_buffers().await;
        assert_eq!((app.focus, app.active_session_id), (Focus::MainArea, Some(sid("s2"))));
    }

    #[tokio::test]
    async fn clicking_an_error_only_dismisses_it() {
        let mut app = make_app();
        app.set_terminal_size(Rect::new(0, 0, 140, 24));
        for column in 0..98 {
            app.error = Some("a long error that covers all of the hints in the bar".repeat(3));
            app.handle_mouse(click(column, 23)).await;
            assert!(app.pending_launch.is_none() && app.error.is_none());
        }
    }

    #[tokio::test]
    async fn sessions_are_grouped_by_project() {
        let mut app = make_app();
        let dir = tempfile::tempdir().unwrap();
        for (id, folder) in [("a", "one"), ("b", "two"), ("c", "one")] {
            let path = dir.path().join(folder);
            std::fs::create_dir_all(&path).unwrap();
            add_fake_session(&mut app, id);
            app.session_manager.get_mut(&sid(id)).unwrap().working_dir = path;
        }
        assert_eq!(app.session_ids(), [sid("a"), sid("c"), sid("b")]);
        // Moving to a session makes its project the current one.
        for (project, index) in [("one", 1), ("two", 2)] {
            app.handle_key(KeyEvent::from(KeyCode::Char('j'))).await;
            assert_eq!((app.sidebar_index, &app.project), (index, &dir.path().join(project)));
        }
        // Clicking a project's heading starts a session there.
        app.set_terminal_size(Rect::new(0, 0, 100, 24));
        app.handle_mouse(click(75, 1)).await;
        assert_eq!(app.pending_launch.unwrap().project, dir.path().join("one"));
    }

    #[tokio::test]
    async fn closing_the_dialog_returns_to_where_it_was_opened() {
        let mut app = make_app();
        for focus in [Focus::Sidebar, Focus::MainArea] {
            app.focus = focus;
            app.open_new_session_dialog();
            app.handle_key(KeyEvent::from(KeyCode::Esc)).await;
            assert_eq!(app.focus, focus);
            assert!(!app.dialog.visible);
        }
    }

    #[tokio::test]
    async fn opening_a_session_selects_it_and_its_project() {
        let mut app = make_app();
        for id in ["b", "a"] {
            add_fake_session(&mut app, id);
        }
        // New sessions go to the end, whatever their id.
        assert_eq!(app.session_ids(), [sid("b"), sid("a")]);
        app.set_terminal_size(Rect::new(0, 0, 100, 24));
        // Border, project, then the sessions.
        app.handle_mouse(click(75, 3)).await;
        assert_eq!(app.active_session_id, Some(sid("a")));
        assert_eq!((app.sidebar_index, app.focus), (1, Focus::MainArea));
        assert_eq!(app.project, PathBuf::from("/tmp"));
    }

    #[tokio::test]
    async fn killing_and_quitting_need_the_keyboard() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.set_terminal_size(Rect::new(0, 0, 140, 24));
        for column in 0..98 {
            app.handle_mouse(click(column, 23)).await;
            assert!(!app.should_quit && app.pending_kill.is_none());
            app.close_diff();
            app.focus = Focus::Sidebar;
        }
        // The hint for a new session was among them.
        assert!(app.pending_launch.is_some());
    }

    #[tokio::test]
    async fn the_first_message_names_a_session() {
        let mut app = make_app();
        for id in ["s1", "s2"] {
            add_fake_session(&mut app, id);
            app.session_manager.get_mut(&sid(id)).unwrap().unnamed = true;
        }
        let mut say = |id: &str, text: &str| {
            let mut event = make_hook(id, HookEventName::UserPromptSubmit);
            event.prompt = Some(text.to_string());
            app.handle_hook_event(event);
            app.session_manager.get(&sid(id)).unwrap().nickname.clone()
        };
        assert_eq!(say("s1", "???"), "test");
        assert_eq!(say("s1", "Fix the build"), "fix-build");
        assert_eq!(say("s1", "Now the tests"), "fix-build");
        assert_eq!(say("s2", "fix build"), "fix-build-2");
    }

    #[tokio::test]
    async fn ctrl_g_returns_to_sidebar_from_main() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.focus, Focus::Sidebar);
    }

    #[tokio::test]
    async fn esc_in_main_area_does_not_change_focus() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        app.handle_key(KeyEvent::from(KeyCode::Esc)).await;
        assert_eq!(app.focus, Focus::MainArea);
    }

    #[test]
    fn hook_event_queues_permission() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        let event = make_hook("s1", HookEventName::PermissionRequest);

        app.last_keypress = Instant::now() - Duration::from_secs(10);

        app.handle_hook_event(event);
        assert_eq!(app.attention_queue.len(), 1);
    }

    #[test]
    fn auto_switch_when_idle() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.last_keypress = Instant::now() - Duration::from_secs(10);

        let event = make_hook("s1", HookEventName::PermissionRequest);
        app.handle_hook_event(event);

        assert_eq!(app.active_session_id, Some(sid("s1")));
        assert_eq!(app.focus, Focus::MainArea);
    }

    #[tokio::test]
    async fn the_user_is_taken_to_a_waiting_session_only_once() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        add_fake_session(&mut app, "s2");
        let leave = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        let long_ago = || Instant::now() - Duration::from_secs(10);

        // Seen because Harald switched to it.
        app.last_keypress = long_ago();
        app.handle_hook_event(make_hook("s1", HookEventName::PermissionRequest));
        assert_eq!(app.focus, Focus::MainArea);
        // Seen because it came while the user was there.
        app.active_session_id = Some(sid("s2"));
        app.handle_hook_event(make_hook("s2", HookEventName::PermissionRequest));
        app.handle_key(leave).await;
        assert_eq!(app.focus, Focus::Sidebar);
        app.last_keypress = long_ago();
        app.drain_all_buffers().await;
        assert_eq!(app.focus, Focus::Sidebar);
        assert_eq!(app.attention_queue.len(), 2);

        // Something new counts again.
        app.handle_hook_event(make_hook("s1", HookEventName::PostToolUseFailure));
        assert_eq!(app.focus, Focus::MainArea);
        assert_eq!(app.active_session_id, Some(sid("s1")));
    }

    #[test]
    fn no_auto_switch_when_not_idle() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.last_keypress = Instant::now(); // just typed = not idle
        app.focus = Focus::Sidebar;

        let event = make_hook("s1", HookEventName::PermissionRequest);
        app.handle_hook_event(event);

        // Event enters queue but no auto-switch (user is active)
        assert_eq!(app.attention_queue.len(), 1);
        assert!(app.active_session_id.is_none());
        assert_eq!(app.focus, Focus::Sidebar);
    }

    #[test]
    fn no_auto_switch_in_dialog() {
        let mut app = make_app();
        app.focus = Focus::Dialog;
        app.last_keypress = Instant::now() - Duration::from_secs(10);

        let event = make_hook("s1", HookEventName::PermissionRequest);
        app.handle_hook_event(event);

        // Should NOT auto-switch while in dialog
        assert!(app.active_session_id.is_none());
    }

    // ── Custom keybinding tests ──────────────────────────────────

    #[tokio::test]
    async fn custom_quit_key() {
        let mut kb = crate::config::KeyBindings::default();
        kb.sidebar.quit = vec![KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::NONE)];
        let mut app = App::new(
            PathBuf::from("/tmp/harald-test"),
            kb, test_registry(),
        );
        // Default 'q' should no longer quit
        app.handle_key(KeyEvent::from(KeyCode::Char('q'))).await;
        assert!(!app.should_quit);
        // Custom 'Q' should quit
        app.handle_key(KeyEvent::from(KeyCode::Char('Q'))).await;
        assert!(app.should_quit);
    }

    #[tokio::test]
    async fn custom_return_to_sidebar() {
        let mut kb = crate::config::KeyBindings::default();
        kb.main_area.return_to_sidebar = vec![
            KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
        ];
        let mut app = App::new(
            PathBuf::from("/tmp/harald-test"),
            kb, test_registry(),
        );
        app.focus = Focus::MainArea;
        // Default Ctrl+G should NOT return to sidebar
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.focus, Focus::MainArea);
        // Custom Ctrl+B should return to sidebar
        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL)).await;
        assert_eq!(app.focus, Focus::Sidebar);
    }

    // ── Snapshot tests ──────────────────────────────────────────

    fn render_app(app: &App) -> String {
        use ratatui::buffer::Buffer;
        use ratatui::layout::Rect;
        use crate::tui::test_helpers::buffer_to_string;

        let area = Rect::new(0, 0, 80, 24);
        let mut buf = Buffer::empty(area);
        app.render(area, &mut buf);
        buffer_to_string(&buf)
    }

    #[test]
    fn app_initial_render() {
        let app = make_app();
        let output = render_app(&app);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn app_with_sessions() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        add_fake_session(&mut app, "s2");
        // Set s1 to running, s2 to needs-attention
        if let Some(s) = app.session_manager.get_mut(&sid("s1")) {
            s.status = SessionStatus::Running { last_activity: Instant::now() };
        }
        if let Some(s) = app.session_manager.get_mut(&sid("s2")) {
            s.status = SessionStatus::NeedsAttention {
                reason: crate::session::model::AttentionReason::PermissionPrompt {
                    tool_name: "Edit".into(),
                    tool_use_id: None,
                },
                since: Instant::now(),
            };
        }
        app.active_session_id = Some(sid("s1"));
        app.focus = Focus::Sidebar;
        let output = render_app(&app);
        insta::assert_snapshot!(output);
    }

    #[test]
    fn app_dialog_overlay() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.focus = Focus::Dialog;
        app.dialog.open(vec!["/code/harald".into()], std::path::Path::new(""));
        let output = render_app(&app);
        insta::assert_snapshot!(output);
    }

    #[tokio::test]
    async fn clicking_a_hint_keeps_the_comment_being_written() {
        for hint in 0..5 {
            let dir = tempfile::tempdir().unwrap();
            crate::diff::load::tests::sh(dir.path(), "git init -q; echo hello > a.txt");
            let mut app = app_with_events();
            add_fake_session(&mut app, "s1");
            app.session_manager.get_mut(&sid("s1")).unwrap().working_dir = dir.path().into();
            app.handle_key(KeyEvent::from(KeyCode::Char('v'))).await;
            receive_diff(&mut app).await;
            app.set_terminal_size(Rect::new(0, 0, 160, 24));
            for c in "cmy note".chars() {
                app.handle_key(KeyEvent::from(KeyCode::Char(c))).await;
            }
            let column = (0..160)
                .find(|&x| app.with_status_bar(|bar| bar.hint_at(x, 160)) == Some(hint))
                .unwrap();
            app.handle_mouse(click(column, 23)).await;
            let comments = match &app.diff {
                Some(view) => view.comments(),
                None => &app.unsent_comments[&sid("s1")],
            };
            assert_eq!(comments[0].text, "my note");
        }
    }

    // ── Scroll tests ────────────────��──────────────────────────

    /// An app showing a session with some output above the screen.
    fn app_with_output() -> App {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        let paths = crate::host::spec::HostPaths::new(std::path::Path::new("/nonexistent"), "s1");
        let client = HostClient::lost(&paths, &"line\r\n".repeat(100));
        app.session_manager.insert_test_client(sid("s1"), client);
        app.active_session_id = Some(sid("s1"));
        app.focus = Focus::MainArea;
        app
    }

    fn scrolled(app: &App) -> usize {
        app.active_hosted().unwrap().screen().scroll_offset()
    }

    fn wheel(kind: MouseEventKind) -> MouseEvent {
        MouseEvent { kind, column: 0, row: 0, modifiers: KeyModifiers::NONE }
    }

    #[tokio::test]
    async fn the_wheel_scrolls_the_session() {
        let mut app = app_with_output();
        for expected in [3, 6] {
            app.handle_mouse(wheel(MouseEventKind::ScrollUp)).await;
            assert_eq!(scrolled(&app), expected);
        }
        // Stops at the latest output.
        for expected in [3, 0, 0] {
            app.handle_mouse(wheel(MouseEventKind::ScrollDown)).await;
            assert_eq!(scrolled(&app), expected);
        }
        app.focus = Focus::Sidebar;
        app.handle_mouse(wheel(MouseEventKind::ScrollUp)).await;
        assert_eq!(scrolled(&app), 0);
    }

    #[tokio::test]
    async fn page_keys_scroll_and_typing_shows_the_latest_output() {
        let mut app = app_with_output();
        for (key, expected) in [
            (KeyCode::PageUp, 5),
            (KeyCode::PageUp, 10),
            (KeyCode::PageDown, 5),
            (KeyCode::Char('a'), 0),
        ] {
            app.handle_key(KeyEvent::from(key)).await;
            assert_eq!(scrolled(&app), expected);
        }
    }

    // ── Diff view tests ─────────────────────────────────────────

    fn app_with_events() -> App {
        let mut app = make_app();
        let (tx, rx) = mpsc::unbounded_channel();
        app.event_tx = Some(tx);
        app.event_rx = rx;
        app.set_terminal_size(Rect::new(0, 0, 100, 24));
        app
    }

    async fn receive_diff(app: &mut App) {
        match app.event_rx.recv().await {
            Some(crate::AppEvent::Diff { id, request, result }) => {
                app.handle_diff_loaded(&id, request, result)
            }
            _ => panic!("expected a diff"),
        }
    }

    #[tokio::test]
    async fn diff_opens_updates_and_closes() {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::write(dir.path().join("first.txt"), "hello").unwrap();

        let mut app = app_with_events();
        add_fake_session(&mut app, "s1");
        app.session_manager.get_mut(&sid("s1")).unwrap().working_dir = dir.path().into();
        app.handle_key(KeyEvent::from(KeyCode::Char('v'))).await;
        assert_eq!(app.focus, Focus::Diff);
        receive_diff(&mut app).await;
        assert!(render_app(&app).contains("first.txt"));

        // The session writes another file while the view is open.
        std::fs::write(dir.path().join("second.txt"), "hello").unwrap();
        app.last_keypress = Instant::now() - Duration::from_secs(10);
        app.handle_hook_event(make_hook("s1", HookEventName::PostToolUse));
        receive_diff(&mut app).await;
        assert!(render_app(&app).contains("second.txt"));

        // Needing attention does not take the view away.
        app.handle_hook_event(make_hook("s1", HookEventName::PermissionRequest));
        assert_eq!(app.focus, Focus::Diff);

        app.handle_key(KeyEvent::from(KeyCode::Esc)).await;
        assert_eq!(app.focus, Focus::Sidebar);
        assert!(!render_app(&app).contains("first.txt"));
    }

    #[tokio::test]
    async fn diff_without_sessions_does_nothing() {
        let mut app = app_with_events();
        app.handle_key(KeyEvent::from(KeyCode::Char('v'))).await;
        assert_eq!(app.focus, Focus::Sidebar);
    }

    #[test]
    fn resolve_dir_needs_an_existing_directory() {
        let here = std::env::current_dir().unwrap();
        assert_eq!(resolve_dir(".").unwrap(), here);
        assert_eq!(resolve_dir("src").unwrap(), here.join("src"));
        assert_eq!(resolve_dir(" /tmp ").unwrap(), PathBuf::from("/tmp"));
        assert_eq!(resolve_dir("~").unwrap(), dirs::home_dir().unwrap());
        for bad in ["", "~/no such directory", "missing", "Cargo.toml", "~nobody"] {
            assert!(resolve_dir(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn long_prompts_are_cut_between_characters() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.active_session_id = Some(sid("s1"));
        let prompt = "é".repeat(39) + "——";
        app.session_manager.get_mut(&sid("s1")).unwrap().prompt = prompt;
        app.render(Rect::new(0, 0, 200, 24), &mut Buffer::empty(Rect::new(0, 0, 200, 24)));
        app.session_manager.get_mut(&sid("s1")).unwrap().prompt = "é".repeat(40);
        let area = Rect::new(0, 0, 200, 24);
        let mut buf = Buffer::empty(area);
        app.render(area, &mut buf);
        let text = crate::tui::test_helpers::buffer_to_string(&buf);
        assert!(text.contains(&format!("\"{}\"", "é".repeat(40))), "{text}");
    }

    #[tokio::test]
    async fn dismissed_session_can_ask_for_attention_again() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.handle_hook_event(make_hook("s1", HookEventName::Stop));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::from(KeyCode::Char('d'))).await;
        assert!(app.attention_queue.is_empty());
        app.handle_hook_event(make_hook("s1", HookEventName::PermissionRequest));
        assert_eq!(app.attention_queue.len(), 1);
    }

    #[tokio::test]
    async fn unsent_comments_survive_closing_the_diff() {
        let dir = tempfile::tempdir().unwrap();
        crate::diff::load::tests::sh(dir.path(), "git init -q; echo hello > a.txt");
        let mut app = app_with_events();
        add_fake_session(&mut app, "s1");
        app.session_manager.get_mut(&sid("s1")).unwrap().working_dir = dir.path().into();
        let press = |c| KeyEvent::from(c);
        app.handle_key(press(KeyCode::Char('v'))).await;
        receive_diff(&mut app).await;
        app.handle_key(press(KeyCode::Char('s'))).await;
        assert!(render_app(&app).contains("No comments to send"));
        // `q` is text while a comment is being written.
        for c in "cq".chars() {
            app.handle_key(press(KeyCode::Char(c))).await;
        }
        app.handle_paste("uote\nit\n");
        app.handle_key(press(KeyCode::Enter)).await;
        app.handle_key(press(KeyCode::Esc)).await;
        assert_eq!(app.focus, Focus::Sidebar);

        app.handle_key(press(KeyCode::Char('v'))).await;
        receive_diff(&mut app).await;
        assert!(render_app(&app).contains("quote it"));

        // They are not inserted before the user has seen the session.
        app.handle_key(press(KeyCode::Char('s'))).await;
        assert_eq!(app.focus, Focus::MainArea);
        assert_eq!(app.waiting_comments().len(), 1);
        assert!(render_app(&app).contains("^S insert"));
    }

    #[test]
    fn reminders_do_not_clear_what_the_session_waits_for() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.handle_hook_event(make_hook("s1", HookEventName::PermissionRequest));
        let mut reminder = make_hook("s1", HookEventName::Notification);
        reminder.notification_type = Some("permission_prompt".into());
        app.handle_hook_event(reminder);
        assert_eq!(app.attention_queue.len(), 1);
        assert!(render_app(&app).contains("needs input"));

        app.handle_hook_event(make_hook("s1", HookEventName::Notification));
        assert!(app.attention_queue.is_empty());
    }

    #[test]
    fn prompts_announced_only_by_a_notification_ask_for_attention() {
        for (kind, asks) in [
            ("permission_prompt", true),
            ("elicitation_dialog", true),
            ("elicitation_url_dialog", true),
            ("agent_needs_input", true),
            ("idle_prompt", false),
            ("auth_success", false),
        ] {
            let mut app = make_app();
            add_fake_session(&mut app, "s1");
            app.handle_hook_event(make_hook("s1", HookEventName::PreToolUse));
            let mut event = make_hook("s1", HookEventName::Notification);
            event.tool_name = None;
            event.notification_type = Some(kind.into());
            app.handle_hook_event(event);
            assert_eq!(app.attention_queue.len(), asks as usize, "{kind}");
            assert_eq!(render_app(&app).contains("needs input"), asks, "{kind}");
        }
    }

    #[tokio::test]
    async fn a_dismissed_prompt_stays_dismissed() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.handle_hook_event(make_hook("s1", HookEventName::PermissionRequest));
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::from(KeyCode::Char('d'))).await;
        assert!(!render_app(&app).contains("needs input"));
        let mut reminder = make_hook("s1", HookEventName::Notification);
        reminder.notification_type = Some("permission_prompt".into());
        app.handle_hook_event(reminder);
        assert!(!render_app(&app).contains("needs input"));
    }
}
