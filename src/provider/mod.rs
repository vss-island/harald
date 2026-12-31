pub mod claude_code;
pub mod registry;

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::host::screen::ScreenChar;
use crate::session::model::SessionId;

/// Context passed to a provider for hook setup/teardown.
pub struct HookSetupContext<'a> {
    pub session_id: &'a SessionId,
    pub working_dir: &'a Path,
    pub socket_path: PathBuf,
    pub hook_script_path: PathBuf,
}

/// Result of generating a launch command for a session.
pub struct LaunchCommand {
    /// Run directly, without a shell.
    pub program: String,
    pub args: Vec<String>,
}

/// What the line for messages on a session's screen holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptLine {
    /// Something else is there, such as a question with choices.
    Hidden,
    Empty,
    /// Text that has not been sent.
    Text,
}

/// Abstraction over AI coding agent providers (Claude Code, Codex, etc.).
///
/// Object-safe: no generics, no async. Call site wraps blocking methods
/// with `spawn_blocking` as needed.
pub trait Provider: Send + Sync {
    /// Human-readable name for UI display (e.g., "Claude Code").
    fn name(&self) -> &str;

    /// Short identifier for config/serialization (e.g., "claude-code").
    fn id(&self) -> &str;

    /// How to start this provider, with the hooks that were installed.
    fn launch_command(&self, ctx: &HookSetupContext) -> LaunchCommand;

    /// Write/install hook configuration so the provider sends events
    /// to Harald's Unix socket. Blocking filesystem I/O.
    fn install_hooks(&self, ctx: &HookSetupContext) -> Result<()>;

    /// Find the line for messages on the session's screen.
    fn prompt_line(&self, screen: &[Vec<ScreenChar>]) -> PromptLine;

    /// Clean up hook configuration when a session ends. Best-effort.
    fn cleanup_hooks(&self, ctx: &HookSetupContext) -> Result<()>;
}
