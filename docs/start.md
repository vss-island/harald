# Get started

## What you need

- **tmux** 3.0+ — `brew install tmux` (macOS) or `apt install tmux` (Linux). Not needed with the [native backend](native.md)
- **Claude Code** CLI — `claude` must be available in your PATH
- **Python 3** — passes events from Claude Code to Herald
- **Rust** 1.92+ — only needed to build from source

## Build it

```sh
git clone https://github.com/vss-island/herald && cd herald
cargo install --path .
```

This puts `herald` in the folder where Cargo installs programs, usually `~/.cargo/bin`. Start it in the Git repository you want to work on:

```sh
herald
```

In a folder without a Git repository, Herald opens the last project you used. Press `N` there, choose the folder and press Enter. That starts your first session, so go on with step 2 below.

## Your first session

1. Press **`n`**. Claude Code starts right away in the current project, the one marked `+ n` in the sidebar.
2. Type your first message. The session is named after it.
3. To start somewhere else, press **`N`**: search your recent projects or type a path, and press **Enter**. You can also run the session in a new git worktree there.
4. When a session needs attention, it appears in the main area. Type your response directly.
5. Press **Ctrl+g** to return to the sidebar and check on other sessions, or **Ctrl+\\** to start another one without leaving Claude.

Quitting Herald with `q` in the sidebar doesn't end the sessions. Start it again and they are back in the list. [All keys](keys.md) are on a page of their own.
