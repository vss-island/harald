# Herald

```
        /\  ||  /\
       /  \ || /  \
      / /\ \||/ /\ \
     |  \/  \/  \/  |
      \   .-""-.   /
       \ / (00) \ /
        |  \__/  |
       /|""||||""|\
      / |  ||||  | \
     /  | /    \ |  \
    /  /| |    | |\  \
   /__/ | |    | | \__\
        |_|    |_|
    ═══════════════════
        H E R A L D
```

A TUI session orchestrator for [Claude Code](https://docs.anthropic.com/en/docs/claude-code).

Herald lets you run multiple Claude Code sessions from a single terminal. It monitors all sessions in real-time and automatically surfaces the one that needs your attention — a permission prompt, an error, or a completed task. You work on one thing while Herald watches the rest.

## Features

- **Session management** — Launch and kill Claude Code sessions from a unified dashboard
- **Live sidebar** — See all sessions at a glance with color-coded status indicators (running, permission needed, error, done)
- **Priority-based attention queue** — Errors surface first, then permission prompts, then completions
- **Auto-switch** — When you're idle, Herald automatically brings the most critical session to the foreground
- **Embedded terminal** — Interact directly with the active session; keystrokes are forwarded to Claude Code
- **Session persistence** — Sessions run outside Herald, so they survive Herald restarts or crashes
- **Event buffering** — If Herald goes down, hook events buffer to disk and are drained on restart

## Prerequisites

- **tmux** 3.0+ — `brew install tmux` (macOS) or `apt install tmux` (Linux). Not needed with the [native backend](#running-without-tmux)
- **Claude Code** CLI — `claude` must be available in your PATH
- **Python 3** — passes events from Claude Code to Herald
- **Rust** 1.92+ — only needed to build from source

## Quick Start

```bash
# Build
cargo build --release

# Run
./target/release/herald
```

Once Herald is running:

1. Press **Ctrl+t**, as for a new browser tab. Claude Code starts right away in the current project, the one marked `+ ^T` in the sidebar (`^` means Ctrl).
2. Type your first message. The session is named after it.
3. To start somewhere else, press **Ctrl+n**: search your recent projects or type a path, and press **Enter**. You can also run the session in a new git worktree there.
4. When a session needs attention, it appears in the main area. Type your response directly.
5. Press **Ctrl+g** to return to the sidebar and check on other sessions, **Ctrl+t** to start another one, or **Option+Shift+]** (Alt+Shift+] on Linux) to move to the next one.

## Keybindings

