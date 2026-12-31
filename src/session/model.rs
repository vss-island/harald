use std::borrow::Borrow;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Strongly-typed session identifier (UUID string).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
pub struct SessionId(pub String);

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl SessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for SessionId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// Status of an AI coding session.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionStatus {
    Starting,
    Running { last_activity: Instant },
    NeedsAttention { reason: AttentionReason, since: Instant },
    Stopped,
    Error { message: String },
}

impl SessionStatus {
    /// Whether the session can't go on without an answer from the user.
    pub fn waits_for_answer(&self) -> bool {
        matches!(
            self,
            Self::NeedsAttention { reason: AttentionReason::PermissionPrompt { .. }, .. }
        )
    }

    /// Whether the session still has something to finish.
    pub fn is_in_a_turn(&self) -> bool {
        matches!(self, Self::Running { .. }) || self.waits_for_answer()
    }
}

/// Why a session needs human attention.
#[derive(Debug, Clone, PartialEq)]
pub enum AttentionReason {
    PermissionPrompt {
        tool_name: String,
        tool_use_id: Option<String>,
    },
    ToolError {
        tool_name: String,
        error: String,
    },
    Completed,
}

/// The latest message of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    /// Otherwise the session said it.
    pub by_user: bool,
    pub text: String,
}

impl Said {
    /// Enough for a long answer, without keeping everything that was pasted.
    const LIMIT: usize = 20_000;

    pub fn new(by_user: bool, text: &str) -> Self {
        Self { by_user, text: text.trim().chars().take(Self::LIMIT).collect() }
    }
}

/// A managed AI coding session.
pub struct Session {
    pub id: SessionId,
    pub nickname: String,
    /// The user's first message. Empty if it is not known.
    pub prompt: String,
    pub working_dir: PathBuf,
    pub provider_id: String,
    pub worktree_path: Option<PathBuf>,
    /// Canonical git toplevel of `working_dir`. Populated when a worktree was
    /// created so that cleanup on kill can call WorktreeManager::remove with
    /// an explicit repo path, rather than inferring from the worktree's
    /// parent chain (which no longer points at the source repo under the
    /// central `<data>/harald/worktrees/` layout).
    pub repo_path: Option<PathBuf>,
    /// The name is a placeholder until the user's first message.
    pub unnamed: bool,
    pub last_said: Option<Said>,
    /// What the last permission prompt or question is about.
    pub asks: Option<String>,
    /// When the user set it aside, in seconds since the Unix epoch. It is then
    /// listed apart from the others, until something happens in it.
    pub set_aside: Option<u64>,
    pub status: SessionStatus,
    pub created_at: Instant,
}

impl Session {
    pub fn new(
        id: SessionId,
        nickname: String,
        prompt: String,
        working_dir: PathBuf,
        provider_id: String,
    ) -> Self {
        Self {
            id,
            nickname,
            prompt,
            working_dir,
            provider_id,
            worktree_path: None,
            repo_path: None,
            unnamed: false,
            last_said: None,
            asks: None,
            set_aside: None,
            status: SessionStatus::Starting,
            created_at: Instant::now(),
        }
    }

    /// The question the session waits for an answer to, if it is a prompt that
    /// takes a choice and not a message.
    pub fn question(&self) -> Option<String> {
        let SessionStatus::NeedsAttention {
            reason: AttentionReason::PermissionPrompt { tool_name, .. },
            ..
        } = &self.status
        else {
            return None;
        };
        Some(match (&self.asks, tool_name.as_str()) {
            (Some(question), "AskUserQuestion") => question.clone(),
            (Some(subject), tool) => format!("{tool}: {subject}"),
            (None, "") => "It asks a question".to_string(),
            (None, tool) => format!("Wants to use {tool}"),
        })
    }

    /// Where the conversation stands, in one line for the sidebar.
    pub fn preview(&self) -> Option<String> {
        let text = match (self.question(), &self.last_said) {
            (Some(question), _) => question,
            (None, Some(said)) if said.by_user => format!("You: {}", said.text),
            (None, Some(said)) => said.text.clone(),
            (None, None) => return None,
        };
        // Long enough for any sidebar. This runs on every redraw.
        let line = text.lines().map(|l| l.trim_start_matches(['#', '>', ' '])).find(|l| !l.is_empty())?;
        Some(line.chars().filter(|c| !matches!(c, '*' | '`')).take(300).collect())
    }

    /// Short status label for the sidebar.
    pub fn status_label(&self) -> &str {
        match &self.status {
            // It waits for the first message, usually after a moment.
            SessionStatus::Starting => "ready",
            SessionStatus::Running { .. } => "running",
            SessionStatus::NeedsAttention { reason, .. } => match reason {
                AttentionReason::PermissionPrompt { .. } => "needs input",
                AttentionReason::ToolError { .. } => "error",
                AttentionReason::Completed => "done",
            },
            SessionStatus::Stopped => "stopped",
            SessionStatus::Error { .. } => "error",
        }
    }
}

#[cfg(test)]
impl Session {
    pub fn is_alive(&self) -> bool {
        !matches!(
            self.status,
            SessionStatus::Stopped | SessionStatus::Error { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_session_starts_in_starting_state() {
        let s = Session::new(
            SessionId("id1".into()),
            "test".into(),
            "fix tests".into(),
            PathBuf::from("/tmp"),
            "claude-code".into(),
        );
        assert!(matches!(s.status, SessionStatus::Starting));
        assert!(s.is_alive());
    }

    #[test]
    fn stopped_session_is_not_alive() {
        let mut s = Session::new(
            SessionId("id1".into()),
            "test".into(),
            "fix tests".into(),
            PathBuf::from("/tmp"),
            "claude-code".into(),
        );
        s.status = SessionStatus::Stopped;
        assert!(!s.is_alive());
    }

    #[test]
    fn status_labels() {
        let mut s = Session::new(
            SessionId("id1".into()),
            "test".into(),
            "prompt".into(),
            PathBuf::from("/tmp"),
            "claude-code".into(),
        );
        assert_eq!(s.status_label(), "ready");

        s.status = SessionStatus::Running {
            last_activity: Instant::now(),
        };
        assert_eq!(s.status_label(), "running");

        s.status = SessionStatus::NeedsAttention {
            reason: AttentionReason::PermissionPrompt {
                tool_name: "Edit".into(),
                tool_use_id: None,
            },
            since: Instant::now(),
        };
        assert_eq!(s.status_label(), "needs input");

        s.status = SessionStatus::NeedsAttention {
            reason: AttentionReason::ToolError {
                tool_name: "Bash".into(),
                error: "fail".into(),
            },
            since: Instant::now(),
        };
        assert_eq!(s.status_label(), "error");

        s.status = SessionStatus::NeedsAttention {
            reason: AttentionReason::Completed,
            since: Instant::now(),
        };
        assert_eq!(s.status_label(), "done");
    }
}
