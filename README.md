# Harald

[![Documentation](https://img.shields.io/badge/docs-vsslog.dev-blue)](https://vsslog.dev/harald/)
[![CI status](https://github.com/vss-island/harald/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/vss-island/harald/actions/workflows/ci.yml?query=branch%3Amain)
[![Language: Rust](https://img.shields.io/badge/language-Rust-b7410e?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![License](https://img.shields.io/github/license/vss-island/harald)](https://github.com/vss-island/harald/blob/main/LICENSE)

<p align="center"><img src="docs/logo.png" width="352" alt="Harald, a warrior king with a horn-shaped mustache and both hands on his sword, above his name"></p>

A TUI session orchestrator for [Claude Code](https://docs.anthropic.com/en/docs/claude-code).

Harald lets you run multiple Claude Code sessions from a single terminal. It monitors all sessions in real-time and automatically surfaces the one that needs your attention — a permission prompt, an error, or a completed task. You work on one thing while Harald watches the rest.

## Features

- **Session management** — Launch and kill Claude Code sessions from a unified dashboard, with the keys you know from browser tabs
- **Live sidebar** — See all sessions at a glance, grouped by project, with a symbol and color for each status (`◐` running, `●` needs input, `✗` error, `✓` done)
- **Priority-based attention queue** — Errors surface first, then permission prompts, then completions
- **Auto-switch** — When you're idle in the sidebar, Harald automatically brings the most critical session to the foreground, once per alert
- **Embedded terminal** — Interact directly with the active session; keystrokes are forwarded to Claude Code
- **Changes view** — Review what a session has changed, comment on lines for Claude to act on, then commit, push and open a pull request
- **Set sessions aside** — Keep the list short without ending anything; a session comes back when something happens in it
- **Reply from anywhere** — See what each session last said, and write to one without leaving another
- **Worktrees** — Give a session its own git worktree and branch, so that sessions don't edit the same files
- **Session persistence** — Sessions run outside Harald, so they survive Harald restarts or crashes
- **Event buffering** — If Harald goes down, hook events buffer to disk and are drained on restart

## Prerequisites

- **Claude Code** CLI — `claude` must be available in your PATH
- **Python 3** — passes events from Claude Code to Harald
- **Rust** 1.92+ — builds Harald when you install it

## Quick Start

```bash
cargo install --git https://github.com/vss-island/harald

cd ~/code/my-project
harald
```

Run the same install command again to update.

Once Harald is running:

1. Press **Ctrl+t**, as for a new browser tab. Claude Code starts right away in the current project, the one marked `+ ^T` in the sidebar (`^` means Ctrl).
2. Type your first message. The session is named after it.
3. To start somewhere else, press **Ctrl+n** in the sidebar: search your recent projects or type a path, and press **Enter**. You can also run the session in a new git worktree there.
4. When a session needs attention and you are in the sidebar, it appears in the main area. Type your response directly.
5. Press **Ctrl+g** to return to the sidebar and check on other sessions, **Ctrl+t** to start another one, or **Option+Shift+]** (Alt+Shift+] on Linux) to move to the next one. On a Mac, [set up the Option key](docs/keys.md#set-up-the-option-key-on-a-mac) first.

## Documentation

The documentation is at <https://vss-island.github.io/harald/>, and in [`docs`](docs/index.md):

- [Get started](docs/start.md)
- [Sessions, statuses and worktrees](docs/sessions.md)
- [Keys and mouse](docs/keys.md)
- [Review, commit and push changes](docs/changes.md)
- [Settings](docs/settings.md)
- [Files and troubleshooting](docs/troubleshooting.md)
- [How it works](docs/how-it-works.md)
- [PTY hosts & screen emulation](docs/architecture-pty.md)
- [Attention queue & state machine](docs/architecture-attention.md)
- [TUI loop, input & diff pipeline](docs/architecture-tui.md)

[Kozuki](https://github.com/vss-island/kozuki) makes the website: `kozuki build` writes it to `target/docs`, and `kozuki check` only looks for broken links.

## Building from Source

```bash
git clone https://github.com/vss-island/harald
cd harald
cargo build --release
```

The binary is at `./target/release/harald`. To install it to your PATH:

```bash
cargo install --path .
```

## Project Structure

```
harald/
├── src/
│   ├── main.rs              # Entry point, terminal setup, event loop
│   ├── app.rs               # App state, key handling, rendering
│   ├── tui/                 # UI components (layout, sidebar, main area, dialogs)
│   ├── session/             # Session model, lifecycle manager, terminal buffer
│   ├── events/              # Hook event types, attention queue, socket listener
│   ├── diff/                # Changes view: git, comments, commit and pull request
│   ├── input/               # Key encoding for sessions
│   └── host/                # Background process for each session: protocol, terminal screen
├── scripts/
│   ├── harald-hook.py       # Hook script (Python, primary)
│   ├── harald-hook.sh       # Hook script (Bash, fallback)
│   └── drive/               # Runs the real app from a script, for testing
└── docs/                    # Documentation; SUMMARY.md is the menu of the website
    ├── problem-statement.md  # Why Harald exists
    ├── spec.md               # Full technical specification
    └── design-approaches.md  # Architecture decision record
```

## License

[MIT](LICENSE)
