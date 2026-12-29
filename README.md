# Cairn

A native Windows code editor written entirely in Rust, built on [GPUI](https://gpui.rs) (the UI framework behind Zed). Early-stage: the editor, workspace, search, integrated terminal, git panel and AI agent work; collaboration and language servers are planned (see [plan.md](plan.md)).

## Build and run

Requires Rust (stable, MSVC toolchain) and the Visual Studio C++ build tools.

```
cargo run --release -p app -- <folder or file>
```

With no argument it opens the current directory. Passing a file opens it inside its parent folder.

## What works today

- **Editor:** rope-backed buffer, undo/redo, selection (keyboard, mouse, double/triple click), clipboard, word movement, auto-indent, soft word wrap (Alt+Shift+W), horizontal scroll, tree-sitter highlighting (Rust, Python, JavaScript, TypeScript, JSON, TOML).
- **Workspace:** file explorer with new/rename/delete (to the Recycle Bin) and a right-click menu, tabs (drag to reorder or move between panes), split panes in rows and columns with draggable dividers, open folder, new untitled file, Save As.
- **Search:** fuzzy go-to-file (Ctrl+P), command palette (Ctrl+Shift+P), find in file with replace (Ctrl+F / Ctrl+H), project-wide search and replace on a background thread.
- **Terminal and git:** a docked ConPTY terminal with tabs, mouse text selection and copy (Ctrl+`), and a source-control panel (Ctrl+Shift+G) with stage/unstage, discard, commit, push, pull, branches and diffs.
- **AI agent (Ctrl+Shift+A):** a Claude coding agent that reads and searches the project freely and asks before it writes files or runs commands, with Stop and an undo for its file changes. Conversations and undo checkpoints are saved per project and survive a restart. Needs an Anthropic API key (`ANTHROPIC_API_KEY`, or "Agent: Set API Key...", which uses Windows Credential Manager).
- **Safety:** unsaved-change prompts when closing a tab or the window, files changed on disk are reloaded (or flagged if you have unsaved edits), BOM preserved on save.

## Keybindings

Defaults are listed in the command palette. Override them in `%APPDATA%\Cairn\keybindings.toml` (run "Preferences: Open Keybindings" to create a commented template; saving the file reloads it):

```toml
[keybindings]
"ctrl-k" = "command_palette"
"ctrl-p" = "none"          # unbind
```

## Settings

(Cairn was called Sharedboard at first; settings in `%APPDATA%\Sharedboard` are copied to `%APPDATA%\Cairn` the first time you run it.)

`%APPDATA%\Cairn\settings.toml` ("Preferences: Open Settings"):

```toml
font_size = 14
font_family = "Consolas"   # the editor assumes a monospace font
tab_size = 4
insert_spaces = true
```

## Layout

| Crate | Role |
|---|---|
| `crates/buffer` | text buffer: rope, cursor, selection, undo/redo, auto-indent |
| `crates/syntax` | tree-sitter highlighting |
| `crates/workspace` | file listing, fuzzy matching, project and in-file search/replace |
| `crates/commands` | commands, keymap, settings |
| `crates/terminal` | ConPTY shell + VT emulator (`alacritty_terminal`) |
| `crates/git` | git operations through the `git` CLI |
| `crates/agent` | Claude API client, agent tools, checkpoints, key storage |
| `crates/app` | the GPUI application |

## Install

`tools\package.ps1` builds a release and writes `dist\Cairn-<version>-win64.zip` (about 7 MB, no Visual C++ redistributable needed). Unzip it and run `install.ps1` to install for the current user (Start Menu shortcut included, no administrator rights), or `uninstall.ps1` to remove it.

## Testing

```
cargo test --workspace
cargo clippy --workspace --all-targets
```

`tools/ui-smoke.ps1` drives the real window (keystrokes and file checks) on an unlocked Windows desktop.

## Known limitations

No multi-cursor editing, no split terminals, and the editor assumes a monospace font. Syntax highlighting reparses the whole file on each edit (done on a background thread for big files, and skipped above 2 MB). Up and down arrows move by visual row with word wrap on, but Home/End stay on the logical line.
