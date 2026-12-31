use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::legacy;
use crate::host::screen::ScreenChar;
use crate::provider::{HookSetupContext, LaunchCommand, PromptLine, Provider};

/// Hook event names that Claude Code supports.
const MANAGED_EVENTS: &[&str] = &[
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Stop",
    "StopFailure",
    "Notification",
    "UserPromptSubmit",
    "SubagentStart",
];

/// Claude Code AI coding agent provider.
pub struct ClaudeCodeProvider;

impl Provider for ClaudeCodeProvider {
    fn name(&self) -> &str {
        "Claude Code"
    }

    fn id(&self) -> &str {
        "claude-code"
    }

    fn launch_command(&self, ctx: &HookSetupContext) -> LaunchCommand {
        let settings = settings_path(ctx).display().to_string();
        LaunchCommand {
            program: "claude".to_string(),
            args: vec!["--settings".to_string(), settings],
        }
    }

    fn install_hooks(&self, ctx: &HookSetupContext) -> Result<()> {
        // Hooks of an earlier version would report this session as another one.
        remove_hook_config(ctx.working_dir)?;
        write_hook_config(ctx)
    }

    fn prompt_line(&self, screen: &[Vec<ScreenChar>]) -> PromptLine {
        // It is between two rules, unlike the choices of a question, which have
        // the same arrow. The upper one can have a label in it.
        let is_rule = |row: &[ScreenChar]| row.len() > 1 && row[..2].iter().all(|c| c.char == '─');
        let Some(start) = (1..screen.len()).rev().find(|&i| {
            screen[i].first().is_some_and(|c| c.char == '❯') && is_rule(&screen[i - 1])
        }) else {
            // The arrow of a long text is out of sight, and the upper rule says
            // how many lines are above.
            let long = screen.iter().any(|row| is_rule(row) && row.iter().any(|c| c.char == '↑'));
            return if long { PromptLine::Text } else { PromptLine::Hidden };
        };
        let Some(length) = screen[start..].iter().position(|row| is_rule(row)) else {
            return PromptLine::Hidden;
        };
        let rows = &screen[start..start + length];
        let mut text = rows
            .iter()
            .enumerate()
            .flat_map(|(i, row)| row.iter().skip(if i == 0 { 1 } else { 0 }))
            .filter(|c| !c.char.is_whitespace());
        // A suggestion is dim, except for its first letter under the cursor. After
        // a letter that was typed, the cursor is on the next one.
        let Some(first) = text.next() else { return PromptLine::Empty };
        let rest: Vec<_> = text.collect();
        let suggestion = first.dim
            || (first.cursor && !rest.is_empty() && rest.iter().all(|c| c.dim));
        if suggestion { PromptLine::Empty } else { PromptLine::Text }
    }

    fn cleanup_hooks(&self, ctx: &HookSetupContext) -> Result<()> {
        let _ = std::fs::remove_file(settings_path(ctx));
        remove_hook_config(ctx.working_dir)
    }
}

/// Settings for one session, which Claude Code adds to the user's own.
///
/// Settings in the project folder would be shared by all sessions in it.
fn settings_path(ctx: &HookSetupContext) -> PathBuf {
    ctx.socket_path.with_extension("settings")
}

/// Escape a string for safe use in shell single quotes.
fn shell_escape(s: String) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Write the settings that make Claude Code report a session's events.
fn write_hook_config(ctx: &HookSetupContext) -> Result<()> {
    // Python exits with 2 if the script is missing, which makes Claude Code
    // block what the user does.
    let command = format!(
        "CLAUDE_SESSION_ID={} HARALD_SOCKET={} python3 {} || true",
        shell_escape(ctx.session_id.to_string()),
        shell_escape(ctx.socket_path.display().to_string()),
        shell_escape(ctx.hook_script_path.display().to_string())
    );
    let entry = serde_json::json!([{
        "matcher": "",
        "hooks": [{ "type": "command", "command": command }]
    }]);
    let hooks: serde_json::Map<_, _> =
        MANAGED_EVENTS.iter().map(|name| (name.to_string(), entry.clone())).collect();
    let config = serde_json::json!({ "hooks": hooks });
    std::fs::write(settings_path(ctx), serde_json::to_string_pretty(&config)?)
        .context("writing the session's settings")
}

