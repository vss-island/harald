# TUI loop, input & diff pipeline

Harald's frontend is an immediate-mode `ratatui` interface driven by a single `tokio::select!` loop in `src/main.rs`. Every frame splits the terminal cleanly, routes input by the active `Focus` mode, encodes forwarded keys for PTY sessions, and runs git operations asynchronously so the UI stays responsive even on large repositories.

![Focus input routing, 70/30 TUI layout, and git diff, comment, and publish pipeline](diagrams/diff-and-tui.excalidraw)

## Event loop & frame pacing (`src/main.rs`)

`run_loop()` multiplexes three wakeup sources inside `tokio::select!`:

1. **`app.event_rx.recv()`** — receives `AppEvent` variants from the dedicated crossterm reader thread (`Key`, `Mouse`, `Paste`, `Resize`), per-session `HookListener`s (`Hook`), `HostClient` dirty wakeups (`Session`), and background git tasks (`Diff`, `PublishPlanned`, `Published`).
2. **`sleep_until(next_draw)`** — drives redraws and updates the marching Harald logo when no session is selected.
3. **`drain_interval.tick()`** — drains hook buffer files every **2 seconds** as a safety net.

Two timing constants keep output smooth without delaying typing echo:

- **`IDLE_TICK = 1s`** — refreshes session ages in the title bar when nothing else arrives.
- **`MIN_FRAME = 8ms`** — throttles redraws *only* when triggered by PTY output (`output_pending`), capping output repaints around ~120 Hz while key presses always redraw immediately.

Before sleeping, the loop executes pending async lifecycle work outside the `select!`: `process_pending_launch()`, `process_pending_kill()`, and `continue_reply()`.

## Layout (`src/tui/layout.rs`)

`layout::split()` divides the terminal into three non-overlapping rectangles:

- **`Areas::content` (70% width)** — renders the active session (`HostedArea`), the `DiffView` (with optional `PublishDialog` overlay), the `ReplyBox` overlay, or the empty-screen Harald logo.
- **`Areas::sidebar` (30% width)** — renders project groups, live status icons, one-line previews, and the collapsible `Set aside` section.
- **`Areas::status` (1 row, full width)** — renders clickable key hints for the active mode and transient error messages (cleared on the next key press).

## Input routing & key encoding

`App::handle_key()` (`src/app.rs`) checks two global guards before dispatching:

- **`typing_ahead` guard:** If a session failed to start, keystrokes for the next **1 second** (`TYPING_PAUSE`) are swallowed so text intended for Claude Code never triggers sidebar commands.
- **`confirming_kill` guard:** When confirming a kill, `y` (without modifiers) queues `pending_kill`; any other key cancels without performing another action.

Otherwise, input dispatches by `Focus` (`Sidebar | MainArea | Dialog | Diff | Reply`):

- **`MainArea` forwarding (`src/input/term_keys.rs`):** After checking Harald's own bindings (`return_to_sidebar`, `new_session`, `reply`, `insert_comments`, session switchers, and scroll keys when not on the alternate screen), every remaining key is converted by `term_keys::encode_key(key, app_cursor)`. It emits xterm modifier parameters (`1 + shift + 2*alt + 4*ctrl`), respects `DECCKM` (`APP_CURSOR`) arrow prefixes, converts bracketed pastes with `\x1b` stripped so pasted content cannot break out of `\x1b[200~...\x1b[201~`, and encodes SGR mouse clicks and wheel events (`\x1b[<button;col;rowM`).
- **Configurable bindings (`src/config.rs`):** `harald.toml` overrides default keys for `[keys.sidebar]`, `[keys.main_area]`, `[keys.dialog]`, and `[keys.diff]`. Unrecognized keys are ignored; if none remain for an action, defaults are kept.

## Safe quick-reply state machine (`src/app/reply.rs`)

Sending a message to another session without leaving your current one risks accidentally pressing `Enter` on a permission prompt or overwriting an unfinished draft. Harald avoids both with a screen-aware state machine:

