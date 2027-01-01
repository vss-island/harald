# PTY hosts & screen emulation

Harald does not run Claude Code inside its own process or inside tmux. Every session gets a dedicated background host (`harald __host <spec>`) defined in `src/host/`. That host owns the PTY, stays alive if the TUI quits or crashes, and speaks a minimal versioned binary protocol over a Unix domain socket.

![Detached PTY host, binary protocol v1 framing, and dual Screen emulation across host and TUI client](diagrams/pty-multiplexer.excalidraw)

## Why two `Screen` instances exist

Both the host (`src/host/server.rs`) and every connected client (`src/host/client.rs`) maintain their own `Screen` (`src/host/screen.rs`) backed by `alacritty_terminal`:

- **The host's `Screen`** parses program output as soon as it leaves the PTY master. It immediately answers terminal queries (such as cursor position reports) via `Screen::take_replies()` back into the PTY writer thread, even when no TUI is attached. It also keeps scrollback and terminal state so a newly connected or resyncing client can reconstruct the exact screen.
- **The client's `Screen`** replays the initial `Snapshot` and subsequent raw `Output` bytes inside the TUI process (discarding query replies, because the host already answered them). When `ratatui` draws `HostedArea`, it reads directly from local memory with zero IPC round trips per frame.

> [!NOTE]
> `Screen` stores up to **5,000 lines of scrollback** (`SCROLLBACK_LINES = 5000` in `src/host/screen.rs`) and enforces a minimum size of `2` columns by `1` row so `alacritty_terminal` can always hold a wide character.

## Host lifecycle (`src/host/server.rs` & `src/host/spec.rs`)

When `SessionManager::launch()` starts a session, it spawns the current binary with the hidden `__host` subcommand and the path to the session's JSON spec file:

::: steps
1. **Persist spec privately.** `HostSpec::save()` creates `~/.harald/run/<short16>.json` with `create_new(true)` and mode `0o600` (overridable via `HARALD_STATE_DIR`). Host files deliberately do not live in `$TMPDIR`, because macOS periodically clears old files from temporary directories.
2. **Short socket paths.** `HostPaths::new()` strips non-alphanumeric characters from the UUID and keeps the first 16 hex digits (`<short16>.sock`) to stay under macOS's ~104-byte Unix socket path limit.
3. **Detach from the terminal.** `host::server::run()` calls `libc::setsid()`, calls `crate::keep_files_private()` (`umask(0o077)`), loads the spec, and `chdir`s to `/` so it never holds a project directory open.
4. **Spawn inside a clean PTY.** `start_program()` verifies `spec.cwd.is_dir()`, opens a PTY via `portable_pty::native_pty_system()`, restores the user's original umask for the child, sets `TERM=xterm-256color` and `COLORTERM=truecolor`, removes `TMUX`, `TMUX_PANE`, `TERM_PROGRAM`, and `TERM_PROGRAM_VERSION`, spawns the program, and drops the slave handle so EOF arrives when the child exits.
5. **Stream and wait.** Dedicated threads handle PTY writes, PTY reads in **16 KiB** chunks (`READ_CHUNK`), `waitid(..., WEXITED | WNOWAIT)` exit monitoring, and incoming Unix socket clients.
:::

> [!IMPORTANT]
> `waitid` uses `WNOWAIT` so the child process stays uncollected until `stop_program()` runs. That guarantees the kernel does not reuse its PID (which is also its process group ID) before Harald finishes terminating any leftover background processes it spawned.

When the user kills a session, `stop_program()` sends `SIGHUP` and `SIGTERM` to the entire process group (`libc::killpg`), waits up to **3 seconds** (`EXIT_GRACE`), escalates to `SIGKILL` if needed, collects the process, and waits up to **100 ms** (`FORCED_EXIT`) for remaining group members to vanish before deleting the session's git worktree.

## Binary framing (`src/host/protocol.rs`)

Because hosts outlive Harald upgrades, the framing format and `VERSION = 1` handshake are designed for long-term compatibility. Every frame has a 5-byte header:

