# Settings

Harald reads `harald.toml` from the folder you start it in. Without that file, or if it isn't valid TOML, everything has its default.

```toml
[keys.sidebar]
quit = "Q"
move_down = ["j", "down", "ctrl+j"]

[keys.main_area]
return_to_sidebar = "ctrl+b"
```

## Providers

`default` under `[providers]` is the agent that new sessions use. `claude-code` is the only one so far.

## Keys

An action has one key or a list of them, and they replace its default keys. A key that Harald doesn't know is ignored, and if none is left, the action keeps its default keys.

> [!NOTE]
> Write modifiers in front, as in `ctrl+g`. Valid modifiers are `ctrl`, `shift`, and `alt`. Named keys are `enter`, `esc`, `tab`, `backspace`, `delete`, `space`, `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, and `pagedown`.

<div class="filterable" data-label="Filter key sections and actions...">

| Section | Actions |
| --- | --- |
| `[keys.sidebar]` | `quit`, `new_session`, `new_session_in`, `move_down`, `move_up`, `select_session`, `switch_to_main`, `dismiss`, `kill_session`, `view_diff`, `reply`, `set_aside`, `show_set_aside`, `force_quit` |
| `[keys.main_area]` | `return_to_sidebar`, `new_session`, `next_session`, `previous_session`, `reply`, `insert_comments`, `scroll_up`, `scroll_down` |
| `[keys.dialog]` | `close`, `next_field`, `submit` |
| `[keys.diff]` | `close`, `move_down`, `move_up`, `page_down`, `page_up`, `next_file`, `previous_file`, `first_line`, `last_line`, `switch_scope`, `refresh`, `comment`, `send_comments`, `publish` |

</div>