/// Remove the hooks that earlier versions put in `.claude/settings.local.json`.
fn remove_hook_config(working_dir: &Path) -> Result<()> {
    let config_path = working_dir.join(".claude/settings.local.json");
    let Ok(content) = std::fs::read_to_string(&config_path) else { return Ok(()) };
    // Leave a file alone that is broken or has nothing of ours.
    let Ok(mut config) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Ok(());
    };
    let Some(hooks) = config.get_mut("hooks").and_then(|h| h.as_object_mut()) else {
        return Ok(());
    };
    let mut changed = false;
    hooks.retain(|_, entries| {
        let Some(entries) = entries.as_array_mut() else { return true };
        let count = entries.len();
        entries.retain(|entry| !is_harald_managed_entry(entry));
        let removed = entries.len() < count;
        changed |= removed;
        !(removed && entries.is_empty())
    });
    if !changed {
        return Ok(());
    }
    std::fs::write(&config_path, serde_json::to_string_pretty(&config)?)
        .context("writing cleaned hook config")
}

/// True if this hook entry was authored by Harald.
///
/// Matches on `HARALD_SOCKET=` — present in every Harald-written command
/// regardless of whether it invokes `harald-hook.py` or the bash fallback
/// `harald-hook.sh`, and unlikely to collide with user-authored hooks.
fn is_harald_managed_entry(entry: &serde_json::Value) -> bool {
    entry["hooks"].as_array().is_some_and(|hooks| {
        hooks.iter().any(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|cmd| {
                    ["HARALD_SOCKET", legacy::SOCKET_VARIABLE]
                        .iter()
                        .any(|name| cmd.contains(&format!("{name}=")))
                })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::model::SessionId;

    fn test_context<'a>(
        runtime_dir: &'a Path,
        working_dir: &'a Path,
        session_id: &'a SessionId,
    ) -> HookSetupContext<'a> {
        HookSetupContext {
            session_id,
            working_dir,
            socket_path: runtime_dir.join(format!("{}.sock", session_id)),
            hook_script_path: runtime_dir.join("harald-hook.py"),
        }
    }

    #[test]
    fn each_session_has_settings_of_its_own() {
        let runtime = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // Characters that a shell would act on.
        let ids = [SessionId("one".into()), SessionId("two; rm -rf ~".into())];
        let read = |id: &SessionId| {
            let ctx = test_context(runtime.path(), project.path(), id);
            let args = ClaudeCodeProvider.launch_command(&ctx).args;
            assert_eq!(args[0], "--settings");
            let text = std::fs::read_to_string(&args[1]).unwrap();
            serde_json::from_str::<serde_json::Value>(&text).unwrap()
        };
        for id in &ids {
            let ctx = test_context(runtime.path(), project.path(), id);
            ClaudeCodeProvider.install_hooks(&ctx).unwrap();
        }
        for (id, wanted) in ids.iter().zip(["'one'", "'two; rm -rf ~'"]) {
            let config = read(id);
            for event in MANAGED_EVENTS {
                let command = config["hooks"][event][0]["hooks"][0]["command"].as_str().unwrap();
                assert!(command.starts_with(&format!("CLAUDE_SESSION_ID={wanted} ")), "{command}");
            }
        }
        // Ending one leaves the other alone, and the project untouched.
        let ctx = test_context(runtime.path(), project.path(), &ids[0]);
        ClaudeCodeProvider.cleanup_hooks(&ctx).unwrap();
        read(&ids[1]);
        assert!(!settings_path(&ctx).exists());
        assert!(!project.path().join(".claude").exists());
    }

    #[test]
    fn hooks_of_earlier_versions_are_removed_from_the_project() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".claude")).unwrap();
        let file = project.path().join(".claude/settings.local.json");
        let entry = |command: &str| {
            serde_json::json!({
                "matcher": "", "hooks": [{ "type": "command", "command": command }]
            })
        };
        let python = entry("CLAUDE_SESSION_ID=a HARALD_SOCKET=/a.sock python3 /harald-hook.py");
        let bash = entry("CLAUDE_SESSION_ID=b HERALD_SOCKET=/b.sock bash /herald-hook.sh");
        let own = entry("afplay /System/Library/Sounds/Glass.aiff");
        let before = serde_json::json!({
            "hooks": { "Stop": [python, bash], "Notification": [own, python] },
            "other_setting": true
        });
        std::fs::write(&file, before.to_string()).unwrap();
        remove_hook_config(project.path()).unwrap();
        let after: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let wanted =
            serde_json::json!({ "hooks": { "Notification": [own] }, "other_setting": true });
        assert_eq!(after, wanted);

        // Nothing of ours, or not what we expect: the file stays as it is.
        for content in ["{ \"hooks\": {\"Stop\":[]} }", "{ \"hooks\": [] }", "not json"] {
            std::fs::write(&file, content).unwrap();
            remove_hook_config(project.path()).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
        }
    }

    #[test]
    fn launch_command_names_the_settings_file() {
        let id = SessionId("s".into());
        let ctx = test_context(Path::new("/run"), Path::new("/it's here"), &id);
        let cmd = ClaudeCodeProvider.launch_command(&ctx);
        assert_eq!(cmd.program, "claude");
        assert_eq!(cmd.args, ["--settings", "/run/s.settings"]);
    }

    #[test]
    fn the_line_for_messages_is_found() {
        // Text in brackets is dim, and the cursor is on what follows a `|`.
        let look = |screen: &str| {
            let rows: Vec<Vec<ScreenChar>> = screen
                .lines()
                .map(|line| {
                    let (mut dim, mut cursor) = (false, false);
                    line.chars()
                        .filter_map(|char| {
                            dim = (dim || char == '[') && char != ']';
                            if "[]|".contains(char) {
                                cursor |= char == '|';
                                return None;
                            }
                            Some(ScreenChar { char, dim, cursor: std::mem::take(&mut cursor) })
                        })
                        .collect()
                })
                .collect();
            ClaudeCodeProvider.prompt_line(&rows)
        };
        assert_eq!(look("● Hi\n────\n❯\u{a0}   \n────\n  ? for shortcuts"), PromptLine::Empty);
        assert_eq!(look("── cart ──\n❯ \n────"), PromptLine::Empty);
        assert_eq!(look("────\n❯ |T[ry this]\n────"), PromptLine::Empty);
        assert_eq!(look("────\n❯ /[|clear]\n────"), PromptLine::Text);
        assert_eq!(look("────\n❯ |a\n────"), PromptLine::Text);
        assert_eq!(look("────\n❯ [Try this]\n────"), PromptLine::Empty);
        assert_eq!(look("────\n❯ a\n────"), PromptLine::Text);
        assert_eq!(look("────\n❯ \n  more\n────"), PromptLine::Text);
        assert_eq!(look("─── ↑ 5 more ───\n  the end\n────"), PromptLine::Text);
        // An earlier message, and a question with choices.
        assert_eq!(look("❯ hello\n\n● Hi"), PromptLine::Hidden);
        assert_eq!(look("────\n Proceed?\n ❯ 1. Yes\n   2. No"), PromptLine::Hidden);
        assert_eq!(look("────\n❯ 1. Yes\n  2. No"), PromptLine::Hidden);
        assert_eq!(look("────\n! ls\n────"), PromptLine::Hidden);
        assert_eq!(look(""), PromptLine::Hidden);
    }

    #[test]
    fn provider_metadata() {
        let provider = ClaudeCodeProvider;
        assert_eq!(provider.name(), "Claude Code");
        assert_eq!(provider.id(), "claude-code");
    }
}
