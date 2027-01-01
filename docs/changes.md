# Review changes

Press `v` in the sidebar to see what a session has changed, new files included. The view updates automatically as tool calls finish.

## Comment on a line

::: steps
1. Move to a line and press `c`, then write what you think of it.
2. Press `s` to open the session.
3. Press `Ctrl+s` there. This puts your comments in the prompt, ready to submit.
:::

> [!NOTE]
> Harald tracks each comment by its line text and the line immediately above it, so comments stay anchored even if Claude edits lines higher up in the file. Unsent comments survive closing the diff view.

## Commit and push

`P` first shows what it is going to commit and where it will go, and only proceeds after you confirm. It never pushes to the remote's main branch, so use a session with its own worktree for that. Pull requests need the [GitHub CLI](https://cli.github.com) (`gh`), signed in.

> [!TIP]
> Diff loading copies the git index to a scratch file and passes `GIT_OPTIONAL_LOCKS=0`, so viewing changes never alters the index or blocks Claude's git commands. Read [Git diff, comments & publish pipeline](architecture-tui.md#git-diff-comments--publish-pipeline-srcdiff) for details.

## Keys

<div class="filterable" data-label="Filter diff keys...">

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

</div>

They can be changed under [`[keys.diff]`](settings.md#keys).
