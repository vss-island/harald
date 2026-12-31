//! Writing to a session without opening it.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};

use super::{edit_text, App, Focus};
use crate::input::term_keys;
use crate::provider::PromptLine;
use crate::session::model::{AttentionReason, Said, SessionId, SessionStatus};
use crate::tui::reply::{ReplyBox, ReplyView, Sending};

/// How long a session may take to show what was written to it.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

impl App {
    /// Write to the session selected in the sidebar.
    pub(super) fn reply_to_selected(&mut self) {
        if let Some(id) = self.session_ids().get(self.sidebar_index).cloned() {
            self.open_reply(id);
        }
    }

    /// Write to the other session that had news last.
    pub(super) fn reply_to_another(&mut self) {
        let news = |id: &SessionId| match &self.session_manager.get(id)?.status {
            _ if self.is_set_aside(id) => None,
            SessionStatus::NeedsAttention { since, reason } => {
                // Claude Code goes on by itself after the error of a tool. One
                // without a tool has ended the turn.
                let goes_on = matches!(reason, AttentionReason::ToolError { tool_name, .. } if !tool_name.is_empty());
                Some((!goes_on, *since))
            }
            _ => None,
        };
        let mut others = self.sessions_to_write_to();
        others.retain(|id| self.active_session_id.as_ref() != Some(id));
        // The first one, if none has news.
        match others.into_iter().rev().max_by_key(news) {
            Some(id) => self.open_reply(id),
            None => self.error = Some("There is no other session to write to".to_string()),
        }
    }

    /// All of them, whether or not the ones set aside are listed.
    fn sessions_to_write_to(&self) -> Vec<SessionId> {
        let mut ids = self.open_session_ids();
        ids.extend(self.set_aside_sessions().iter().map(|s| s.id.clone()));
        ids
    }

    fn open_reply(&mut self, id: SessionId) {
        if self.focus != Focus::Reply {
            self.focus_before_reply = self.focus;
        }
        self.focus = Focus::Reply;
        // One that is still on its way comes first, and takes a moment.
        if self.reply.as_ref().is_some_and(|r| r.sending.is_some()) {
            return;
        }
        self.keep_draft();
        let draft = self.reply_drafts.remove(&id).unwrap_or_default();
        self.reply = Some(ReplyBox::new(id, draft));
    }

    /// Keep what was written, for when the box opens again for this session.
    fn keep_draft(&mut self) {
        if let Some(reply) = self.reply.take().filter(|r| !r.input.text.trim().is_empty()) {
            self.reply_drafts.insert(reply.target, reply.input);
        }
    }

    /// A message that is on its way is still sent, out of sight.
    pub(super) fn close_reply(&mut self) {
        if self.reply.as_ref().is_some_and(|r| r.sending.is_none()) {
            self.keep_draft();
        }
        self.leave_reply();
    }

    fn leave_reply(&mut self) {
        if self.focus == Focus::Reply {
            self.focus = self.focus_before_reply;
        }
    }

