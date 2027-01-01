# Attention queue & state machine

Harald avoids scraping terminal text to guess what Claude Code is doing. Instead, it configures per-session Claude Code hooks that deliver structured JSON events over Unix sockets. Those events drive two distinct components: a **pure state machine** for the sidebar label (`src/session/state_machine.rs`), and a **priority queue** that decides whether and when to bring a session to the foreground (`src/events/queue.rs`).

![SessionStatus state machine transitions and four-stage AttentionQueue pipeline](diagrams/attention-state-machine.excalidraw)

## Per-session hook delivery

For every launched session, `ClaudeCodeProvider::install_hooks()` (`src/provider/claude_code.rs`) writes a private JSON file at `<runtime-dir>/<session-id>.settings` and passes it to Claude Code via `--settings <file>`. Keeping hooks in a per-session file avoids polluting `.claude/settings.local.json` and isolates multiple sessions running in the same repository.

Harald registers **8 managed events**:

- `PermissionRequest`
- `PostToolUse`
- `PostToolUseFailure`
- `Stop`
- `StopFailure`
- `Notification`
- `UserPromptSubmit`
- `SubagentStart`

Each hook command runs `python3 harald-hook.py` with `CLAUDE_SESSION_ID` (Harald's UUID, not Claude Code's internal ID) and `HARALD_SOCKET`, suffixed with `|| true` so a missing script or runtime glitch never blocks Claude Code with exit code 2.

### Crash recovery & redacted buffering

In `scripts/harald-hook.py`:

1. It replaces `session_id` with `CLAUDE_SESSION_ID` and tries to send the JSON line over the Unix socket with a 2-second timeout.
2. If delivery succeeds, it exits immediately—an event Harald received is never buffered, because replaying it later could undo newer state.
3. If Harald is unreachable (quit or crashed), it builds a **redacted** payload containing only `session_id`, `hook_event_name`, `tool_name`, `tool_use_id`, `notification_type`, and `last_assistant_message` (**never `tool_input`**), and appends it to `<id>.buffer` under `fcntl.flock(LOCK_EX)`.
4. The buffer file is trimmed to the **last 500 lines**.

When Harald starts again, `spawn_hook_listener()` (`src/main.rs`) **binds the socket first**, then calls `HookListener::drain_buffer()` (`src/events/hook_listener.rs`), which atomically renames `<id>.buffer` to `<id>.draining`, parses valid JSON lines, and removes the file. During the TUI loop, a fallback timer also drains buffers every **2 seconds**.

## Notification filtering (`src/app.rs` & `src/events/types.rs`)

Before an event enters the queue or state machine, `App::handle_hook_event()` applies a few careful rules:

- **Unknown or ended sessions** are dropped immediately (stale buffer events never resurrect closed sessions).
- **Idle reminders** (`Notification` with `notification_type == "idle_prompt"`) are ignored so they do not falsely mark a waiting session as running.
- **Input notifications** (`permission_prompt`, `elicitation_dialog`, `elicitation_url_dialog`, `agent_needs_input`) are promoted to `HookEventName::PermissionRequest` *only* if the session currently appears `Starting` or `Running` and has no existing queue entry. Otherwise they are treated as reminders (for example, of a prompt the user already dismissed).
- **Bringing back set-aside sessions:** `UserPromptSubmit`, `PermissionRequest`, `PostToolUseFailure`, `Stop`, and `StopFailure` automatically clear `set_aside` and bring the session back into the main list.
- **Capturing context:** `UserPromptSubmit` names an unnamed session from its first message and records `last_said`; `Stop` records `last_assistant_message` (capped at `20,000` characters in `Said::LIMIT`); `PermissionRequest` extracts a one-line `subject()` from `questions[0].question`, `command`, `file_path`, or `url`.
- **Auto-refreshing diffs:** `PostToolUse`, `PostToolUseFailure`, `Stop`, and `StopFailure` trigger a background diff reload when that session's diff view is currently open.

## The `SessionStatus` state machine

Defined in `src/session/model.rs` and driven by the pure function `state_machine::transition()` (`src/session/state_machine.rs`):

