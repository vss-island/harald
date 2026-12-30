use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use tokio::sync::mpsc;

use crate::config::{self, DialogKeys, DiffKeys, KeyBindings, SidebarKeys};
use crate::diff::comment::{self, Comment};
use crate::diff::load::{self, LoadedDiff};
use crate::diff::publish;
use crate::diff::view::{DiffView, Move};
use crate::events::queue::AttentionQueue;
use crate::events::types::{HookEvent, HookEventName};
use crate::input::batcher::KeyBatcher;
use crate::host::client::{HostClient, LinkState};
use crate::input::term_keys;
use crate::input::tmux_keys::{self, TmuxKey};
use crate::provider::registry::ProviderRegistry;
use crate::session::manager::SessionManager;
use crate::session::model::{SessionId, SessionStatus};
use crate::session::state_machine::{self, SessionEvent};
use crate::tui::dialogs::{NewSessionDialog, TextInput};
use crate::tui::layout;
use crate::tui::main_area::{HostedArea, MainArea};
use crate::tui::publish::{Progress, PublishDialog};
use crate::tui::sidebar::Sidebar;

/// Which part of the UI has keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus {
    Sidebar,
    MainArea,
    Dialog,
    /// The changes of a session, drawn over the main area.
    Diff,
}

/// Resolved sidebar key action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarAction {
    Quit,
    NewSession,
    MoveDown,
    MoveUp,
    SelectSession,
    SwitchToMain,
    Dismiss,
    KillSession,
    ViewDiff,
}

