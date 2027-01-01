# Sessions

The sidebar groups sessions by project and shows each with what was last said in it: your message, Claude's answer, or what it asks. When the list is too long for that, it shows only the names. A count in its title, such as `● 1`, says how many sessions need input or have an error.

## What each status means

| Status | Meaning |
| --- | --- |
| `○ ready` | It waits for its first message, or Harald has just found it again and has no news from it yet |
| `◐ running` | Claude Code is working |
| `● needs input` | Claude Code waits for you, such as for permission to use a tool or for an answer to a question |
| `✗ error` | A tool call or a request to Claude failed. After a failed tool call, Claude Code may go on by itself, and the status is then `running` again |
| `✓ done` | Claude Code has finished its turn |
| `■ stopped` | You dismissed a finished turn, or the session has ended |

## Which session comes up

When the sidebar has the focus and you haven't pressed a key for three seconds, Harald opens the session that needs you most:

1. Failed tool calls
2. Permission prompts and other questions
3. Finished turns

Among sessions of the same kind, the one that has waited longest comes first. Harald doesn't switch while you are in a session, look at changes, fill in the form for a new session, or are asked whether to kill a session.

Harald takes you to each alert once. If you leave the session without answering, it still counts as needing attention, but Harald doesn't pull you back.

> [!NOTE]
> Curious about debounce windows, tier cooldowns, and how Claude Code hooks drive these statuses? Read [Attention queue & state machine](architecture-attention.md).

### Dismiss an alert

Press `d` in the sidebar to dismiss an error or a finished turn. The session doesn't end, and Harald brings it up again at its next error, permission prompt or finished turn. Its label stays at `stopped` or `error` until you restart Harald, even if it goes on working.

A permission prompt can't be dismissed this way. With `d` its label changes to `running`, but the prompt still counts as needing attention until you answer it.

## Set a session aside

When you are done with a session but may need it again, select it in the sidebar and press `s`. It moves below the others, under **Set aside**, and Harald shows the next one. The session doesn't end, and its worktree stays.

Press `S` or click **Set aside** to see these sessions, the latest first, each with its folder. There you can open one as usual, or press `s` to bring it back.

A session comes back by itself when you send it a message, and when it asks for input, has an error, finishes a turn, or ends in the middle of one. You can therefore also set aside one that is still working. If it was already waiting for your answer, it still counts as needing attention, and is back in the list when you restart Harald.

## Write to another session

Press `Alt+r` in a session to answer another one without leaving it. A box opens at the bottom with what that session last said. Write your message and press `Enter`: Harald sends it, and you are back where you were. In the sidebar, `r` does the same for the selected session.

- `Alt+r` picks the session with the latest news: one that has finished or asks something. `↑` and `↓` choose another.
- `Esc` closes the box and keeps what you wrote, until you quit Harald. A message that is being sent still goes out.
- A session that is working gets your message when Claude Code is ready for it.
- A question with choices, such as a permission prompt, can't be answered from the box. `Tab` opens the session.
- Commands such as `/compact` work too. Write them out in full: as in Claude Code, a part of a name runs the first command that matches, so `/cle` runs `/clear`. A message can't start with `!` or end with `\`, which mean something else in Claude Code's prompt.
- If the session's prompt already has text that you didn't send, Harald leaves it alone and says so.

> [!TIP]
> Under the hood, quick replies inspect the target screen to confirm an empty prompt before sending chunked bracketed pastes and `Enter`. See [Safe quick-reply state machine](architecture-tui.md#safe-quick-reply-state-machine-srcappreplyrs).

## Choose where a session runs

`Ctrl+t` starts a session right away in the current project. `Ctrl+n` in the sidebar opens a form first:

1. **Project:** search the projects you used last, or type a path such as `~/code/api`. `Tab` completes a path.
2. **Run in:** this folder, or a new worktree.
3. **Name:** leave it empty to name the session after its first message.

Press `Enter` in any field to start the session. The form's keys are in [Keys and mouse](keys.md#new-session-form).

## Keep sessions apart with worktrees

Sessions in the same folder edit the same files. With **New worktree**, a session gets its own [git worktree](https://git-scm.com/docs/git-worktree) and a new branch, such as `harald/docs-copy-161c1563`.

- The worktree starts from your last commit, without your uncommitted changes. The project has to be a git repository with at least one commit.
- Harald remembers the choice for each project. If the last session there had a worktree, `Ctrl+t` gives the next one a worktree too, and the sidebar shows `+ worktree ^T`.

> [!WARNING]
> When you end a session with `Ctrl+w`, Harald deletes its worktree and branch, with any changes you haven't committed, merged or pushed. It asks first, and says when that applies: `y` deletes them, and any other key keeps the session.

## Quit and come back

Sessions go on when Harald quits or crashes. Start `harald` again and it finds them, and catches up on what happened in the meantime. Restarting the computer ends all sessions, but their worktrees stay. See [PTY hosts & screen emulation](architecture-pty.md) for how detached session hosts work.
