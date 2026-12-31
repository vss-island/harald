# Review changes

Press `v` in the sidebar to see what a session has changed, new files included. The view updates as the session works.

## Comment on a line

1. Move to a line and press `c`, then write what you think of it.
2. Press `s` to open the session.
3. Press `Ctrl+s` there. This puts your comments in the prompt, ready to submit.

## Commit and push

`P` first shows what it is going to commit and where it will go. It never pushes to the remote's main branch, so use a session with its own worktree for that. Pull requests need the [GitHub CLI](https://cli.github.com) (`gh`), signed in.

## Keys

| Key | Action |
|-----|--------|
| `j` / `k`, `PageDown` / `PageUp` | Move |
| `n` / `p` | Next or previous file |
| `g` / `G` | First or last line |
| `Tab` | Switch between uncommitted changes and everything on the branch |
| `P` | Commit all changes, and optionally push them and open a pull request |
| `Ctrl+r` / `r` | Refresh |
| `c` | Comment on the line or file, or change its comment (save it empty to remove it) |
| `s` | Open the session to give it the comments: `Ctrl+s` there puts them in the prompt, ready to submit |
| `Esc` / `q` / `v` | Close |

They can be changed under [`[keys.diff]`](settings.md#keys).
