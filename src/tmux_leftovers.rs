//! Harald used to run sessions in tmux. It no longer does, so this tells the
//! user about the ones that an older version left running there.

use std::process::{Command, Stdio};

/// A session of an older version that is still running in tmux.
#[derive(Debug, PartialEq)]
struct Leftover {
    /// The tmux session it is in.
    tmux_session: String,
    name: String,
    folder: String,
}

/// What to tell the user about sessions left in tmux, if there are any.
pub fn notice() -> Option<String> {
    // Older versions marked their panes with these options. The names depend on
    // what the app was called, and some panes have both.
    let mut format = "#{session_name}\t#{window_name}\t#{pane_current_command}".to_string();
    for option in ["session_id", "worktree_path", "working_dir"] {
        format.push_str(&format!("\t#{{@harald_{option}}}\t#{{@herald_{option}}}"));
    }
    // Without -u and a UTF-8 locale, tmux replaces the tabs with underscores.
    // This does not start a server if none is running.
    let output = Command::new("tmux")
        .args(["-u", "list-panes", "-a", "-F", &format])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    describe(&parse(&String::from_utf8_lossy(&output.stdout)))
}

fn parse(panes: &str) -> Vec<Leftover> {
    panes
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let &[tmux_session, name, command, ref options @ ..] = fields.as_slice() else {
                return None;
            };
            let option = |i: usize| options.iter().skip(i).find(|o| !o.is_empty()).copied();
            // The first two hold the session's id. After Claude Code has ended,
            // its pane has a shell, or whatever the user runs there. That may
            // be Harald itself.
            let ended = is_shell(command) || matches!(command, "harald" | "herald");
            if options.iter().take(2).all(|id| id.is_empty()) || ended {
                return None;
            }
            Some(Leftover {
                tmux_session: tmux_session.to_string(),
                name: name.to_string(),
                folder: option(2).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

fn describe(leftovers: &[Leftover]) -> Option<String> {
    let count = match leftovers.len() {
        0 => return None,
        1 => "1 session from an older version is".to_string(),
        n => format!("{n} sessions from an older version are"),
    };
    let mut text = format!("Harald no longer uses tmux, but {count} still running there:\n\n");
    for leftover in leftovers {
        text.push_str(&format!("  {}  {}\n", leftover.name, leftover.folder));
    }
    text.push_str("\nHarald can't show tmux sessions. To finish the work there, run:\n\n");
    let mut sessions: Vec<_> = leftovers.iter().map(|l| &l.tmux_session).collect();
    sessions.sort();
    sessions.dedup();
    for session in sessions {
        text.push_str(&format!("  tmux attach -t {session}\n"));
    }
    Some(text)
}

fn is_shell(command: &str) -> bool {
    let command = command.trim_start_matches('-');
    let own = std::env::var("SHELL").unwrap_or_default();
    command.is_empty()
        || own.rsplit('/').next() == Some(command)
        || matches!(
            command,
            "sh" | "bash" | "zsh" | "fish" | "dash" | "ash" | "ksh" | "mksh" | "csh" | "tcsh"
                | "nu" | "elvish" | "xonsh" | "pwsh"
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_running_sessions_of_an_older_version_count() {
        let panes = "herald\tfix login\tclaude\t\tid-1\t\t\t\t/code/shop\n\
                     harald\tadd cart\t2.1.0\tid-2\tid-2\t/trees/a b\t/trees/a b\t/code\t/code\n\
                     herald\tended\t-zsh\t\tid-3\t\t\t\t/code/shop\n\
                     herald\tfrom here\tharald\t\tid-4\t\t\t\t/code/shop\n\
                     herald\tzsh\tvim\t\t\t\t\t\t\n";
        let found = parse(panes);
        assert_eq!(found.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["fix login", "add cart"]);
        assert_eq!(found[1].folder, "/trees/a b");

        let text = describe(&found).unwrap();
        assert!(text.contains("2 sessions from an older version are still running"), "{text}");
        assert!(text.contains("  fix login  /code/shop\n"), "{text}");
        for session in ["harald", "herald"] {
            assert!(text.contains(&format!("tmux attach -t {session}\n")), "{text}");
        }
    }

    #[test]
    fn nothing_is_said_when_there_are_none() {
        assert_eq!(describe(&parse("")), None);
        assert_eq!(describe(&parse("main\tzsh\tvim\t\t\t\t\t\t\n")), None);
    }
}
