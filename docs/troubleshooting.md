# Files and troubleshooting

Harald shows errors in the status bar at the bottom. The log has more: open `latest.log` in the folder with the logs.

## Files Harald creates

<div class="filterable" data-label="Filter paths and files...">

| What | Where |
| --- | --- |
| Worktrees | `harald/worktrees/` in the data folder |
| Logs | `harald/logs/` in the data folder |
| Recent projects | `harald/projects.json` in the data folder |
| Settings for Claude Code, sockets and waiting events | `$XDG_RUNTIME_DIR/harald/`. If that variable isn't set, as on macOS, `harald-<uid>/` in the system's temporary folder (`$TMPDIR`, or `/tmp`) |
| Running sessions | `~/.harald/run/`, or the folder in `HARALD_STATE_DIR`. The files hold each session's name, first message, last message, and set-aside timestamp |

</div>

> [!NOTE]
> The data folder is `~/Library/Application Support` on macOS. On Linux it is `$XDG_DATA_HOME`, or `~/.local/share` if that isn't set. Host files live in `~/.harald/run/` instead of `$TMPDIR` because macOS periodically clears old files out of temporary directories.

## A session stays at "ready"

That is normal until you send its first message. If it doesn't change after that, Harald gets no news from it. Check that `python3 --version` works, because Claude Code uses Python to tell Harald what it is doing.

## A session keeps showing "stopped" or "error"

You [dismissed it](sessions.md#dismiss-an-alert) with `d`. It still works, and still comes up at its next error, permission prompt or finished turn. Restarting Harald resets the label. See [The `SessionStatus` state machine](architecture-attention.md#the-sessionstatus-state-machine) for why.

## Harald doesn't push

It refuses to push to the remote's main branch, and it needs a remote called `origin`. Start a session in a [new worktree](sessions.md#keep-sessions-apart-with-worktrees) to get a branch of its own.

## Harald says that sessions are still running in tmux

Early versions ran sessions in tmux, and Harald can no longer show those. They haven't stopped. Open them with the command that Harald prints, finish what they were doing and end Claude Code there. The message goes away when none is left. A session's worktree stays until you remove it with `git worktree remove`.

## The keys for the next and previous session do nothing

On a Mac, [set up the Option key](keys.md#set-up-the-option-key-on-a-mac) first.
