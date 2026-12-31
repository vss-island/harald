# Sessions

The sidebar groups sessions by project and shows one line for each. A count in its title, such as `● 1`, says how many sessions need input or have an error.

## What each status means

| Status | Meaning |
| --- | --- |
| `○ ready` | It waits for its first message, or Herald has just found it again and has no news from it yet |
| `◐ running` | Claude Code is working |
| `● needs input` | Claude Code waits for you, such as for permission to use a tool or for an answer to a question |
| `✗ error` | A tool call failed. Claude Code may go on by itself, and the status is then `running` again |
| `✓ done` | Claude Code has finished its turn |
| `■ stopped` | You dismissed a finished turn, or the session has ended |

## Which session comes up

When the sidebar has the focus and you haven't pressed a key for three seconds, Herald opens the session that needs you most:

1. Failed tool calls
2. Permission prompts and other questions
3. Finished turns

Among sessions of the same kind, the one that has waited longest comes first. Herald doesn't switch while you are in a session, look at changes, fill in the form for a new session, or are asked whether to end a session.

Herald takes you to each alert once. If you leave the session without answering, it stays on the list of those that need you, but it doesn't pull you back.

### Dismiss an alert

Press `d` in the sidebar to dismiss an error or a finished turn. The session doesn't end, and Herald brings it up again at its next error, permission prompt or finished turn. Its label stays at `stopped` or `error` until you restart Herald, even if it goes on working.

A permission prompt can't be dismissed this way. With `d` its label changes to `running`, but it still counts as needing attention until you answer it.

## Choose where a session runs

`Ctrl+t` starts a session right away in the current project. `Ctrl+n` in the sidebar opens a form first:

1. **Project:** search the projects you used last, or type a path such as `~/code/api`. `Tab` completes a path.
2. **Run in:** this folder, or a new worktree.
3. **Name:** leave it empty to name the session after its first message.

Press `Enter` in any field to start the session. The form's keys are in [Keys and mouse](keys.md#new-session-form).

## Keep sessions apart with worktrees

Sessions in the same folder edit the same files. With **New worktree**, a session gets its own [git worktree](https://git-scm.com/docs/git-worktree) and a new branch, such as `herald/docs-copy-161c1563`.

- The worktree starts from your last commit, without your uncommitted changes. The project has to be a git repository with at least one commit.
- Herald remembers the choice for each project. If the last session there had a worktree, `Ctrl+t` gives the next one a worktree too, and the sidebar shows `+ worktree ^T`.

> [!WARNING]
> When you end a session with `Ctrl+w`, Herald deletes its worktree and branch, with any changes you haven't committed, merged or pushed. It asks first, and says when a worktree would be deleted: `y` ends the session, and any other key keeps it.

## Quit and come back

Sessions go on when Herald quits or crashes. Start `herald` again and it finds them, and catches up on what happened in the meantime. Restarting the computer ends all sessions, but their worktrees stay.

Sessions in tmux can also be opened without Herald, with `tmux attach -t herald`.
