# How it works

Herald combines two mechanisms with a queue:

1. **tmux** handles terminal emulation and process lifecycle. Each Claude Code session runs in its own tmux window, and Herald reads the visible one with `tmux capture-pane`. With the native backend, a background Herald process per session does this job and streams output to Herald over a Unix socket.

2. **Claude Code hooks** provide structured events. Herald registers hook scripts that fire on permission requests, tool errors, completions, and other lifecycle events. Events are delivered over Unix domain sockets.

## What comes first

The queue decides what to show you. There are four kinds of events:

| Priority | Events | Behavior |
|----------|--------|----------|
| CRITICAL | Tool errors | Surface immediately |
| HIGH | Permission prompts | Surface immediately |
| LOW | Session completions | Surface when idle |
| INFO | Status updates | Sidebar indicator only |

The queue includes debouncing (2s), per-session fairness cooldowns (5s), and stale entry aging (30s visual indicator, 5min expiry).

## When Herald stops

Sessions don't run inside Herald, so they go on when it quits or crashes. Events that arrive in the meantime are written to a file, and Herald reads them when it starts again.

## More about the design

[Why Herald exists](problem-statement.md), [the full specification](spec.md) and [the approaches that were considered](design-approaches.md) are in the repository.