fn resolve_sidebar_action(key: &KeyEvent, kb: &SidebarKeys) -> Option<SidebarAction> {
    let bindings: &[(&[KeyEvent], SidebarAction)] = &[
        (&kb.force_quit, SidebarAction::Quit),
        (&kb.quit, SidebarAction::Quit),
        (&kb.new_session, SidebarAction::NewSession),
        (&kb.move_down, SidebarAction::MoveDown),
        (&kb.move_up, SidebarAction::MoveUp),
        (&kb.select_session, SidebarAction::SelectSession),
        (&kb.switch_to_main, SidebarAction::SwitchToMain),
        (&kb.dismiss, SidebarAction::Dismiss),
        (&kb.kill_session, SidebarAction::KillSession),
        (&kb.view_diff, SidebarAction::ViewDiff),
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

/// Resolved dialog key action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialogAction {
    Close,
    NextFieldOrComplete,
    SubmitOrAdvance,
}

fn resolve_dialog_action(key: &KeyEvent, dk: &DialogKeys) -> Option<DialogAction> {
    let bindings: &[(&[KeyEvent], DialogAction)] = &[
        (&dk.close, DialogAction::Close),
        (&dk.next_field, DialogAction::NextFieldOrComplete),
        (&dk.submit, DialogAction::SubmitOrAdvance),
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
    pub sidebar_index: usize,
    pub dialog: NewSessionDialog,
    /// Open while the focus is `Focus::Diff`.
    diff: Option<DiffView>,
    /// Drawn over the diff view.
    publish: Option<PublishDialog>,
    publish_runs: u64,
    /// Comments that were not sent before their diff view was closed.
    unsent_comments: HashMap<SessionId, Vec<Comment>>,
    pub last_keypress: Instant,
    pub should_quit: bool,
    pub runtime_dir: PathBuf,
    /// Raw captured pane content for the active session (rendered directly)
    pub captured_content: Option<String>,
    /// Session ID pending kill (processed async in the event loop)
    pub pending_kill: Option<SessionId>,
    /// Shown in the status bar until the next key press.
    error: Option<String>,
    /// Channel for sending events into the main loop (used to spawn hook listeners)
    pub event_tx: Option<mpsc::UnboundedSender<crate::AppEvent>>,
    /// Receiver end — moved into the run_loop
    pub event_rx: mpsc::UnboundedReceiver<crate::AppEvent>,
    /// Batches literal keystrokes to reduce tmux process spawns.
    pub key_batcher: KeyBatcher,
    /// The last input sent to tmux. The next one waits for it.
    tmux_input: Option<tokio::task::JoinHandle<()>>,
    pub keybindings: KeyBindings,
    /// Lines scrolled back from the bottom (0 = live view)
    pub scroll_offset: u16,
    /// Where the active session is drawn, without its border.
    pane_area: Rect,
    idle_threshold: Duration,
}

impl App {
    pub fn new(
        runtime_dir: PathBuf,
        terminal_rows: u16,
        keybindings: KeyBindings,
        registry: Arc<ProviderRegistry>,
    ) -> Self {
        // Create a dummy channel — main() will replace event_tx
        let (_tx, rx) = mpsc::unbounded_channel();
        Self {
            session_manager: SessionManager::new(runtime_dir.clone(), terminal_rows, registry),
            attention_queue: AttentionQueue::new(),
            active_session_id: None,
            focus: Focus::Sidebar,
            sidebar_index: 0,
            dialog: NewSessionDialog::default(),
            diff: None,
            publish: None,
            publish_runs: 0,
            unsent_comments: HashMap::new(),
            last_keypress: Instant::now(),
            should_quit: false,
            runtime_dir,
            captured_content: None,
            pending_kill: None,
            error: None,
            event_tx: None,
            event_rx: rx,
            key_batcher: KeyBatcher::new(),
            tmux_input: None,
            keybindings,
            scroll_offset: 0,
            pane_area: Rect::default(),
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
        }

        // A finished tool call may have changed files.
        let may_change_files = matches!(
            event.hook_event_name,
            HookEventName::PostToolUse | HookEventName::PostToolUseFailure | HookEventName::Stop
        );
        if may_change_files && self.diff.as_ref().is_some_and(|v| v.session_id == session_id) {
            self.load_diff();
        }

        // Auto-switch to highest priority session if user is idle
        if changed {
            self.try_auto_switch();
        }
    }

    /// The active session, if Herald hosts it itself rather than tmux.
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
        self.pane_area = crate::tui::main_area::inner_area(content_area(area));
        if let Some(view) = &mut self.diff {
            view.set_height(self.pane_area.height);
        }
        self.session_manager.set_pane_size(self.pane_area.width, self.pane_area.height);
    }

    /// A hosted session has new output or has ended.
    ///
    /// Returns whether the screen needs drawing.
    pub fn handle_session_update(&mut self, id: &SessionId) -> bool {
        let ended = self.has_ended(id);
        let mut status_changed = false;
        if ended {
            // Nobody can answer it any more.
            status_changed = self.attention_queue.remove(id);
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
        } else {
            self.scroll_offset = self.scroll_offset.saturating_add_signed(lines);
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

    /// Handle pasted text.
    pub fn handle_paste(&mut self, text: &str) {
        self.last_keypress = Instant::now();
        match self.focus {
            Focus::Sidebar => {}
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
                }
            }
            Focus::MainArea => {
                self.scroll_offset = 0;
                if let Some(client) = self.active_hosted() {
                    let bracketed = {
                        let mut screen = client.screen();
                        screen.scroll_to_bottom();
                        screen.bracketed_paste()
                    };
                    client.send_input(term_keys::encode_paste(text, bracketed));
                    return;
                }
                self.flush_key_batch();
                let pane = self
                    .active_session_id
                    .as_ref()
                    .and_then(|id| self.session_manager.get(id))
                    .map(|s| s.tmux_pane_id.0.clone());
                if let Some(pane) = pane {
                    let text = text.replace("\r\n", "\n");
                    self.send_to_tmux(async move {
                        crate::tmux::commands::paste(&pane, &text).await
                    });
                }
            }
        }
    }

    /// Handle a keyboard event.
    ///
    /// When main area is focused, ALL keys go to the tmux pane (except Esc).
    /// When sidebar is focused, keys control herald (n/x/q/j/k/Enter/etc).
    /// Ctrl-C only quits herald from the sidebar — in the main area it goes to Claude.
    pub async fn handle_key(&mut self, key: KeyEvent) {
        self.error = None;
        self.last_keypress = Instant::now();

        match self.focus {
            Focus::MainArea => self.handle_main_area_key(key).await,
            Focus::Dialog => self.handle_dialog_key(key).await,
            Focus::Diff => self.handle_diff_key(key),
            Focus::Sidebar => self.handle_sidebar_key(key),
        }
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) {
        let Some(action) = resolve_sidebar_action(&key, &self.keybindings.sidebar) else {
            return;
        };
        match action {
            SidebarAction::Quit => {
                self.should_quit = true;
            }
            SidebarAction::NewSession => {
                self.dialog.visible = true;
                self.dialog.working_dir.set(
                    std::env::current_dir()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                );
                // Populate provider list from registry
                self.dialog.provider_names = self.session_manager.provider_names();
                self.dialog.provider_index = self.session_manager.default_provider_index();
                // Check if worktree creation is possible
                let wd = PathBuf::from(&self.dialog.working_dir.text);
                self.dialog.worktree_available =
                    crate::worktree::WorktreeManager::can_create_worktree_sync(&wd);
                self.dialog.key_labels = crate::tui::dialogs::DialogKeyLabels {
                    submit: config::format_key(&self.keybindings.dialog.submit[0]),
                    next_field: config::format_key(&self.keybindings.dialog.next_field[0]),
                    close: config::format_key(&self.keybindings.dialog.close[0]),
                };
                self.focus = Focus::Dialog;
            }
            SidebarAction::MoveDown => {
                let count = self.session_manager.session_count();
                if count > 0 {
                    self.sidebar_index = (self.sidebar_index + 1) % count;
                }
            }
            SidebarAction::MoveUp => {
                let count = self.session_manager.session_count();
                if count > 0 {
                    self.sidebar_index = (self.sidebar_index + count - 1) % count;
                }
            }
            SidebarAction::SelectSession => {
                if let Some(session) = self.session_ids().get(self.sidebar_index) {
                    self.active_session_id = Some(session.clone());
                    self.captured_content = None;
                    self.scroll_offset = 0;
                    self.focus = Focus::MainArea;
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
                if let Some(id) = self.session_ids().get(self.sidebar_index).cloned() {
                    self.pending_kill = Some(id);
                }
            }
            SidebarAction::ViewDiff => self.open_diff(),
        }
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
        self.scroll_offset = 0;
        self.focus = Focus::MainArea;
    }

    /// Comments waiting to be inserted into the session on screen.
    fn waiting_comments(&self) -> &[Comment] {
        let id = self.active_session_id.as_ref();
        id.and_then(|id| self.unsent_comments.get(id)).map_or(&[], Vec::as_slice)
    }

    /// Put the comments in the prompt of the session on screen, for the user to
    /// look over and submit.
    async fn insert_comments(&mut self) {
        let Some(id) = self.active_session_id.clone() else { return };
        let prompt = comment::to_prompt(self.waiting_comments());
        match self.insert_prompt(&id, &prompt).await {
            Ok(()) => {
                self.unsent_comments.remove(&id);
            }
            Err(e) => self.error = Some(format!("Not inserted: {e:#}")),
        }
    }

    /// Paste text into a session without submitting it.
    async fn insert_prompt(&mut self, id: &SessionId, text: &str) -> anyhow::Result<()> {
        if self.has_ended(id) {
            anyhow::bail!("the session has ended");
        }
        if let Some(client) = self.session_manager.hosted(id) {
            let mut screen = client.screen();
            // Without this mode, each line break would submit what came before.
            if !screen.bracketed_paste() {
                anyhow::bail!("the session is not ready");
            }
            screen.scroll_to_bottom();
            client.send_input(term_keys::encode_paste(text, true));
            return Ok(());
        }
        let session = self.session_manager.get(id).context("the session is gone")?;
        let pane = session.tmux_pane_id.0.clone();
        self.flush_key_batch();
        if let Some(earlier) = self.tmux_input.take() {
            let _ = earlier.await;
        }
        self.scroll_offset = 0;
        crate::tmux::commands::paste_prompt(&pane, text).await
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
    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        if let Some(view) = &mut self.diff {
            match mouse.kind {
                MouseEventKind::ScrollUp => view.move_cursor(Move::Lines(-3)),
                MouseEventKind::ScrollDown => view.move_cursor(Move::Lines(3)),
                _ => {}
            }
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

    async fn handle_main_area_key(&mut self, key: KeyEvent) {
        // Configurable key returns to sidebar (default: Ctrl+G)
        if !self.waiting_comments().is_empty()
            && config::key_matches(&key, &self.keybindings.main_area.insert_comments)
        {
            self.insert_comments().await;
            return;
        }
        if config::key_matches(&key, &self.keybindings.main_area.return_to_sidebar) {
            self.flush_key_batch();
            self.focus = Focus::Sidebar;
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

        // Any other key resets scroll to live view
        if self.scroll_offset > 0 {
            self.scroll_offset = 0;
        }

        if let Some(client) = self.active_hosted() {
            let app_cursor = {
                let mut screen = client.screen();
                screen.scroll_to_bottom();
                screen.app_cursor_keys()
            };
            if let Some(bytes) = term_keys::encode_key(key, app_cursor) {
                client.send_input(bytes);
            }
            return;
        }

        // Forward all keys to the active tmux pane (including Esc)
        if let Some(ref session_id) = self.active_session_id {
            if let Some(session) = self.session_manager.get(session_id) {
                let pane_str = session.tmux_pane_id.0.clone();
                match tmux_keys::map_key(key) {
                    TmuxKey::Special(k) => {
                        // Flush pending literals before sending a special key
                        self.flush_key_batch();
                        self.send_to_tmux(async move {
                            crate::tmux::commands::send_special_key(&pane_str, &k).await
                        });
                    }
                    TmuxKey::Literal(s) if s.len() == 1 => {
                        // Single char — batch it
                        if let Some(stale) =
                            self.key_batcher.push_literal(&pane_str, &s)
                        {
                            self.send_to_tmux(async move {
                                crate::tmux::commands::send_keys_literal(
                                    &stale.pane_id, &stale.text,
                                )
                                .await
                            });
                        }
                    }
                    TmuxKey::Literal(s) => {
                        // Multi-char literal (e.g. "C-c") — flush batch, send individually
                        self.flush_key_batch();
                        self.send_to_tmux(async move {
                            crate::tmux::commands::send_keys_literal(&pane_str, &s).await
                        });
                    }
                    TmuxKey::Ignored => {}
                }
            }
        }
    }

    /// Flush any pending batched keystrokes to tmux.
    pub fn flush_key_batch(&mut self) {
        if let Some(batch) = self.key_batcher.take() {
            self.send_to_tmux(async move {
                crate::tmux::commands::send_keys_literal(&batch.pane_id, &batch.text).await
            });
        }
    }

    /// Run a tmux command after the ones before it, so input stays in order.
    fn send_to_tmux(&mut self, send: impl std::future::Future<Output = anyhow::Result<()>> + Send + 'static) {
        let earlier = self.tmux_input.take();
        self.tmux_input = Some(tokio::spawn(async move {
            if let Some(earlier) = earlier {
                let _ = earlier.await;
            }
            if let Err(e) = send.await {
                tracing::warn!("input did not reach tmux: {e:#}");
            }
        }));
    }

    async fn handle_dialog_key(&mut self, key: KeyEvent) {
        match resolve_dialog_action(&key, &self.keybindings.dialog) {
            Some(DialogAction::Close) => {
                self.dialog.reset();
                self.focus = Focus::Sidebar;
            }
            Some(DialogAction::NextFieldOrComplete) => {
                if self.dialog.active_field == crate::tui::dialogs::DialogField::WorkingDir {
                    self.dialog.complete_directory_path();
                } else {
                    self.dialog.next_field();
                }
            }
            Some(DialogAction::SubmitOrAdvance) => {
                if self.dialog.active_field == crate::tui::dialogs::DialogField::Prompt
                    && self.dialog.is_valid()
                {
                    let nickname = self.dialog.nickname.text.clone();
                    let prompt = self.dialog.prompt.text.clone();
                    let working_dir = match resolve_dir(&self.dialog.working_dir.text) {
                        Ok(dir) => dir,
                        Err(e) => {
                            self.error = Some(e.to_string());
                            self.dialog.active_field = crate::tui::dialogs::DialogField::WorkingDir;
                            return;
                        }
                    };
                    let provider_id = self.session_manager
                        .provider_id_at(self.dialog.provider_index)
                        .unwrap_or_else(|| "claude-code".to_string());
                    let use_worktree = self.dialog.use_worktree;
                    tracing::info!(
                        nickname = %nickname,
                        prompt = %prompt,
                        dir = %working_dir.display(),
                        provider = %provider_id,
                        worktree = use_worktree,
                        "launching new session"
                    );
                    self.dialog.reset();
                    self.focus = Focus::Sidebar;

                    match self.session_manager.launch(&nickname, &prompt, &working_dir, &provider_id, use_worktree).await {
                        Ok(id) => {
                            tracing::info!(session_id = %id, "session launched");
                            if let Some(ref tx) = self.event_tx {
                                crate::spawn_hook_listener(
                                    &self.runtime_dir,
                                    &id,
                                    tx.clone(),
                                );
                            }
                            self.active_session_id = Some(id);
                            self.focus = Focus::MainArea;
                        }
                        Err(e) => {
                            tracing::error!("failed to launch session: {:#}", e);
                            self.error = Some(format!("Not launched: {e:#}"));
                        }
                    }
                } else {
                    self.dialog.next_field();
                }
            }
            None => {
                // Handle field-specific keys first
                match self.dialog.active_field {
                    crate::tui::dialogs::DialogField::Provider => match key.code {
                        KeyCode::Left => self.dialog.prev_provider(),
                        KeyCode::Right => self.dialog.next_provider(),
                        _ => {}
                    },
                    crate::tui::dialogs::DialogField::Worktree => {
                        if let KeyCode::Char(' ') = key.code {
                            self.dialog.toggle_worktree();
                        }
                    }
                    _ => {
                        // Standard text editing keys for text fields
                        if let Some(input) = self.dialog.active_input() {
                            edit_text(input, &key);
                        }
                    }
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
        // Transition state before killing tmux pane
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

        // Fix active session and sidebar index
        if self.active_session_id.as_ref() == Some(&id) {
            self.active_session_id = self.session_ids().first().cloned();
            self.captured_content = None;
            self.scroll_offset = 0;
        }
        let count = self.session_manager.session_count();
        if count > 0 {
            self.sidebar_index = self.sidebar_index.min(count - 1);
        } else {
            self.sidebar_index = 0;
        }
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

    /// Refresh the active session's pane content from tmux capture-pane.
    pub async fn refresh_active_terminal(&mut self) {
        if self.focus == Focus::Dialog {
            return;
        }

        let Some(ref session_id) = self.active_session_id else {
            self.captured_content = None;
            return;
        };
        let pane_id = match self.session_manager.get(session_id) {
            Some(s) if !s.tmux_pane_id.is_empty() => s.tmux_pane_id.clone(),
            _ => {
                self.captured_content = None;
                return;
            }
        };

        let visible_height = self.session_manager.terminal_rows().saturating_sub(4);
        match crate::tmux::commands::capture_pane_scrolled(
            pane_id.as_str(),
            self.scroll_offset,
            visible_height,
        )
        .await
        {
            Ok(content) => {
                self.captured_content = if content.is_empty() { None } else { Some(content) };
            }
            Err(e) => {
                tracing::warn!(pane_id = %pane_id, "capture-pane failed: {}", e);
            }
        }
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
        if matches!(self.focus, Focus::MainArea | Focus::Diff) {
            return;
        }
        // Only auto-switch if user is idle
        if !self.is_idle() {
            return;
        }
        if let Some(entry) = self.attention_queue.peek() {
            self.active_session_id = Some(entry.session_id.clone());
            if let Some(idx) = self.session_ids().iter().position(|id| id == &entry.session_id) {
                self.sidebar_index = idx;
            }
            self.focus = Focus::MainArea;
        }
    }

    fn is_idle(&self) -> bool {
        Instant::now().duration_since(self.last_keypress) > self.idle_threshold
    }

    /// Point the sidebar at the session that is on screen.
    pub fn select_active_session(&mut self) {
        let ids = self.session_ids();
        if let Some(index) = ids.iter().position(|id| self.active_session_id.as_ref() == Some(id)) {
            self.sidebar_index = index;
        }
    }

    /// Get sorted session IDs (stable ordering for sidebar).
    fn session_ids(&self) -> Vec<SessionId> {
        let mut ids: Vec<SessionId> = self
            .session_manager
            .sessions()
            .map(|s| s.id.clone())
            .collect();
        ids.sort_by(|a, b| a.0.cmp(&b.0));
        ids
    }

    /// Render the full UI.
    pub fn render(&self, area: Rect, buf: &mut Buffer) {
        let (main_area, sidebar_area) = layout::split_main_sidebar(area);
        let (content_area, status_area) = layout::split_content_status(main_area);

        // Render sidebar
        let session_ids = self.session_ids();
        let sessions: Vec<&crate::session::model::Session> = session_ids
            .iter()
            .filter_map(|id| self.session_manager.get(id))
            .collect();
        let sidebar = Sidebar::new(
            &sessions,
            self.active_session_id.as_ref().map(|id| id.as_str()),
            self.sidebar_index,
            self.focus == Focus::Sidebar,
        );
        Widget::render(sidebar, sidebar_area, buf);

        // Render main area with raw captured content
        let title = if let Some(ref id) = self.active_session_id {
            self.session_manager
                .get(id)
                .map(|s| {
                    let age = format_elapsed(s.created_at.elapsed());
                    let dir = short_path(&s.working_dir);
                    if s.prompt.is_empty() {
                        format!("{} — {} — {}", s.nickname, dir, age)
                    } else {
                        let mut prompt: String = s.prompt.chars().take(40).collect();
                        if s.prompt.chars().nth(40).is_some() {
                            prompt.pop();
                            prompt.push('…');
                        }
                        format!("{} — {} — {} — \"{}\"", s.nickname, dir, age, prompt)
                    }
                })
                .unwrap_or_else(|| "herald".to_string())
        } else {
            "herald".to_string()
        };
        if let Some(view) = &self.diff {
            view.render(content_area, buf);
            if let Some(dialog) = &self.publish {
                Widget::render(dialog, content_area, buf);
            }
        } else if let Some(client) = self.active_hosted() {
            client.clear_dirty();
            let mut screen = client.screen();
            HostedArea::new(&mut screen, &title).render(content_area, buf);
        } else {
            let main = MainArea::new(self.captured_content.clone(), title, self.scroll_offset);
            Widget::render(main, content_area, buf);
        }

        // Render dialog overlay if visible
        if self.dialog.visible {
            Widget::render(&self.dialog, area, buf);
        }

        // Render status bar
        let focus_label = match self.focus {
            Focus::Sidebar => "SIDEBAR",
            Focus::MainArea => "TERMINAL",
            Focus::Dialog => "NEW SESSION",
            Focus::Diff => "CHANGES",
        };
        let attention_count = self.attention_queue.entries_sorted().iter()
            .filter(|e| self.session_manager.get(&e.session_id).is_some())
            .count();
        let hints = if self.focus == Focus::Diff {
            let keys = &self.keybindings.diff;
            format!(
                "{}:close {}:comment {}:send {}:publish {}:scope",
                config::format_key(&keys.close[0]),
                config::format_key(&keys.comment[0]),
                config::format_key(&keys.send_comments[0]),
                config::format_key(&keys.publish[0]),
                config::format_key(&keys.switch_scope[0]),
            )
        } else if self.focus == Focus::MainArea && !self.waiting_comments().is_empty() {
            let keys = &self.keybindings.main_area;
            format!(
                "{}:insert comments {}:sidebar",
                config::format_key(&keys.insert_comments[0]),
                config::format_key(&keys.return_to_sidebar[0]),
            )
        } else {
            format!(
                "{}:quit {}:new {}:kill {}:changes {}:sidebar",
                config::format_key(&self.keybindings.sidebar.quit[0]),
                config::format_key(&self.keybindings.sidebar.new_session[0]),
                config::format_key(&self.keybindings.sidebar.kill_session[0]),
                config::format_key(&self.keybindings.sidebar.view_diff[0]),
                config::format_key(&self.keybindings.main_area.return_to_sidebar[0]),
            )
        };
        let status_bar = crate::tui::status_bar::StatusBar::new(
            focus_label, self.session_manager.session_count(), attention_count, &hints,
        )
        .error(self.error.as_deref());
        Widget::render(status_bar, status_area, buf);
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

/// Turn what the user typed into the full path of an existing directory.
fn resolve_dir(text: &str) -> anyhow::Result<PathBuf> {
    let text = text.trim();
    let dir = match (text.strip_prefix('~'), dirs::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(text),
    };
    if text.is_empty() || !dir.is_dir() {
        anyhow::bail!("Not a directory: {text:?}");
    }
    Ok(std::path::absolute(dir)?)
}

/// The part of the terminal that shows the active session, with its border.
fn content_area(area: Rect) -> Rect {
    layout::split_content_status(layout::split_main_sidebar(area).0).0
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
    use crossterm::event::KeyModifiers;

    fn test_registry() -> Arc<crate::provider::registry::ProviderRegistry> {
        let mut registry = crate::provider::registry::ProviderRegistry::new();
        registry.register(Box::new(crate::provider::claude_code::ClaudeCodeProvider));
        Arc::new(registry)
    }

    fn make_app() -> App {
        App::new(
            PathBuf::from("/tmp/herald-test"),
            24,
            crate::config::KeyBindings::default(),
            test_registry(),
        )
    }

    fn sid(s: &str) -> SessionId {
        SessionId(s.to_string())
    }

    fn add_fake_session(app: &mut App, session_id: &str) {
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

    fn make_hook(session_id: &str, name: HookEventName) -> HookEvent {
        HookEvent {
            session_id: sid(session_id),
            hook_event_name: name,
            tool_name: Some("Edit".to_string()),
            tool_use_id: Some("t1".to_string()),
            tool_input: None,
            cwd: None,
            notification_type: None,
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
    async fn tmux_input_stays_in_order() {
        let mut app = make_app();
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        // The first takes longest, and a failure does not stop the rest.
        for (text, delay) in [("typed", 30), ("pasted", 5), ("Enter", 0)] {
            let sent = sent.clone();
            app.send_to_tmux(async move {
                tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                sent.lock().unwrap().push(text);
                anyhow::bail!("tmux is gone")
            });
        }
        app.tmux_input.take().unwrap().await.unwrap();
        assert_eq!(*sent.lock().unwrap(), ["typed", "pasted", "Enter"]);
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

    #[tokio::test]
    async fn n_opens_dialog() {
        let mut app = make_app();
        app.handle_key(KeyEvent::from(KeyCode::Char('n'))).await;
        assert_eq!(app.focus, Focus::Dialog);
        assert!(app.dialog.visible);
    }

    #[tokio::test]
    async fn esc_closes_dialog() {
        let mut app = make_app();
        app.focus = Focus::Dialog;
        app.dialog.visible = true;
        app.handle_key(KeyEvent::from(KeyCode::Esc)).await;
        assert_eq!(app.focus, Focus::Sidebar);
        assert!(!app.dialog.visible);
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
            PathBuf::from("/tmp/herald-test"),
            24, kb, test_registry(),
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
            PathBuf::from("/tmp/herald-test"),
            24, kb, test_registry(),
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
        app.dialog.visible = true;
        app.dialog.nickname.set("new-task".into());
        let output = render_app(&app);
        insta::assert_snapshot!(output);
    }

    // ── Scroll tests ────────────────��──────────────────────────

    #[test]
    fn mouse_scroll_up_increments_offset() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(mouse);
        assert_eq!(app.scroll_offset, 3);
        app.handle_mouse(mouse);
        assert_eq!(app.scroll_offset, 6);
    }

    #[test]
    fn mouse_scroll_down_decrements_offset() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        app.scroll_offset = 10;
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(mouse);
        assert_eq!(app.scroll_offset, 7);
    }

    #[test]
    fn mouse_scroll_down_saturates_at_zero() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        app.scroll_offset = 1;
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(mouse);
        assert_eq!(app.scroll_offset, 0);
    }

    #[test]
    fn mouse_scroll_ignored_in_sidebar() {
        let mut app = make_app();
        app.focus = Focus::Sidebar;
        let mouse = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(mouse);
        assert_eq!(app.scroll_offset, 0);
    }

    #[tokio::test]
    async fn typing_resets_scroll_offset() {
        let mut app = make_app();
        add_fake_session(&mut app, "s1");
        app.active_session_id = Some(sid("s1"));
        app.focus = Focus::MainArea;
        app.scroll_offset = 20;
        // Any non-scroll key should reset to 0
        app.handle_key(KeyEvent::from(KeyCode::Char('a'))).await;
        assert_eq!(app.scroll_offset, 0);
    }

    #[tokio::test]
    async fn pageup_increments_scroll_offset() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        app.handle_key(KeyEvent::from(KeyCode::PageUp)).await;
        assert_eq!(app.scroll_offset, 5);
    }

    #[tokio::test]
    async fn pagedown_decrements_scroll_offset() {
        let mut app = make_app();
        app.focus = Focus::MainArea;
        app.scroll_offset = 10;
        app.handle_key(KeyEvent::from(KeyCode::PageDown)).await;
        assert_eq!(app.scroll_offset, 5);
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
        assert!(render_app(&app).contains("C-s:insert"));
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
