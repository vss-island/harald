# How it works

Harald combines two mechanisms with a queue:

1. **tmux** handles terminal emulation and process lifecycle. Each Claude Code session runs in its own tmux window, and Harald reads the visible one with `tmux capture-pane`. With the native backend, a background Harald process per session does this job and streams output to Harald over a Unix socket.

2. **Claude Code hooks** provide structured events. Harald registers hook scripts that fire on permission requests, tool errors, completions, and other lifecycle events. Events are delivered over Unix domain sockets.

## What comes first

The queue decides what to show you. There are four kinds of events:

| Priority | Events | Behavior |
|----------|--------|----------|
| CRITICAL | Tool errors | Come first |
| HIGH | Permission prompts and other questions | Come second |
| LOW | Session completions | Come last |
| INFO | Status updates | Only change the status in the sidebar |

Harald only changes the session on screen when you are idle, as described in [Which session comes up](sessions.md#which-session-comes-up). A session has one entry at most. Errors that follow each other within 2 seconds count as one, and Harald waits 5 seconds before it switches to the same session again for something of the same priority; until then the session is only marked in the list. It never switches twice for the same thing.

## When Harald stops

Sessions don't run inside Harald, so they go on when it quits or crashes. Events that arrive in the meantime are written to a file, and Harald reads them when it starts again.

## More about the design

[Why Harald exists](problem-statement.md), [the full specification](spec.md) and [the approaches that were considered](design-approaches.md) are in the repository.
