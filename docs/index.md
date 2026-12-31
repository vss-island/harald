# Harald

Run many Claude Code sessions in one terminal. Harald watches all of them and brings up the one that needs you: a question about a permission, an error, or a finished task.

```sh
git clone https://github.com/vss-island/harald && cd harald
cargo install --path .
cd ~/my-project              # where Claude Code should work
herald
```

## What it does

- **[Shows who needs you](sessions.md#which-session-comes-up).** Errors come first, then questions about permissions, then finished tasks.
- **[Keeps sessions running](how-it-works.md#when-harald-stops).** They run outside of Harald, so they survive when it quits or crashes.
- **[Shows what changed](changes.md).** Read the changes of a session, comment on lines, and hand the comments back to Claude.
- **[Works with or without tmux](native.md).** Harald can also run sessions itself.

## Find your way

| You want to | Read |
| --- | --- |
| Start your first session | [Get started](start.md) |
| Know what a status means, or use worktrees | [Sessions](sessions.md) |
| Look up a key | [Keys and mouse](keys.md) |
| Review, commit and push what a session did | [Review changes](changes.md) |
| Do without tmux | [Run without tmux](native.md) |
| Change a key | [Settings](settings.md) |
| Fix a problem, or find a file | [Files and troubleshooting](troubleshooting.md) |
| Know what happens inside | [How it works](how-it-works.md) |
