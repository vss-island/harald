# How it works

Herald combines two mechanisms with a queue:

1. **tmux** handles terminal emulation and process lifecycle. Each Claude Code session runs in its own tmux window, and Herald reads the visible one with `tmux capture-pane`. With the native backend, a background Herald process per session does this job and streams output to Herald over a Unix socket.

2. **Claude Code hooks** provide structured events. Herald registers hook scripts that fire on permission requests, tool errors, completions, and other lifecycle events. Events are delivered over Unix domain sockets.

## What comes first

The queue decides what to show you. There are four kinds of events:

| Priority | Events | Behavior |
|----------|--------|----------|
| CRITICAL | Tool errors | Come first |
| HIGH | Permission prompts and other questions | Come second |
| LOW | Session completions | Come last |
| INFO | Status updates | Only change the status in the sidebar |

Herald only changes the session on screen when you are idle, as described in [Which session comes up](sessions.md#which-session-comes-up). A session has one entry at most. Errors that follow each other within 2 seconds count as one, and Herald waits 5 seconds before it switches to the same session again for something of the same priority; until then the session is only marked in the list. It never switches twice for the same thing.

## When Herald stops

Sessions don't run inside Herald, so they go on when it quits or crashes. Events that arrive in the meantime are written to a file, and Herald reads them when it starts again.

## More about the design

[Why Herald exists](problem-statement.md), [the full specification](spec.md) and [the approaches that were considered](design-approaches.md) are in the repository.