```text
[ 1 byte: kind ] [ 4 bytes: big-endian u32 length ] [ payload bytes ]
```

Frames larger than **64 MiB** (`MAX_FRAME`) are rejected immediately to prevent a corrupt length from exhausting memory.

| Direction | Kind | Frame | Payload / purpose |
| --- | --- | --- | --- |
| Client → Host | `1` | `Hello` | `version: u16`, `cols: u16`, `rows: u16` |
| Client → Host | `2` | `Input` | Raw bytes to write into the PTY |
| Client → Host | `3` | `Resize` | `cols: u16`, `rows: u16` |
| Client → Host | `4` | `Kill` | Terminate process group and remove host files |
| Host → Client | `1` | `Hello` | `version: u16` |
| Host → Client | `2` | `Snapshot` | `cols`, `rows`, ANSI bytes to replay on an empty screen |
| Host → Client | `3` | `Output` | Raw PTY output bytes (also carries split snapshot tail) |
| Host → Client | `4` | `Resized` | Authoritative `cols`, `rows` |
| Host → Client | `5` | `Exited` | Child exit code (`i32`) |

Snapshots exceeding **32 MiB** (`SNAPSHOT_PART = MAX_FRAME / 2`) are split across a `Snapshot` frame followed by `Output` continuation frames.

## Backpressure, reconnects & snapshot fidelity

A slow or stalled TUI client must never block Claude Code's PTY output:

- Each connected client gets a bounded channel of **256 frames** (`CLIENT_BACKLOG = 256`).
- `Core::broadcast()` uses `try_send()` and silently drops any client whose buffer fills up.
- On the client side (`src/host/client.rs`), `Shared::receive()` detects the disconnect and attempts to reopen the socket up to **20 times** (sleeping 50 ms between retries, or 200 ms if the previous connection lived less than 1 second).
- Because the host registers the new client channel and builds the snapshot while holding the `Core` mutex, the client **misses zero bytes and sees zero duplicates**.

### What `Screen::snapshot()` preserves

Replaying raw cells alone misses subtle terminal state. `Screen::snapshot()` (`src/host/screen.rs`) serializes:

::: details Exact state serialized into snapshots
- **Alternate screen preservation:** When `TermMode::ALT_SCREEN` is active, it clones the alternate grid, swaps back to serialize the primary grid and cursor, swaps forward, emits `\x1b[?1049h\x1b[H`, and then writes the alternate grid.
- **Pending synchronized output:** If `sync_bytes_count() > 0`, synchronized mode is stopped first so buffered output is included in the snapshot instead of being lost. During live rendering, `flush_expired_sync()` also clears expired synchronized updates.
- **Private state (`HiddenState`):** Tracks scroll margins (`DECSTBM`), custom tab stops (`HTS`/`TBC`/`DECST8C`), origin mode, and G0/G1 shift-out state that `alacritty_terminal` keeps private.
- **Half-received sequences (`SequenceTail`):** Tracks partial UTF-8 characters, `ESC`, `CSI`, and `OSC`/`DCS`/`APC`/`PM`/`SOS` strings so a client connecting mid-sequence finishes parsing cleanly instead of printing garbage.
- **Grid contents, styles & modes:** Named/indexed/RGB SGR pens, wide characters and zero-width combining marks, wrap-line flags (`WRAPLINE`), `input_needs_wrap`, charsets `G0`–`G3`, and 11 "on" / 3 "off" terminal modes (cursor keys, mouse reporting, bracketed paste, cursor visibility, line wrap, alternate scroll).
:::

## Atomic spec updates (`HostSpec::update`)

When metadata changes on a running session—such as auto-naming from the first message, `last_said`, or `set_aside`—`HostSpec::update()` reads the JSON file, applies the change, writes to a sibling `.partial` file, and atomically renames it over the original. The running host never needs to reload it because it only reads the spec at startup.

> [!TIP]
> To avoid flooding the TUI event loop during heavy output, `HostClient` guards wakeups with a `dirty: AtomicBool`. Only the transition from `false` to `true` sends `AppEvent::Session(id)`; `App::render()` clears it right before reading the screen.