    pub(super) fn reply_view(&self) -> Option<ReplyView<'_>> {
        let reply = self.reply.as_ref().filter(|_| self.focus == Focus::Reply)?;
        let session = self.session_manager.get(&reply.target)?;
        Some(ReplyView { reply, session, others: self.session_manager.sessions().count() > 1 })
    }

    pub(super) fn handle_reply_key(&mut self, key: KeyEvent) {
        let Some(reply) = &mut self.reply else { return };
        if reply.sending.is_some() {
            // The rest takes a moment, and another message would mix with it.
            if key.code == KeyCode::Esc {
                self.close_reply();
            }
            return;
        }
        let id = reply.target.clone();
        let asks = self.session_manager.get(&id).is_some_and(|s| s.question().is_some());
        match key.code {
            KeyCode::Esc => self.close_reply(),
            KeyCode::Tab => self.open_reply_target(id),
            // The question may have come up a moment ago, while the user wrote.
            KeyCode::Enter if asks => {
                self.error = Some("It waits for a choice. Tab opens it".to_string());
            }
            KeyCode::Enter => self.send_reply(),
            KeyCode::Up | KeyCode::Down => self.step_reply_target(key.code == KeyCode::Down),
            KeyCode::PageUp => self.scroll_reply(5),
            KeyCode::PageDown => self.scroll_reply(-5),
            // It is not shown, so it can't be written either.
            _ if asks => {}
            _ => edit_text(&mut reply.input, &key),
        }
    }

    fn open_reply_target(&mut self, id: SessionId) {
        self.close_reply();
        self.open_session(id);
    }

    fn step_reply_target(&mut self, down: bool) {
        let ids = self.sessions_to_write_to();
        let Some(index) = self.reply.as_ref().and_then(|r| ids.iter().position(|id| *id == r.target))
        else {
            return;
        };
        let step = if down { 1 } else { ids.len() - 1 };
        self.reply_to(ids[(index + step) % ids.len()].clone());
    }

    /// Write to this session instead, keeping what was written for the other.
    pub(super) fn reply_to(&mut self, id: SessionId) {
        if self.reply.as_ref().is_some_and(|r| r.sending.is_none() && r.target != id) {
            self.open_reply(id);
        }
    }

    pub(super) fn scroll_reply(&mut self, lines: isize) {
        let content = super::content_area(self.screen_area);
        let most = self.reply_view().map_or(0, |view| view.max_scroll(content));
        if let Some(reply) = &mut self.reply {
            reply.scrolled = reply.scrolled.min(most).saturating_add_signed(lines).min(most);
        }
    }

    pub(super) fn paste_into_reply(&mut self, text: &str) {
        let asks = self.reply_view().is_some_and(|v| v.session.question().is_some());
        if let Some(reply) = self.reply.as_mut().filter(|r| r.sending.is_none() && !asks) {
            for c in text.trim_end().replace("\r\n", "\n").replace('\r', "\n").chars() {
                reply.input.insert(if c.is_control() && c != '\n' { ' ' } else { c });
            }
        }
    }

    /// Put the message in the session's prompt. Enter follows once it shows
    /// there: anywhere else, such as in a question that has just come up, Enter
    /// would choose something.
    fn send_reply(&mut self) {
        let Some(reply) = &self.reply else { return };
        let id = reply.target.clone();
        let text = reply.input.text.trim();
        if text.is_empty() {
            self.error = Some("Write a message first".to_string());
            return;
        }
        // Both would leave the text in the prompt: Enter after a `\` starts a
        // new line there, and a `!` turns the rest into a shell command.
        if text.starts_with('!') || text.ends_with('\\') {
            self.error = Some("A message can't start with ! or end with \\ here".to_string());
            return;
        }
        let problem = if self.has_ended(&id) {
            Some("has ended")
        } else {
            match self.session_manager.prompt_line(&id) {
                PromptLine::Empty => None,
                PromptLine::Text => Some("has a message in its prompt that was not sent. Tab opens it"),
                PromptLine::Hidden => Some("is not ready for a message. Tab opens it"),
            }
        };
        let (Some(session), Some(client)) =
            (self.session_manager.get(&id), self.session_manager.hosted(&id))
        else {
            return;
        };
        if let Some(problem) = problem {
            self.error = Some(format!("{} {problem}", session.nickname));
            return;
        }
        for piece in pieces(text) {
            client.send_input(term_keys::encode_paste(piece, true));
        }
        if let Some(reply) = &mut self.reply {
            reply.sending = Some(Sending { since: Instant::now(), entered: false, before: None });
        }
        self.continue_reply();
    }

    /// Take the next step in sending a message, if the session is ready for it.
    /// Returns whether that changed what is on screen.
    pub fn continue_reply(&mut self) -> bool {
        let Some(reply) = &mut self.reply else { return false };
        let Some(sending) = &mut reply.sending else { return false };
        let id = &reply.target;
        let (Some(session), Some(client)) =
            (self.session_manager.get(id), self.session_manager.hosted(id))
        else {
            // It was killed.
            self.reply = None;
            self.leave_reply();
            return true;
        };
        // Sessions that are not on screen report nothing new until this.
        client.clear_dirty();
        let line = self.session_manager.prompt_line(id);
        // The news of a question can be here before the question is on screen.
        let asks = session.question().is_some();
        if !sending.entered && line == PromptLine::Text && !asks {
            client.send_input(b"\r".to_vec());
            let before = session.last_said.clone();
            *sending = Sending { since: Instant::now(), entered: true, before };
            false
        } else if sending.entered && line != PromptLine::Text {
            // A quick answer can be here already, and is the later of the two.
            if session.last_said == sending.before {
                let said = Said::new(true, reply.input.text.trim());
                let id = id.clone();
                self.session_manager.set_last_said(&id, said);
            }
            self.reply = None;
            self.leave_reply();
            true
        } else if sending.since.elapsed() > SEND_TIMEOUT {
            reply.sending = None;
            self.error =
                Some(format!("{} did not take the message. Tab opens it", session.nickname));
            if self.focus != Focus::Reply {
                self.keep_draft();
            }
            true
        } else {
            false
        }
    }
}

