# Get started

## What you need

- **Claude Code** CLI — `claude` must be available in your PATH
- **Python 3** — passes events from Claude Code to Harald
- **Rust** 1.92+ — builds Harald when you install it

## Install it

::: code-group
```sh [Cargo install]
cargo install --git https://github.com/vss-island/harald
```

```sh [Build from source]
git clone https://github.com/vss-island/harald
cd harald
cargo install --path .
```
:::

This puts the program `harald` in the folder where Cargo installs programs, usually `~/.cargo/bin`. Run the same command again to update. Start it in the Git repository you want to work on:

```sh
cd ~/my-project
harald
```

> [!NOTE]
> In a folder without a Git repository, Harald opens the last project you used. Press `Ctrl+n` there, choose the folder and press `Enter`. That starts your first session, so go on with step 2 below.

## Your first session

::: steps
1. Press **Ctrl+t**, as for a new browser tab. Claude Code starts right away in the current project, the one marked `+ ^T` in the sidebar (`^` means Ctrl).
2. Type your first message. The session is named after it.
3. To start somewhere else, press **Ctrl+n** in the sidebar: search your recent projects or type a path, and press **Enter**. You can also run the session in a new git worktree there.
4. When a session needs attention and you are in the sidebar, it appears in the main area. Type your response directly.
5. Press **Ctrl+g** to return to the sidebar and check on other sessions, **Ctrl+t** to start another one, or **Option+Shift+]** (Alt+Shift+] on Linux) to move to the next one. On a Mac, [set up the Option key](keys.md#set-up-the-option-key-on-a-mac) first.
:::

> [!TIP]
> Quitting Harald with `Ctrl+q` in the sidebar doesn't end the sessions. Start it again and they are back in the list. See [All keys](keys.md) for the complete shortcut reference or [How it works](how-it-works.md) to peek under the hood.
