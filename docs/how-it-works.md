# How it works

Harald separates **running your agents** from **rendering your screen**. Each Claude Code session runs inside a detached background process (`harald __host <spec>`), while the Harald TUI connects to those hosts over Unix domain sockets and listens to structured lifecycle hooks from Claude Code to decide which session needs you next.

![Harald system topology showing detached hosts, Claude Code hooks, async event ingestion channels, the tokio main loop, and on-disk persistence](diagrams/system-topology.excalidraw)

*Click any highlighted box in the diagram to jump to its deep dive.*

## Two mechanisms, one event loop

1. **A background host process for each session (`src/host/`).** Calling `harald __host <spec>` puts the host in its own session (`setsid`), allocates a PTY via `portable-pty`, runs `claude --settings <file>`, keeps an authoritative `alacritty_terminal` screen, and streams raw terminal output over a Unix socket to any connected TUI client.
2. **Structured Claude Code hooks (`src/events/`).** For every session, Harald writes a private per-session settings file (`<id>.settings`) that invokes `scripts/harald-hook.py` on lifecycle events. Events arrive over a per-session Unix socket (`<id>.sock`), or fall back to a locked, bounded buffer file (`<id>.buffer`) whenever the TUI is not running.

Both streams converge on an unbounded `mpsc` channel of `AppEvent` values inside `run_loop()` (`src/main.rs`), alongside keyboard/mouse input and async git diff/publish jobs.

## Explore the internals

::: cards
- [PTY hosts & screen emulation](architecture-pty.md) Detached host lifecycle, binary framing v1, dual `Screen` emulation, `SequenceTail` snapshots, and safe process-group shutdown.
- [Attention queue & state machine](architecture-attention.md) Hook ingestion, buffer recovery, `SessionStatus` transitions, priority ordering, 2 s error debounce, 5 s tier cooldown, and 3 s auto-switch.
- [TUI loop, input & diff pipeline](architecture-tui.md) `tokio::select!` frame pacing, `Focus` key routing, `term_keys` encoding, quick-reply state machine, and scratch-index git diff & publish.
:::

## What comes first

The `AttentionQueue` (`src/events/queue.rs`) decides what to show you. There are four priority tiers derived from `HookEventName::priority()` (`src/events/types.rs`):

| Priority | Events | Behavior |
|----------|--------|----------|
| CRITICAL | `PostToolUseFailure`, `StopFailure` | Come first |
| HIGH | `PermissionRequest` (and input `Notification`s) | Come second |
| LOW | `Stop` | Come last |
| INFO | `PreToolUse`, `PostToolUse`, `Notification`, `UserPromptSubmit`, `SubagentStart` | Update status in the sidebar and clear non-permission entries |

Harald only switches the session on screen when you are idle, as described in [Which session comes up](sessions.md#which-session-comes-up). A session has at most one queue entry. Errors that follow each other within 2 seconds are debounced into one, and Harald waits 5 seconds before switching to the same session again for the same priority tier; until then the session is only marked in the sidebar. It never switches twice for the same alert.

## When Harald stops

The background host processes keep running when Harald quits or crashes, and so do the Claude Code sessions inside them. They end when the computer restarts; on the next launch, `SessionManager::discover_hosted()` lists lost sessions as `stopped` so their git worktrees remain visible until you explicitly remove them.

Hook events that arrive while Harald is down are redacted (stripping `tool_input`) and appended to `<id>.buffer` under `flock` (capped at the last 500 lines). On restart, `HookListener::drain_buffer()` binds the socket first and atomically renames the buffer file before reading it so no event is lost or replayed out of order.

## Module map

<div class="filterable" data-label="Filter modules...">

| Path | Responsibility |
| --- | --- |
| `src/main.rs` | Entry point (`__host` dispatch vs TUI), runtime dir permissions (`0700`), logging, `tokio::select!` event loop |
| `src/app.rs` | Central `App` struct, `Focus` routing, auto-switch, mouse handling, diff/publish coordination, render orchestration |
| `src/app/reply.rs` | Quick-reply state machine (`PromptLine` safety check, chunked bracketed paste, Enter confirmation) |
| `src/host/server.rs` | Detached session host owning the PTY, process group, `UnixListener`, and graceful/forced kill |
| `src/host/client.rs` | `HostClient` connection, ordered writer thread, auto-reconnect (×20), dirty-flag coalescing |
| `src/host/protocol.rs` | Versioned binary framing (`1 B kind + 4 B BE length + payload`, 64 MiB max frame) |
| `src/host/screen.rs` | `alacritty_terminal` wrapper, 5,000-line scrollback, `HiddenState`, `SequenceTail`, ANSI snapshot serializer |
| `src/host/spec.rs` | `HostSpec` JSON persistence (`~/.harald/run/`), atomic `.partial` rename updates, short 16-hex socket paths |
| `src/events/types.rs` | `HookEvent`, `HookEventName`, `Priority`, `asks_for_input()`, `subject()` |
| `src/events/hook_listener.rs` | Per-session Unix socket listener and atomic `.buffer` drain |
| `src/events/queue.rs` | `AttentionQueue` with priority replacement, 2 s debounce, 5 s cooldown, `seen` tracking |
| `src/session/model.rs` | `Session`, `SessionStatus`, `AttentionReason`, `Said` (20,000-char cap), sidebar preview |
| `src/session/state_machine.rs` | Pure `transition(status, event)` function driving every state change |
| `src/session/manager.rs` | Launch/rollback, hook setup, `discover_hosted()`, worktree-aware kill |
| `src/provider/claude_code.rs` | Per-session `--settings` hook config, legacy cleanup, `prompt_line()` screen inspection |
| `src/diff/load.rs` | Non-locking `git diff` using a scratch index copy, `Uncommitted` vs `Branch` scope, 8 MiB cap |
| `src/diff/parse.rs` | Unified diff parser into `Diff`, `FileDiff`, `DiffLine`, `FileStatus` |
| `src/diff/comment.rs` | Line/file `Anchor` with `follow()` relocation and control-char-sanitized `to_prompt()` |
| `src/diff/publish.rs` | Two-phase `prepare` → confirm `Plan` → `publish` (commit, push, `gh` PR) in a detached process group |
| `src/tui/` | Stateless `ratatui` widgets: `layout.rs`, `sidebar.rs`, `main_area.rs`, `dialogs.rs`, `reply.rs`, `publish.rs`, `status_bar.rs`, `theme.rs`, `logo.rs` |
| `src/input/term_keys.rs` | xterm key, bracketed paste (ESC-stripped), and SGR mouse encoding |
| `src/worktree.rs` | Git worktrees stored externally under `<data-dir>/harald/worktrees/` |
| `src/config.rs` | `harald.toml` loader for `[keys.*]` and `[providers]` |
| `src/projects.rs` | Recent projects persistence, path completion, and auto-naming from the first prompt |
| `src/legacy.rs` | Compatibility layer migrating settings/sessions from the earlier name |
| `src/tmux_leftovers.rs` | Startup notice for sessions left running in tmux by early versions |
| `scripts/harald-hook.py` | Hook forwarder invoked by Claude Code; buffers redacted JSON on socket failure |

</div>

## More about the design

[Why Harald exists](problem-statement.md), [the full specification](spec.md) and [the approaches that were considered](design-approaches.md) are in the repository. They describe the first version, which ran sessions in tmux.
