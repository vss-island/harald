# Keys and mouse

The focus is on the sidebar when Herald starts. Many keys are the same as in a web browser, with Ctrl in place of Cmd on a Mac. Most keys can be changed in the [settings](settings.md). The keys of the view with changes are in [Review changes](changes.md#keys).

## Sidebar

| Key | Action |
|-----|--------|
| `Ctrl+t` / `n` | New session in the current project |
| `Ctrl+n` / `N` | New session in another project, in a new worktree, or with a name of your choice |
| `j` / `↓` | Select next session |
| `k` / `↑` | Select previous session |
| `Enter` | Focus selected session in main area |
| `1` to `9` | Open a session by its place in the list. `9` is the last one |
| `Tab` | Switch to main area |
| `v` | View the selected session's changes |
| `d` | Dismiss attention alert for selected session |
| `Ctrl+w` / `x` / `Delete` | Kill selected session, with its worktree and branch if it has its own. Herald asks first: `y` kills it, any other key keeps it |
| `Ctrl+q` / `q` / `Ctrl+c` | Quit Herald (sessions keep running) |

The sidebar groups sessions by project. The current project is that of the selected session. When Herald starts, it is the folder you started it in, or the last project you used if that folder is not in a git repository. `Ctrl+t` also uses a new worktree if the last session in that project did.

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
| `Alt+Shift+]` / `Ctrl+PageDown` | Next session. Also works in the sidebar |
| `Alt+Shift+[` / `Ctrl+PageUp` | Previous session. Also works in the sidebar |
| `Alt+1` to `Alt+9` | Open a session by its place in the list. `Alt+9` is the last one |
| `PageUp` / `PageDown` | Scroll |
| Any other key | Forwarded to the active Claude Code session |

Claude Code uses `Ctrl+t` too, to show or hide its task list. To give the key back to it, set `new_session = "ctrl+\\"` under `[keys.main_area]` in the [settings](settings.md#keys).

On a Mac, Alt is the Option key, and your terminal has to pass it on as Alt or Meta. In Ghostty that is `macos-option-as-alt = true`. Without it, press `Ctrl+g` and then a number. The Terminal app also doesn't pass on `Ctrl+PageDown` and `Ctrl+PageUp`.