Sessions work like browser tabs, with the keys a browser uses where possible. Terminals keep Cmd shortcuts and `Ctrl+Tab` for their own tabs, so Herald uses Ctrl or Option instead. On a Mac, Alt is the Option key; in Terminal and iTerm2, first [set Option to act as Meta](https://code.claude.com/docs/en/terminal-config#enable-option-key-shortcuts-on-macos). In Ghostty, add `macos-option-as-alt = true` to its config, unless your keyboard layout is U.S., where that is the default.

### Anywhere except in dialogs and the changes view

| Key | Action |
|-----|--------|
| `Ctrl+t` | New session in the current project |
| `Alt+Shift+]` / `Ctrl+PageDown` | Next session |
| `Alt+Shift+[` / `Ctrl+PageUp` | Previous session |
| `Alt+1` to `Alt+8` | Open that session, counting from the top of the sidebar |
| `Alt+9` | Open the last session |

Without that Option setting, the Alt keys type characters such as `’` and `¡` instead. `Ctrl+g` and then a number opens a session whatever the setting. In Mac Terminal, `Ctrl+PageDown` and `Ctrl+PageUp` arrive as plain `PageDown` and `PageUp`, so they don't switch sessions.

`Ctrl+t` no longer reaches Claude Code, which uses it to show or hide its task list. To give it back, set `new_session = "ctrl+\\"` under `[keys.main_area]` in `herald.toml`. The keys for the next and previous session are `next_session` and `previous_session` there.

### Sidebar (default focus)

| Key | Action |
|-----|--------|
| `Ctrl+t` / `n` / `Ctrl+\` | New session in the current project |
| `Ctrl+n` / `N` | New session in another project, in a new worktree, or with a name of your choice |
| `j` / `↓` | Select next session |
| `k` / `↑` | Select previous session |
| `Enter` | Focus selected session in main area |
| `1` to `9` | Same as with Alt |
| `Tab` | Switch to main area |
| `v` | View the selected session's changes |
| `d` | Dismiss attention alert for selected session |
| `Ctrl+w` / `x` / `Delete` | Kill selected session. Herald asks first: `y` kills it, any other key keeps it. If it has a worktree of its own, that and its branch are deleted too |
| `Ctrl+q` / `q` / `Ctrl+c` | Quit Herald (sessions keep running) |

The sidebar groups sessions by project. The current project is that of the selected session. When Herald starts, it is the folder you started it in, or the last project you used if that folder is not in a git repository. A new session also uses a new worktree if the last session in that project did.

### Mouse

Click a session to open it, a project's name to start one there, `+ Other project…` to choose another project, or a key's hint in the status bar to use it. In the changes view, click a line to select it and click it again to comment. The dialogs can be clicked too. Quitting and killing need the keyboard. Hold Shift (Option in iTerm2) to select text with the mouse.

### Main area

| Key | Action |
|-----|--------|
| `Ctrl+g` | Return to sidebar |
| `Ctrl+t` / `Ctrl+\` | New session in the same project |
| `PageUp` / `PageDown` | Scroll |
| Any other key | Forwarded to the active Claude Code session. That includes `Ctrl+w`, which deletes a word there, so close a session from the sidebar |

### Changes

Press `v` in the sidebar to see what a session has changed, new files included. The view updates as the session works.

| Key | Action |
|-----|--------|
| `j` / `k`, `PageDown` / `PageUp` | Move |
| `n` / `p` | Next or previous file |
| `g` / `G` | First or last line |
| `Tab` | Switch between uncommitted changes and everything on the branch |
| `P` | Commit all changes, and optionally push them and open a pull request |
| `Ctrl+r` / `r` | Refresh |
| `c` | Comment on the line or file, or change its comment (save it empty to remove it) |
| `s` | Open the session to give it the comments: `Ctrl+s` there puts them in the prompt, ready to submit |
| `Esc` / `q` / `v` | Close |

`P` first shows what it is going to commit and where it will go. It never pushes to the remote's main branch, so use a session with its own worktree for that. Pull requests need the [GitHub CLI](https://cli.github.com) (`gh`), signed in.

The keys can be changed under `[keys.diff]` in `herald.toml`.

## Running without tmux

Herald can run sessions itself, without tmux. This is new, so tmux is still the default. To try it once:

```bash
HERALD_BACKEND=native herald
```

To keep it on, add this to `herald.toml`:

```toml
[sessions]
backend = "native"
```

Each session then gets its own small background process, which keeps Claude Code running when Herald quits or crashes. Compared with tmux, sessions fill the whole main area, all keys are passed on, and output is drawn as it arrives.

The setting only decides where new sessions run. Sessions already open in the other backend stay in the list. Sessions end when the computer restarts; Herald then lists them as stopped and keeps their worktrees.

## How It Works

Herald combines three mechanisms:

1. **tmux** handles terminal emulation and process lifecycle. Each Claude Code session runs in its own tmux window, and Herald reads the visible one with `tmux capture-pane`. With the native backend, a background Herald process per session does this job and streams output to Herald over a Unix socket.

2. **Claude Code hooks** provide structured events. Herald registers hook scripts that fire on permission requests, tool errors, completions, and other lifecycle events. Events are delivered over Unix domain sockets.

3. **Attention queue** prioritizes what to show you. Events are classified into four tiers:

   | Priority | Events | Behavior |
   |----------|--------|----------|
   | CRITICAL | Tool errors | Surface immediately |
   | HIGH | Permission prompts | Surface immediately |
   | LOW | Session completions | Surface when idle |
   | INFO | Status updates | Sidebar indicator only |

   The queue includes debouncing (2s), per-session fairness cooldowns (5s), and stale entry aging (30s visual indicator, 5min expiry).

## Building from Source

```bash
git clone <repo-url>
cd herald
cargo build --release
```

The binary is at `./target/release/herald`. To install it to your PATH:

```bash
cargo install --path .
```

## Project Structure

```
herald/
├── src/
│   ├── main.rs              # Entry point, terminal setup, event loop
│   ├── app.rs               # App state, key handling, rendering
│   ├── tui/                 # UI components (layout, sidebar, main area, dialogs)
│   ├── session/             # Session model, lifecycle manager, terminal buffer
│   ├── events/              # Hook event types, attention queue, socket listener
│   ├── host/                # Native backend: background process, protocol, terminal screen
│   └── tmux/                # tmux CLI wrappers
├── scripts/
│   ├── herald-hook.py       # Hook script (Python, primary)
│   └── herald-hook.sh       # Hook script (Bash, fallback)
└── docs/
    ├── problem-statement.md  # Why Herald exists
    ├── spec.md               # Full technical specification
    └── design-approaches.md  # Architecture decision record
```

## License

[MIT](LICENSE)
