# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Build & Run

```bash
cargo build --release          # Build optimized binary at ./target/release/harald
cargo run                      # Debug build + run
cargo test                     # All tests
cargo test queue::             # Run tests for a specific module
cargo test test_debounce       # Run a single test by name
cargo test -- --test-threads=1 # Serial execution (useful for debugging)
cargo clippy                   # Lint checks
cargo insta review             # Review snapshot test changes
```

**Prerequisites:** Claude Code CLI (`claude`) in PATH, Rust 1.92+.

## Try your change in the real app

Before calling a change to Harald done, use it. `scripts/drive/drive.py` runs the real Harald with the real Claude Code, in a home folder of its own and without an account (a stand-in answers instead of the API). It needs tmux, as the terminal to run Harald in.

```bash
cargo build
drive=scripts/drive/drive.py
python3 $drive check                       # Walk through the main features (~20 s); CI runs this too
python3 $drive check crash publish         # Only these scenarios

python3 $drive start                       # Or use it by hand, on a sample project
python3 $drive key n                       # Keys have tmux names: C-g, Enter, Escape, Down
python3 $drive wait 'manual mode on'       # Prints the screen once the text shows
python3 $drive type 'write: a.txt hello'   # Makes Claude ask to create a file; `run: <command>` runs one
python3 $drive key Enter
python3 $drive click '+ Other project'
python3 $drive screen                      # The screen as text
python3 $drive shot /tmp/harald.png        # ... or as a picture, to look at layout and colours
python3 $drive stop                        # Always do this at the end
```

`scripts/drive/fake_api.py` lists the messages the stand-in understands. When you add a feature, or fix a bug that shows on screen, add a scenario to `scripts/drive/check.py`. Use `--name` to run several at once.

Not covered: a signed-in account (login, real answers) and opening a pull request on GitHub.

## Architecture

Harald is a TUI session orchestrator that manages multiple concurrent Claude Code sessions from a single terminal. It auto-surfaces sessions needing human attention (errors > permission prompts > completions).

### Core Data Flow

1. **Session launch** — `SessionManager::launch()` writes the hooks to a settings file of its own in the runtime directory, starts a background host process that runs `claude --settings <file>`, spawns a `HookListener`
2. **Event reception** — Claude Code fires hook events → hook script (Python/Bash) forwards via Unix domain socket → `HookListener` deserializes and sends to `AttentionQueue`
3. **Priority queue** — `AttentionQueue` maintains at most one entry per session, with priority replacement, error debounce (2s), and a cooldown (5s per tier) in which a session is listed but not switched to. Harald switches to an entry at most once
4. **Rendering** — Event loop (`main.rs`) uses `tokio::select!` over keyboard events, hook events, and render ticks. `App::render()` draws sidebar + main area via ratatui

### Key Modules

| Module | Responsibility |
|--------|---------------|
| `src/app.rs` | Central state, key routing, focus management (Sidebar/Main/Dialog), rendering orchestration |
| `src/session/manager.rs` | Session lifecycle (launch/kill), hook config generation, finding running sessions |
| `src/events/queue.rs` | Priority-based attention queue with debounce, fairness, and stale entry expiry |
| `src/events/hook_listener.rs` | Unix socket listener with buffer-file recovery for crash resilience |
| `src/events/status_mapper.rs` | Pure function mapping hook events → SessionStatus transitions |
| `src/projects.rs` | Recent projects, path completion and names for sessions |
| `src/legacy.rs` | Finds settings, projects and running sessions from when Harald was called Herald. The only place for the old name, apart from the hook scripts |
| `src/tmux_leftovers.rs` | Tells the user about sessions that a version from before the background processes left running in tmux |
| `src/config.rs` | TOML keybinding config loader (`harald.toml`) |
| `src/tui/sidebar.rs` | Session list, grouped by project, with status-colored indicators |
| `src/tui/theme.rs` | Colors, borders and key hints for the whole screen. Use these instead of picking colors |
| `src/tui/logo.rs` | Harald on the empty screen, who marches now and then. His pictures are in `harald.txt`, one letter per pixel. `docs/logo.png` is a copy for the README |
| `src/app/reply.rs`, `src/tui/reply.rs` | Writing to a session without opening it: sending, and the box |
| `src/tui/dialogs.rs` | Text fields, and the dialog to start a session in another project |
| `src/host/server.rs` | Background process that owns one session's terminal (`harald __host <spec>`) |
| `src/host/client.rs` | Harald's connection to a host: launch, reconnect, input, kill |
| `src/host/screen.rs` | Terminal emulation (`alacritty_terminal`), drawing, and snapshots for reconnecting clients |
| `src/host/protocol.rs` | Host/client framing. Hosts outlive upgrades, so keep it compatible |
| `src/input/term_keys.rs` | Key, paste and mouse wheel encoding for sessions |
| `src/diff/` | Diff view: `load.rs` runs git, `parse.rs` parses its output, `comment.rs` turns comments on lines into a prompt, `publish.rs` commits, pushes and opens pull requests, `view.rs` holds state and draws |
| `scripts/drive/` | Runs the real app from a script, for testing by hand and in CI |
| `scripts/harald-hook.py` | Primary hook script (Python); `harald-hook.sh` is the bash fallback |

