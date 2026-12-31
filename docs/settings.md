# Settings

Herald reads `herald.toml` from the folder you start it in. Without that file, or if it isn't valid TOML, everything has its default.

```toml
[sessions]
backend = "native"          # or "tmux", the default

[keys.sidebar]
quit = "Q"
move_down = ["j", "down", "ctrl+j"]

[keys.main_area]
return_to_sidebar = "ctrl+b"
```

## Sessions

`backend` decides what runs new sessions, `tmux` or [`native`](native.md). The environment variable `HERALD_BACKEND` wins over it.

## Providers

`default` under `[providers]` is the agent that new sessions use. `claude-code` is the only one so far.

## Keys

An action has one key or a list of them, and they replace its default keys. A key that Herald doesn't know is ignored, and if none is left, the action keeps its default keys.

Write modifiers in front, as in `ctrl+g`. There are `ctrl`, `shift` and `alt`. Keys with names are `enter`, `esc`, `tab`, `backspace`, `delete`, `space`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup` and `pagedown`.

| Section | Actions |
| --- | --- |
| `[keys.sidebar]` | `quit`, `new_session`, `new_session_in`, `move_down`, `move_up`, `select_session`, `switch_to_main`, `dismiss`, `kill_session`, `view_diff`, `force_quit` |
| `[keys.main_area]` | `return_to_sidebar`, `new_session`, `next_session`, `previous_session`, `insert_comments`, `scroll_up`, `scroll_down` |
| `[keys.dialog]` | `close`, `next_field`, `submit` |
| `[keys.diff]` | `close`, `move_down`, `move_up`, `page_down`, `page_up`, `next_file`, `previous_file`, `first_line`, `last_line`, `switch_scope`, `refresh`, `comment`, `send_comments`, `publish` |

`next_session` and `previous_session` also work in the sidebar.

### Give Ctrl+T back to Claude Code

Claude Code uses `Ctrl+t` to show or hide its task list, but Herald takes it to start a session. To change that, leave Herald only `Ctrl+\`:

```toml
[keys.main_area]
new_session = "ctrl+\\"
```
