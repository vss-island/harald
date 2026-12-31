# Get started

## What you need

- **tmux** 3.0+ — `brew install tmux` (macOS) or `apt install tmux` (Linux). Not needed with the [native backend](native.md)
- **Claude Code** CLI — `claude` must be available in your PATH
- **Python 3** — passes events from Claude Code to Harald
- **Rust** 1.92+ — builds Harald when you install it

## Install it

```sh
cargo install --git https://github.com/vss-island/harald
```

This puts the program `herald` in the folder where Cargo installs programs, usually `~/.cargo/bin`. Run the same command again to update. The program, its settings file and its folders still have the project's earlier name, Herald. Start it in the Git repository you want to work on:

```sh
herald
```

In a folder without a Git repository, Harald opens the last project you used. Press `Ctrl+n` there, choose the folder and press Enter. That starts your first session, so go on with step 2 below.

## Your first session

1. Press **Ctrl+t**, as for a new browser tab. Claude Code starts right away in the current project, the one marked `+ ^T` in the sidebar (`^` means Ctrl).
2. Type your first message. The session is named after it.
3. To start somewhere else, press **Ctrl+n** in the sidebar: search your recent projects or type a path, and press **Enter**. You can also run the session in a new git worktree there.
4. When a session needs attention and you are in the sidebar, it appears in the main area. Type your response directly.
5. Press **Ctrl+g** to return to the sidebar and check on other sessions, **Ctrl+t** to start another one, or **Option+Shift+]** (Alt+Shift+] on Linux) to move to the next one. On a Mac, [set up the Option key](keys.md#set-up-the-option-key-on-a-mac) first.

Quitting Harald with `Ctrl+q` in the sidebar doesn't end the sessions. Start it again and they are back in the list. [All keys](keys.md) are on a page of their own.