### Session Hosts

Each session has a host process that owns the PTY and keeps its own copy of the screen, so sessions survive Harald. It forwards raw output, and Harald parses it locally. A client gets a snapshot when it connects, and one that falls behind is dropped and resynchronizes the same way. Host files live in `~/.harald/run` (`HARALD_STATE_DIR` overrides it), not the runtime directory, because macOS clears old files from `$TMPDIR`.

### SessionStatus State Machine

Defined in `src/session/model.rs`, transitions driven by `src/events/status_mapper.rs`:

```
Starting → Running (on any tool activity or notification)
Running → NeedsAttention(PermissionPrompt) (on PermissionRequest event)
Running → NeedsAttention(ToolError) (on PostToolUseFailure)
Running → NeedsAttention(Completed) (on Stop event)
NeedsAttention → Running (on new tool activity — user responded)
Any → Error (on unrecoverable failure)
```

### Focus & Input Routing

`App` uses a `Focus` enum (`Sidebar | MainArea | Dialog | Diff | Reply`) to route all keyboard input:

- **Sidebar** — session navigation (j/k/Enter), new session (Ctrl+T, or Ctrl+N to choose where), kill (Ctrl+W), dismiss (d), set aside (s, and S to show those), view changes (v), write to a session (r), quit (Ctrl+Q)
- **MainArea** — all keys forwarded to the session except `Ctrl+G` (return to sidebar), `Ctrl+T` or `Ctrl+\` (new session), and the keys that switch sessions (`Alt+}`, `Alt+{`, `Ctrl+PageDown`/`PageUp`, `Alt+1` to `9`) or write to another one (`Alt+R`)
- **Dialog** — text field editing with Tab for field cycling and path completion
- **Diff** — view of a session's changes, drawn over the main area. Comments on lines can be put in the session's prompt
- **Reply** — box to write to another session, drawn over the main area. The message goes into the prompt as pasted text, and Enter follows only once it shows there, so that it cannot answer a question

### Runtime Directory

Per-session sockets and buffer files live in a platform-specific runtime dir:
- **Linux:** `$XDG_RUNTIME_DIR/harald/`
- **macOS:** `$TMPDIR/harald-<uid>/` or `/tmp/harald-<uid>/`

Directory and files are created with restrictive permissions (0700/0600) and ownership is verified on startup.

### Patterns

- **Async:** Tokio multi-threaded runtime. Blocking work uses `spawn_blocking`. Event loop uses `tokio::select!`.
- **Error handling:** `anyhow::Result<T>` with `.context()` chaining throughout.
- **UI:** Stateless immediate-mode rendering with ratatui. No retained widget state.
- **State machine:** `SessionStatus` enum drives session lifecycle and auto-switch behavior (3s idle threshold).
- **Tests:** Co-located `mod tests {}` blocks within each source file. Snapshot tests use `insta` crate (`src/snapshots/`).

### Logging

Structured logs (via `tracing`) write to `~/.local/share/harald/logs/`. Useful for debugging hook event flow and sessions.

### Design Docs

Architectural context and decision records live in `docs/` (problem statement, full spec, design approaches). They describe the first version, which ran sessions in tmux.

## Git Commits

- Never add `Co-Authored-By` lines to commit messages
