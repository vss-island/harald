# Harald

Run many Claude Code sessions in one terminal. Harald watches all of them and brings up the one that needs you: a question about a permission, an error, or a finished task.

![Overview of Harald: multiple detached Claude Code session hosts streaming to one terminal, ranked by the AttentionQueue](diagrams/how-it-works.excalidraw)

```sh
cargo install --git https://github.com/vss-island/harald
cd ~/my-project              # where Claude Code should work
harald
```

## What it does

::: cards
- [Shows who needs you](sessions.md#which-session-comes-up) Errors come first, then questions about permissions, then finished tasks — once per alert.
- [Keeps sessions running](how-it-works.md#when-harald-stops) Each session runs in a detached background host, so it survives when Harald quits or crashes.
- [Shows what changed](changes.md) Read the changes of a session, comment on lines, hand comments back to Claude, and commit or open a PR.
:::

## Find your way

::: cards
- [Get started](start.md) Prerequisites, install, and launching your first session.
- [Sessions](sessions.md) Status meanings, auto-switch, quick replies, set-aside, and git worktrees.
- [Keys and mouse](keys.md) Every shortcut for the sidebar, main area, dialogs, and Mac Option setup.
- [Review changes](changes.md) Live diffs, anchored line comments, commit, push, and pull requests.
- [Settings](settings.md) Remap keys and set provider defaults in `harald.toml`.
- [Files and troubleshooting](troubleshooting.md) Runtime directories, logs, worktrees, and common fixes.
:::

## Under the hood

::: cards
- [How it works](how-it-works.md) System topology, priority tiers, crash recovery, and full module map.
- [PTY hosts & screen emulation](architecture-pty.md) Detached `__host` processes, binary framing, and dual `alacritty_terminal` screens.
- [Attention queue & state machine](architecture-attention.md) Claude Code hooks, redacted buffering, debounce, cooldown, and transitions.
- [TUI loop, input & diff pipeline](architecture-tui.md) `tokio::select!` pacing, key encoding, safe replies, and scratch-index diffs.
:::
