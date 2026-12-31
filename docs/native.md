# Run without tmux

Harald can run sessions itself, without tmux. This is new, so tmux is still the default. To try it once:

```bash
HERALD_BACKEND=native herald
```

To keep it on, add this to [`herald.toml`](settings.md):

```toml
[sessions]
backend = "native"
```

Each session then gets its own small background process, which keeps Claude Code running when Harald quits or crashes. Compared with tmux, sessions fill the whole main area, all keys are passed on, and output is drawn as it arrives.

The setting only decides where new sessions run. Sessions already open in the other backend stay in the list. Sessions end when the computer restarts; Harald then lists them as stopped and keeps their worktrees.
