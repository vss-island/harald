# Keys and mouse

The focus is on the sidebar when Herald starts. Most keys can be changed in the [settings](settings.md). The keys of the view with changes are in [Review changes](changes.md#keys).

Sessions work like browser tabs, with the keys a browser uses where possible. Terminals keep Cmd shortcuts and `Ctrl+Tab` for their own tabs, so Herald uses Ctrl or Alt instead. On the screen, `^` means Ctrl.

## In the sidebar and in a session

| Key | Action |
|-----|--------|
| `Ctrl+t` | New session in the current project |
| `Alt+Shift+]` / `Ctrl+PageDown` | Next session |
| `Alt+Shift+[` / `Ctrl+PageUp` | Previous session |
| `Alt+1` to `Alt+8` | Open that session, counting from the top of the sidebar |
| `Alt+9` | Open the last session |

`Ctrl+t` doesn't reach Claude Code, which uses it to show or hide its task list. You can [give it back](settings.md#give-ctrlt-back-to-claude-code).

### Set up the Option key on a Mac

On a Mac, Alt is the Option key. Until your terminal treats it as Alt, it types characters such as `’` and `¡` instead.

- **Terminal and iTerm2:** [set Option to act as Meta](https://code.claude.com/docs/en/terminal-config#enable-option-key-shortcuts-on-macos).
- **Ghostty:** add `macos-option-as-alt = true` to its config, unless your keyboard layout is U.S., where that is the default.

`Ctrl+g` and then a number opens a session whatever the setting. In Mac Terminal, `Ctrl+PageDown` and `Ctrl+PageUp` scroll instead of switching sessions.

## Sidebar

| Key | Action |
|-----|--------|
| `Ctrl+t` / `n` / `Ctrl+\` | New session in the current project |
| `Ctrl+n` / `N` | New session in another project, in a new worktree, or with a name of your choice |
| `j` / `↓` | Select next session |
| `k` / `↑` | Select previous session |
| `Enter` | Focus selected session in main area |
| `1` to `9` | Open a session by number, as with Alt |
| `Tab` | Switch to main area |
| `v` | View the selected session's changes |
| `d` | Dismiss attention alert for selected session |
| `Ctrl+w` / `x` / `Delete` | Kill selected session. Herald asks first: `y` kills it, any other key keeps it. If it has a worktree of its own, that and its branch are deleted too |
| `Ctrl+q` / `q` / `Ctrl+c` | Quit Herald (sessions keep running) |

The sidebar groups sessions by project. The current project is that of the selected session. When Herald starts, it is the folder you started it in, or the last project you used if that folder is not in a git repository. A new session also uses a new worktree if the last session in that project did.

## New session form

| Key | Action |
|-----|--------|
| `↑` / `↓` | Choose a project |
| `Tab` | Complete the path, or go to the next field |
| `Space`, `←` / `→` | Change where the session runs, when that field is selected |
| `Enter` | Start the session |
| `Esc` | Cancel |

## Mouse

Click a session to open it, a project's name to start one there, `+ Other project…` to choose another project, or a key's hint in the status bar to use it. In the changes view, click a line to select it and click it again to comment. The dialogs can be clicked too. Quitting and killing need the keyboard. Hold Shift (Option in iTerm2) to select text with the mouse.

## Main area

| Key | Action |
|-----|--------|
| `Ctrl+g` | Return to sidebar |
| `Ctrl+t` / `Ctrl+\` | New session in the same project |
| `PageUp` / `PageDown` | Scroll |
| `Ctrl+s` | Put your [comments](changes.md#comment-on-a-line) in the prompt, when there are any |
| Any other key | Forwarded to the active Claude Code session. That includes `Ctrl+w`, which deletes a word there, so close a session from the sidebar |
