use serde::Deserialize;

use crate::session::model::SessionId;

/// A hook event received from a provider via Unix socket.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct HookEvent {
    pub session_id: SessionId,
    pub hook_event_name: HookEventName,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub tool_input: Option<serde_json::Value>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Only on `Notification` events.
    #[serde(default)]
    pub notification_type: Option<String>,
    /// What the user wrote, only on `UserPromptSubmit` events.
    #[serde(default)]
    pub prompt: Option<String>,
    /// What the session answered, only on `Stop` events.
    #[serde(default)]
    pub last_assistant_message: Option<String>,
}

impl HookEvent {
    /// A notification that the session waits for an answer. Usually a reminder
    /// of a `PermissionRequest`, but some prompts are only announced this way.
    pub fn asks_for_input(&self) -> bool {
        self.hook_event_name == HookEventName::Notification
            && matches!(
                self.notification_type.as_deref(),
                Some("permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog"
                    | "agent_needs_input")
            )
    }

    /// What the session asks about, in one line: a command, a file or a question.
    pub fn subject(&self) -> Option<String> {
        let input = self.tool_input.as_ref()?;
        let question = &input["questions"][0]["question"];
        let subject = [question, &input["command"], &input["file_path"], &input["url"]]
            .into_iter()
            .find_map(|value| value.as_str())?;
        Some(subject.to_string())
    }

    /// A notification that the session has nothing to do. Unlike others, it
    /// does not mean that work goes on.
    pub fn is_idle_reminder(&self) -> bool {
        self.hook_event_name == HookEventName::Notification
            && self.notification_type.as_deref() == Some("idle_prompt")
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Hash)]
pub enum HookEventName {
    PermissionRequest,
    PreToolUse,
    PostToolUse,
    PostToolUseFailure,
    Stop,
    /// The turn ended because of an API error. There is no `Stop` then.
    StopFailure,
    Notification,
    SessionStart,
    SessionEnd,
    UserPromptSubmit,
    SubagentStart,
}

/// Priority level for attention queue entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Sidebar-only, no queue entry
    Info = 0,
    /// Session completed
    Low = 1,
    /// Permission prompt awaiting user
    High = 2,
    /// Tool or API error, or crash
    Critical = 3,
}

impl HookEventName {
    /// Map a hook event to its priority level.
    pub fn priority(&self) -> Priority {
        match self {
            Self::PostToolUseFailure | Self::StopFailure => Priority::Critical,
            Self::PermissionRequest => Priority::High,
            Self::Stop => Priority::Low,
            _ => Priority::Info,
        }
    }

    /// Whether this event should create a queue entry.
    pub fn is_queueable(&self) -> bool {
        self.priority() > Priority::Info
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_permission_request() {
        let json = r#"{
            "session_id": "abc123",
            "hook_event_name": "PermissionRequest",
            "tool_name": "Edit",
            "tool_use_id": "toolu_01ABC",
            "tool_input": {"file_path": "/src/foo.rs"},
            "cwd": "/home/user/project"
        }"#;
        let event: HookEvent = serde_json::from_str(json).unwrap();
        assert_eq!(event.session_id.as_str(), "abc123");
        assert_eq!(event.hook_event_name, HookEventName::PermissionRequest);
        assert_eq!(event.tool_name.as_deref(), Some("Edit"));
        assert_eq!(event.tool_use_id.as_deref(), Some("toolu_01ABC"));
    }

    #[test]
    fn deserialize_post_tool_use_failure() {
        let json = r#"{
            "session_id": "abc123",
            "hook_event_name": "PostToolUseFailure",
            "tool_name": "Bash"
        }"#;
        let event: HookEvent = serde_json::from_str(json).unwrap();
        assert_eq!(event.hook_event_name, HookEventName::PostToolUseFailure);
        assert!(event.tool_use_id.is_none());
    }

    #[test]
    fn deserialize_stop_event() {
        let json = r#"{
            "session_id": "abc123",
            "hook_event_name": "Stop"
        }"#;
        let event: HookEvent = serde_json::from_str(json).unwrap();
        assert_eq!(event.hook_event_name, HookEventName::Stop);
    }

    #[test]
    fn deserialize_notification() {
        let json = r#"{
            "session_id": "abc123",
            "hook_event_name": "Notification"
        }"#;
        let event: HookEvent = serde_json::from_str(json).unwrap();
        assert_eq!(event.hook_event_name, HookEventName::Notification);
    }

    #[test]
    fn a_question_names_its_subject() {
        let subject = |input: serde_json::Value| {
            let json = serde_json::json!({
                "session_id": "s", "hook_event_name": "PermissionRequest", "tool_input": input
            });
            serde_json::from_value::<HookEvent>(json).unwrap().subject()
        };
        let command = serde_json::json!({ "command": "ls", "description": "List files" });
        assert_eq!(subject(command).as_deref(), Some("ls"));
        assert_eq!(subject(serde_json::json!({ "file_path": "a.rs" })).as_deref(), Some("a.rs"));
        let question = serde_json::json!({ "questions": [{ "question": "Which one?" }] });
        assert_eq!(subject(question).as_deref(), Some("Which one?"));
        assert_eq!(subject(serde_json::json!({ "other": 1 })), None);
        assert_eq!(subject(serde_json::Value::Null), None);
    }

    #[test]
    fn priority_ordering() {
        assert!(Priority::Critical > Priority::High);
        assert!(Priority::High > Priority::Low);
        assert!(Priority::Low > Priority::Info);
    }

    #[test]
    fn event_name_priority_mapping() {
        assert_eq!(HookEventName::PostToolUseFailure.priority(), Priority::Critical);
        assert_eq!(HookEventName::StopFailure.priority(), Priority::Critical);
        assert_eq!(HookEventName::PermissionRequest.priority(), Priority::High);
        assert_eq!(HookEventName::Stop.priority(), Priority::Low);
        assert_eq!(HookEventName::Notification.priority(), Priority::Info);
        assert_eq!(HookEventName::PreToolUse.priority(), Priority::Info);
        assert_eq!(HookEventName::PostToolUse.priority(), Priority::Info);
    }

    #[test]
    fn queueable_events() {
        assert!(HookEventName::PostToolUseFailure.is_queueable());
        assert!(HookEventName::PermissionRequest.is_queueable());
        assert!(HookEventName::Stop.is_queueable());
        assert!(!HookEventName::Notification.is_queueable());
        assert!(!HookEventName::PreToolUse.is_queueable());
        assert!(!HookEventName::PostToolUse.is_queueable());
    }
}