| Current state | Event | Next state | Sidebar label |
| --- | --- | --- | --- |
| `Starting` / `Running` / `NeedsAttention` | `PreToolUse`, `PostToolUse`, `Notification`, `UserPromptSubmit`, `SubagentStart` | `Running` | `◐ running` |
| `Starting` / `Running` / `NeedsAttention` | `PermissionRequest` | `NeedsAttention(PermissionPrompt)` | `● needs input` |
| `Starting` / `Running` / `NeedsAttention` | `PostToolUseFailure`, `StopFailure` | `NeedsAttention(ToolError)` | `✗ error` |
| `Starting` / `Running` / `NeedsAttention` | `Stop` | `NeedsAttention(Completed)` | `✓ done` |
| `Starting` / `Running` / `NeedsAttention` | `SessionStart`, `SessionEnd` | *(no change)* | — |
| `NeedsAttention(Completed)` | `UserDismiss` (`d`) | `Stopped` (terminal) | `■ stopped` |
| `NeedsAttention(ToolError)` | `UserDismiss` (`d`) | `Error { "dismissed" }` (terminal) | `✗ error` |
| `NeedsAttention(PermissionPrompt)` | `UserDismiss` (`d`) | `Running` | `◐ running` |
| **Any state** | `UserKill` / `ProcessExited` | `Stopped` (terminal) | `■ stopped` |

> [!WARNING]
> Both `Stopped` and `Error { .. }` are **terminal states** in `state_machine::transition()`: once entered, all future hook events return `None`, which is why a dismissed error or finished turn keeps its `error` or `stopped` label until you restart Harald—even while the `AttentionQueue` continues to accept and surface new alerts for that session.

## The `AttentionQueue` invariants (`src/events/queue.rs`)

While `SessionStatus` describes what to show on a row, `AttentionQueue` decides which session should interrupt you. It enforces six invariants:

1. **At most one entry per session.** New events either replace the existing entry or are ignored.
2. **Priority ranking.** Ordered by `Priority` descending, then `entered_at` ascending (FIFO within the same tier):
   - `Critical` (`3`): `PostToolUseFailure`, `StopFailure`
   - `High` (`2`): `PermissionRequest`
   - `Low` (`1`): `Stop`
   - `Info` (`0`): never enters the queue; clears existing non-permission entries
3. **Seen entries yield.** Lower-priority events never overwrite a higher-priority unseen entry. Once `mark_seen()` marks an entry as viewed, a new alert of any priority can replace it.
4. **Error debounce (2 seconds).** Repeated `Critical` events for the same session within `debounce_duration = 2s` are coalesced and do not trigger a new switch.
5. **Fairness cooldown (5 seconds per tier).** Each `(SessionId, Priority)` tracks `last_entry_time`. Re-entering the same tier within `fairness_cooldown = 5s` still lists the session in the queue, but sets `switch_after = last + 5s` so a noisy session cannot yank focus repeatedly. Switching to the entry starts a fresh 5-second cooldown.
6. **Resolution matching.** `PostToolUse` clears a pending `PermissionPrompt` when `tool_use_id` matches (or as a fallback when either side omits `tool_use_id`). A mismatched `tool_use_id` leaves the prompt pending.

> [!TIP]
> Notice the subtle interaction with `d` on a permission prompt: `dismiss_permission()` is not called by `d`, so the queue keeps the `PermissionPrompt` active until the tool executes (`PostToolUse`) or the session moves on.

## Auto-switch gate (`App::try_auto_switch`)

When `AttentionQueue::process_event()` returns `true`, `App::try_auto_switch()` switches to the entry returned by `next_to_show()` (highest priority, oldest first, `!seen`, `switch_after <= now`) **only if all of these hold**:

- `focus == Focus::Sidebar` (never interrupts `MainArea`, `Dialog`, `Diff`, or `Reply`).
- `confirming_kill.is_none()` (never switches while asking whether to kill a session).
- `is_idle()` is true: more than **3 seconds** (`idle_threshold = Duration::from_secs(3)`) have elapsed since `last_keypress`.

When Harald switches automatically, it calls `mark_switched()` (which also marks the entry `seen` and updates the tier cooldown), so leaving a session without answering never pulls you back to it a second time.