::: steps
1. **Inspect the prompt box.** `ClaudeCodeProvider::prompt_line()` scans the target session's `Screen::rows()` for the `❯` line between two horizontal `─` rules. It distinguishes `Empty` (including dim ghost suggestions), `Text` (user draft already present or scrolled `↑` indicator), and `Hidden` (such as a choice menu).
2. **Reject unsafe states.** If the prompt is not `Empty`, if the session has ended, or if the message starts with `!` (shell escape) or ends with `\` (line continuation), Harald refuses and explains why.
3. **Chunked bracketed paste.** The message is split into **200-character** pieces (`pieces()`), and each chunk is sent with bracketed paste framing (`term_keys::encode_paste(piece, true)`) so Claude Code treats it as typed text rather than a pasted attachment block.
4. **Confirm before `Enter`.** `App::continue_reply()` runs on every loop iteration. It sends `\r` *only* once `prompt_line()` switches to `PromptLine::Text` and `session.question().is_none()`.
5. **Wait for submission.** Once the line leaves `PromptLine::Text`, Harald records `last_said` (unless a faster answer already replaced it) and closes the box. If any step exceeds **5 seconds** (`SEND_TIMEOUT`), the box restores the draft with an error.
:::

## Git diff, comments & publish pipeline (`src/diff/`)

### Loading diffs without touching the session's index (`src/diff/load.rs`)

When you press `v` (or when a tool finishes while a diff is open), `load::load()` runs asynchronously:

- Sets `GIT_OPTIONAL_LOCKS=0` on every git command so Harald never blocks the session's own git operations.
- Supports two scopes: `Uncommitted` (vs `HEAD`, or the empty tree if no commits exist) and `Branch` (merge-base against the worktree's source checkout `HEAD`, falling back through `origin/HEAD`, `origin/main`, `origin/master`, `main`, `master`).
- **Shows untracked files safely:** Copies the repository index into a temporary `Scratch` file (deleted on `Drop`), lists untracked non-ignored files (excluding `**/.claude/settings.local.json`), skips unreadable files or nested repos so one bad entry cannot hide the rest, and runs `git add --intent-to-add` against `GIT_INDEX_FILE=<scratch>`. The real index is never modified.
- Reads output up to **8 MiB** (`MAX_BYTES`); larger diffs are killed and marked `truncated`.
- Parses output via `parse::parse()` (`src/diff/parse.rs`) into `FileDiff` entries (`Modified`, `Added`, `Deleted`, `Renamed`) and `DiffLine` rows (`File`, `Hunk`, `Context`, `Added`, `Removed`, `Note`).

### Anchored review comments (`src/diff/comment.rs`)

Every comment attaches to an `Anchor` recording the file path, optional line number, `removed` flag, line text, and the text of the line immediately above it (`above`). When the diff reloads after Claude edits the file, `Anchor::follow()` tracks the line if lines above shifted—requiring `above` to match whenever identical lines (like `}`) appear multiple times.

`to_prompt()` formats all comments into a single prompt, stripping control characters from file paths so crafted filenames cannot inject terminal escapes. Unsent comments survive closing the diff view in `App::unsent_comments` and are inserted into Claude's prompt on `Ctrl+s`.

### Two-phase commit, push & PR (`src/diff/publish.rs`)

Publishing never runs blindly:

1. **`prepare` (read-only):** Inspects files, earlier local commits, remote target, visibility, and a content `tree` hash, returning a `Plan` shown inside `PublishDialog`.
2. **`publish` (after confirmation):** Executes `Commit`, `Push`, or `PullRequest` (`gh`) only if the repository still matches the planned tree. Commands run in their own process group (`setsid`) with `GIT_TERMINAL_PROMPT=0` and `GH_PROMPT_DISABLED=1` so password prompts fail cleanly instead of corrupting the TUI. Dropping a running command group sends `SIGTERM`, waits **3 seconds** (`STOP_GRACE`), and then escalates to `SIGKILL`.
