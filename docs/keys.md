# Keys and mouse

The focus is on the sidebar when Herald starts. Most keys can be changed in the [settings](settings.md). The keys of the view with changes are in [Review changes](changes.md#keys).

## Sidebar

| Key | Action |
|-----|--------|
| `n` | New session in the current project |
| `N` | New session in another project, in a new worktree, or with a name of your choice |
| `j` / `↓` | Select next session |
| `k` / `↑` | Select previous session |
| `Enter` | Focus selected session in main area |
| `Tab` | Switch to main area |
| `v` | View the selected session's changes |
| `d` | Dismiss attention alert for selected session |
| `x` / `Delete` | Kill selected session. If it has a worktree of its own, Herald asks before deleting that and its branch |
| `q` / `Ctrl+c` | Quit Herald (sessions keep running) |

The sidebar groups sessions by project. The current project is that of the selected session. When Herald starts, it is the folder you started it in, or the last project you used if that folder is not in a git repository. `n` also uses a new worktree if the last session in that project did.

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
| `Ctrl+\` | New session in the same project. To use another key, set `new_session` under `[keys.main_area]` in `herald.toml` |
| `PageUp` / `PageDown` | Scroll |
| Any other key | Forwarded to the active Claude Code session |
