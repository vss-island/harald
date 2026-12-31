# Files and troubleshooting

Herald shows errors in the status bar at the bottom. The log has more: open `latest.log` in the folder with the logs.

## Files Herald creates

| What | Where |
| --- | --- |
| Worktrees | `herald/worktrees/` in the data folder |
| Logs | `herald/logs/` in the data folder |
| Recent projects | `herald/projects.json` in the data folder |
| Settings for Claude Code, sockets and waiting events | `$XDG_RUNTIME_DIR/herald/`. If that variable isn't set, as on macOS, `herald-<uid>/` in the system's temporary folder (`$TMPDIR`, or `/tmp`) |
| Sessions [without tmux](native.md) | `~/.herald/run/`, or the folder in `HERALD_STATE_DIR`. The files hold each session's name and first message |

The data folder is `~/Library/Application Support` on macOS. On Linux it is `$XDG_DATA_HOME`, or `~/.local/share` if that isn't set.

## A session stays at "ready"

That is normal until you send its first message. If it doesn't change after that, Herald gets no news from it. Check that `python3 --version` works, because Claude Code uses Python to tell Herald what it is doing.

## A session keeps showing "stopped" or "error"

You [dismissed it](sessions.md#dismiss-an-alert) with `d`. It still works, and still comes up at its next error, permission prompt or finished turn. Restarting Herald resets the label.

## Herald doesn't push

It refuses to push to the remote's main branch, and it needs a remote called `origin`. Start a session in a [new worktree](sessions.md#keep-sessions-apart-with-worktrees) to get a branch of its own.

## Some keys do nothing in a session

In tmux, Herald doesn't pass on `Home`, `End`, `Delete` or the function keys, and it leaves out `Alt`. [Without tmux](native.md) they work.

## A session doesn't fill the window

Herald doesn't fit sessions in tmux to the size of your window. Sessions [without tmux](native.md) fill it.

## The keys for the next and previous session do nothing

On a Mac, [set up the Option key](keys.md#set-up-the-option-key-on-a-mac) first.
