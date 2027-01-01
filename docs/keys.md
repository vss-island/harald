# Keys and mouse

The focus is on the sidebar when Harald starts. Many keys are the same as in a web browser, with Ctrl in place of Cmd on a Mac. Most keys can be changed in the [settings](settings.md). The keys of the view with changes are in [Review changes](changes.md#keys).

## Sidebar

<div class="filterable" data-label="Filter sidebar keys...">

| Key | Action |
|-----|--------|
| `Ctrl+t` / `n` / `Ctrl+\` | New session in the current project |
| `Ctrl+n` / `N` | New session in another project, in a new worktree, or with a name of your choice |
| `j` / `↓` | Select next session |
| `k` / `↑` | Select previous session |
| `Enter` | Focus selected session in main area |
| `1` to `9` | Open a session by its place in the list, without those set aside. `9` is the last one |
| `Tab` | Switch to main area |
| `v` | View the selected session's changes |
| `r` | [Write to the selected session](sessions.md#write-to-another-session) without opening it |
| `s` | Set the selected session [aside](sessions.md#set-a-session-aside), or bring it back |
| `S` | Show or hide the sessions that are set aside |
| `d` | Dismiss attention alert for selected session |
| `Ctrl+w` / `x` / `Delete` | Kill selected session, with its worktree and branch if it has its own. Harald asks first: `y` kills it, any other key keeps it |
| `Ctrl+q` / `q` / `Ctrl+c` | Quit Harald (sessions keep running) |

</div>

The sidebar groups sessions by project. The current project is that of the selected session. When Harald starts, it is the folder you started it in, or the last project you used if that folder is not in a git repository. `Ctrl+t` also uses a new worktree if the last session in that project did.

## New session form

| Key | Action |
|-----|--------|
| `↑` / `↓` | Choose a project |
| `Tab` | Complete the path, or go to the next field |
| `Space`, `←` / `→` | Change where the session runs, when that field is selected |
| `Enter` | Start the session |
| `Esc` | Cancel |

## Reply box

| Key | Action |
|-----|--------|
| `Enter` | Send the message |
| `↑` / `↓` | Write to another session. What you wrote is kept for the first one |
| `PageUp` / `PageDown` | Scroll what the session said |
| `Tab` | Open the session |
| `Esc` | Close the box and keep what you wrote |

## Mouse

Click a session to open it, a project's name to start one there, `+ Other project…` to choose another project, `Set aside` to show or hide those sessions, or a key's hint in the status bar to use it. In the changes view, click a line to select it and click it again to comment. The dialogs can be clicked too. Quitting and killing need the keyboard. Hold Shift (Option in iTerm2) to select text with the mouse.

## Main area

<div class="filterable" data-label="Filter main area keys...">

| Key | Action |
|-----|--------|
| `Ctrl+g` | Return to sidebar |
| `Ctrl+t` / `Ctrl+\` | New session in the same project |
| `Alt+Shift+]` / `Ctrl+PageDown` | Next session. Also works in the sidebar |
| `Alt+Shift+[` / `Ctrl+PageUp` | Previous session. Also works in the sidebar |
| `Alt+1` to `Alt+9` | Open a session by its place in the list. `Alt+9` is the last one |
| `Alt+r` | [Write to another session](sessions.md#write-to-another-session) without leaving this one |
| `PageUp` / `PageDown` | Scroll |
| `Ctrl+s` | Put your [comments](changes.md#comment-on-a-line) in the prompt, when there are any |
| Any other key | Forwarded to the active Claude Code session. That includes `Ctrl+w`, which deletes a word there, so kill a session from the sidebar |

</div>

> [!TIP]
> Claude Code uses `Ctrl+t` too, to show or hide its task list. To give the key back to it, set `new_session = "ctrl+\\"` under `[keys.main_area]` in the [settings](settings.md#keys).

### Set up the Option key on a Mac

On a Mac, Alt is the Option key. Until your terminal passes it on as Alt or Meta, it types characters such as `’` and `¡` instead.

- **Terminal and iTerm2:** [set Option to act as Meta](https://code.claude.com/docs/en/terminal-config#enable-option-key-shortcuts-on-macos).
- **Ghostty:** add `macos-option-as-alt = true` to its config, unless your keyboard layout is U.S., where that is the default.

Without that, press `Ctrl+g` and then a number or `r`. The Terminal app also doesn't pass on `Ctrl+PageDown` and `Ctrl+PageUp`.