/// The message in parts that Claude Code takes for typed text. It marks longer
/// pastes, and ones with more lines, as material that the user did not write.
fn pieces(text: &str) -> Vec<&str> {
    const LENGTH: usize = 200;
    let mut pieces = Vec::new();
    for line in text.split_inclusive('\n') {
        let mut rest = line;
        while let Some((end, _)) = rest.char_indices().nth(LENGTH) {
            pieces.push(&rest[..end]);
            rest = &rest[end..];
        }
        pieces.push(rest);
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{add_fake_session, make_app, make_hook, sid};
    use crate::events::types::HookEventName::{self, *};
    use crossterm::event::KeyModifiers;

    /// The sessions s1 to s3 with s1 on screen, after these events.
    fn app_after(events: &[(&str, HookEventName)]) -> App {
        let mut app = make_app();
        for id in ["s1", "s2", "s3"] {
            add_fake_session(&mut app, id);
        }
        app.open_session(sid("s1"));
        for (id, name) in events {
            let mut event = make_hook(id, name.clone());
            event.tool_name.take_if(|_| *name == StopFailure);
            event.last_assistant_message = (*name == Stop).then(|| format!("{id} is done"));
            app.handle_hook_event(event);
        }
        app
    }

    async fn press(app: &mut App, code: KeyCode) {
        app.handle_key(code.into()).await;
    }

    async fn alt_r(app: &mut App) {
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT)).await;
    }

    fn target(app: &App) -> Option<&str> {
        app.reply.as_ref().map(|r| r.target.as_str())
    }

    #[tokio::test]
    async fn the_box_opens_for_the_session_with_the_latest_news() {
        for (events, wanted) in [
            (&[][..], "s2"),
            (&[("s2", Stop), ("s3", Stop), ("s1", Stop)], "s3"),
            (&[("s3", Stop), ("s2", Stop)], "s2"),
            (&[("s3", PermissionRequest), ("s2", UserPromptSubmit)], "s3"),
            (&[("s3", Stop), ("s2", PostToolUseFailure)], "s3"),
            (&[("s3", Stop), ("s2", StopFailure)], "s2"),
        ] {
            let mut app = app_after(events);
            alt_r(&mut app).await;
            assert_eq!(target(&app), Some(wanted), "{events:?}");
        }
        // One that is set aside is offered last.
        let mut app = app_after(&[("s2", Stop)]);
        app.session_manager.get_mut(&sid("s2")).unwrap().set_aside = Some(1);
        alt_r(&mut app).await;
        assert_eq!(target(&app), Some("s3"));
        press(&mut app, KeyCode::Down).await;
        assert_eq!(target(&app), Some("s2"));
        press(&mut app, KeyCode::Down).await;
        assert_eq!(target(&app), Some("s1"));

        let mut alone = make_app();
        add_fake_session(&mut alone, "s1");
        alone.open_session(sid("s1"));
        alt_r(&mut alone).await;
        assert!(alone.reply.is_none() && alone.error.is_some());
    }

    #[tokio::test]
    async fn drafts_are_kept_for_each_session() {
        let mut app = app_after(&[]);
        alt_r(&mut app).await;
        app.handle_paste("one\r\ntwo\n");
        press(&mut app, KeyCode::Down).await;
        assert_eq!((target(&app), app.reply.as_ref().unwrap().input.text.as_str()), (Some("s3"), ""));
        press(&mut app, KeyCode::Char('x')).await;
        press(&mut app, KeyCode::Esc).await;
        // Back in the session that the user came from.
        assert_eq!((app.focus, app.active_session_id.clone()), (Focus::MainArea, Some(sid("s1"))));

        app.focus = Focus::Sidebar;
        app.sidebar_index = 1;
        press(&mut app, KeyCode::Char('r')).await;
        assert_eq!(app.reply.as_ref().unwrap().input.text, "one\ntwo");
        press(&mut app, KeyCode::Esc).await;
        assert_eq!(app.focus, Focus::Sidebar);
        assert_eq!(app.reply_drafts.len(), 2);
    }

    #[tokio::test]
    async fn a_question_that_comes_up_gets_no_keys() {
        let mut app = app_after(&[("s2", Stop)]);
        alt_r(&mut app).await;
        press(&mut app, KeyCode::Char('a')).await;
        app.handle_hook_event(make_hook("s2", PermissionRequest));
        for code in [KeyCode::Char('1'), KeyCode::Enter] {
            press(&mut app, code).await;
        }
        app.handle_paste("b");
        assert_eq!(app.reply.as_ref().unwrap().input.text, "a");
        assert!(app.reply.as_ref().unwrap().sending.is_none() && app.error.is_some());
        press(&mut app, KeyCode::Tab).await;
        assert_eq!((app.focus, app.active_session_id.clone()), (Focus::MainArea, Some(sid("s2"))));
    }

    #[tokio::test]
    async fn a_message_that_can_not_be_sent_stays() {
        let mut app = app_after(&[("s2", Stop)]);
        let paths = crate::host::spec::HostPaths::new(std::path::Path::new("/nonexistent"), "s2");
        let client = crate::host::client::HostClient::lost(&paths, "gone");
        app.session_manager.insert_test_client(sid("s2"), client);
        alt_r(&mut app).await;
        press(&mut app, KeyCode::Enter).await;
        assert_eq!(app.error.as_deref(), Some("Write a message first"));
        for text in ["!ls", "a\\"] {
            app.reply.as_mut().unwrap().input.set(text.into());
            press(&mut app, KeyCode::Enter).await;
            assert!(app.error.as_ref().unwrap().contains("can't start"), "{text}");
        }
        app.reply.as_mut().unwrap().input.set("a".into());
        press(&mut app, KeyCode::Enter).await;
        assert!(app.error.as_ref().unwrap().contains("has ended"));
        assert_eq!(app.reply.as_ref().unwrap().input.text, "a");
    }

    /// Writing "hi" to s2, whose screen shows this prompt. Its input goes nowhere.
    async fn app_sending(prompt: &str) -> App {
        let mut app = app_after(&[("s2", Stop)]);
        show_prompt(&mut app, prompt);
        alt_r(&mut app).await;
        let reply = app.reply.as_mut().unwrap();
        reply.input.set("hi".into());
        reply.sending = Some(Sending { since: Instant::now(), entered: false, before: None });
        app
    }

    fn show_prompt(app: &mut App, prompt: &str) {
        let paths = crate::host::spec::HostPaths::new(std::path::Path::new("/nonexistent"), "s2");
        let rule = "─".repeat(80);
        let screen = format!("{rule}\r\n❯ {prompt}\r\n{rule}\r\n");
        let client = crate::host::client::HostClient::showing(&paths, &screen);
        app.session_manager.insert_test_client(sid("s2"), client);
    }

    fn entered(app: &App) -> bool {
        app.reply.as_ref().unwrap().sending.as_ref().unwrap().entered
    }

    fn last_said(app: &App) -> &str {
        &app.session_manager.get(&sid("s2")).unwrap().last_said.as_ref().unwrap().text
    }

    #[tokio::test]
    async fn enter_is_not_pressed_once_a_question_is_known() {
        let mut app = app_sending("hi").await;
        app.handle_hook_event(make_hook("s2", PermissionRequest));
        app.continue_reply();
        assert!(!entered(&app));

        let mut app = app_sending("").await;
        app.continue_reply();
        assert!(!entered(&app));
        show_prompt(&mut app, "hi");
        app.continue_reply();
        assert!(entered(&app));
    }

    #[tokio::test]
    async fn a_message_is_sent_after_the_box_was_closed() {
        let mut app = app_sending("hi").await;
        press(&mut app, KeyCode::Esc).await;
        assert!(app.focus == Focus::MainArea && app.reply_view().is_none());
        app.continue_reply();
        assert!(entered(&app));
        // Opening the box again shows it, instead of a draft to send twice.
        alt_r(&mut app).await;
        assert!(app.reply_view().is_some() && entered(&app));
        press(&mut app, KeyCode::Esc).await;
        show_prompt(&mut app, "");
        assert!(app.continue_reply());
        assert!(app.reply.is_none() && app.reply_drafts.is_empty());
        assert_eq!((app.focus, last_said(&app)), (Focus::MainArea, "hi"));

        // One that is not taken becomes a draft again.
        let mut app = app_sending("").await;
        press(&mut app, KeyCode::Esc).await;
        let long_ago = Instant::now().checked_sub(SEND_TIMEOUT * 2).unwrap();
        app.reply.as_mut().unwrap().sending.as_mut().unwrap().since = long_ago;
        assert!(app.continue_reply());
        assert!(app.reply.is_none() && app.error.is_some());
        assert_eq!(app.reply_drafts[&sid("s2")].text, "hi");
    }

    #[tokio::test]
    async fn an_answer_that_came_first_stays_the_latest_message() {
        let mut app = app_sending("hi").await;
        app.continue_reply();
        let mut stop = make_hook("s2", Stop);
        stop.last_assistant_message = Some("hello".into());
        app.handle_hook_event(stop);
        show_prompt(&mut app, "");
        assert!(app.continue_reply());
        assert_eq!(last_said(&app), "hello");
    }

    #[test]
    fn the_latest_message_and_question_are_remembered() {
        let mut submit = make_hook("s2", UserPromptSubmit);
        submit.prompt = Some("add a cart".into());
        let mut app = app_after(&[]);
        let preview = |app: &App| app.session_manager.get(&sid("s2")).unwrap().preview();
        assert_eq!(preview(&app), None);
        app.handle_hook_event(submit);
        assert_eq!(preview(&app).as_deref(), Some("You: add a cart"));
        let mut ask = make_hook("s2", PermissionRequest);
        ask.tool_input = Some(serde_json::json!({ "file_path": "cart.rs" }));
        app.handle_hook_event(ask);
        assert_eq!(preview(&app).as_deref(), Some("Edit: cart.rs"));
        let mut stop = make_hook("s2", Stop);
        stop.last_assistant_message = Some("\n## Added `cart.rs`\nIt works.".into());
        app.handle_hook_event(stop);
        assert_eq!(preview(&app).as_deref(), Some("Added cart.rs"));
    }

    #[test]
    fn long_messages_are_sent_in_pieces() {
        for text in ["a", "a\n\nb", &"wörd ".repeat(200), &"line\n".repeat(50)] {
            let pieces = pieces(text);
            assert_eq!(pieces.concat(), text);
            assert!(pieces.iter().all(|p| p.chars().count() <= 200 && p.lines().count() <= 1));
        }
    }
}
