<p align="center">
  <img src="docs/logo.png" alt="Cairn logo" width="96">
</p>

<h1 align="center">Cairn</h1>

<p align="center">
  A fast, native Windows code editor written entirely in Rust,<br>
  with an AI coding agent that works in your project and <b>asks before it changes anything</b>.
</p>

<p align="center">
  <a href="https://github.com/AnikethMungara/Cairn/actions/workflows/ci.yml"><img src="https://github.com/AnikethMungara/Cairn/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/platform-Windows-blue" alt="Windows">
  <img src="https://img.shields.io/badge/built%20with-Rust-orange" alt="Rust">
  <img src="https://img.shields.io/badge/status-early-lightgrey" alt="Early stage">
</p>

Cairn is GPU-rendered through [GPUI](https://gpui.rs) (the UI framework behind Zed). There is no Electron, no webview and no Node runtime: the editor, terminal, git client and agent are one small native program (a 7 MB download).

<p align="center">
  <img src="docs/agent.png" alt="The agent panel: it read a file, asked permission to edit it and to run a command, and the change was undone" width="48%">
  <img src="docs/git.png" alt="The source-control panel" width="48%">
</p>

## Features

**Editor**
- Rope-backed buffer with grouped undo (a typed word is one step), mouse and keyboard selection, multi-line clipboard, auto-indent and soft word wrap. The cursor moves and deletes by whole characters, so emoji and accented letters are never split, and up/down remember your column.
- Syntax highlighting for Rust, Python, JavaScript, TypeScript, JSON and TOML (large files are highlighted on a background thread).
- Find and replace in a file, with case, whole-word and regex options.

**Workspace**
- File explorer with new, rename and delete (to the Recycle Bin).
- Tabs you can drag between panes, and split panes in rows and columns with draggable dividers.
- Fuzzy go-to-file, a command palette, and project-wide search and replace that runs off the UI thread.
- Files changed on disk are reloaded, or flagged if you have unsaved edits.

**Terminal and git**
- A docked terminal (ConPTY, PowerShell by default) with colors, scrollback, tabs, and mouse selection with copy.
- A source-control panel: stage, unstage, discard, commit, push, pull, branches, and a colored diff per file. It runs your own `git`, so your credentials and hooks apply.

**AI agent**
- A Claude-powered chat panel that streams its replies.
- It reads and searches your project freely. **Writing a file or running a command waits for your approval**, with a diff or the exact command shown first. Files that look like they hold secrets (`.env`, private keys, credential files) need approval even to be read, because their contents would go to the API.
- It can't touch anything outside the project folder. Stop it at any time.
- **Undo Last Run** restores every file the agent changed. Conversations and undo checkpoints are saved per project.

## Install

Download or build `Cairn-<version>-win64.zip` (see [Build from source](#build-from-source)), unzip it, and run:

```powershell
powershell -ExecutionPolicy Bypass -File install.ps1
```

This installs for the current user (no administrator rights) and adds a Start Menu shortcut. `uninstall.ps1` removes it. The zip is not code-signed, so Windows SmartScreen may warn the first time.

## Build from source

You need Rust (stable, MSVC toolchain) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/AnikethMungara/Cairn.git
cd Cairn
cargo run --release -p app -- <folder or file>   # run it
powershell -File tools\package.ps1               # build the installer zip into dist\
```

With no argument Cairn opens the current directory. Passing a file opens it inside its parent folder.

## Use the agent

1. Get an Anthropic API key.
2. Either set the `ANTHROPIC_API_KEY` environment variable, or run **Agent: Set API Key...** from the command palette. That stores the key in Windows Credential Manager. It is never written into your project.
3. Press **Ctrl+Shift+A** and describe what you want.

The model defaults to `claude-opus-5-5`; change it, and the effort level, in `settings.toml`.

## Keyboard shortcuts

Everything is in the command palette (**Ctrl+Shift+P**), which also shows each command's shortcut.

| | |
|---|---|
| Go to file / command palette | `Ctrl+P` / `Ctrl+Shift+P` |
| Save / Save As / New file | `Ctrl+S` / `Ctrl+Shift+S` / `Ctrl+N` |
| Find / Replace in file | `Ctrl+F` / `Ctrl+H` |
| Find in project | `Ctrl+Shift+F` |
| Close tab / next tab | `Ctrl+W` / `Ctrl+Tab` |
| Split right / split down | `Ctrl+\` / `Ctrl+Alt+\` |
| Toggle sidebar / explorer | `Ctrl+B` / `Ctrl+Shift+E` |
| Terminal | `` Ctrl+` `` |
| Source control | `Ctrl+Shift+G` |
| Agent | `Ctrl+Shift+A` |
| Word wrap | `Alt+Shift+W` |
| Rename in explorer | `F2` |

## Configuration

Both files live in `%APPDATA%\Cairn`. Run **Preferences: Open Settings** or **Preferences: Open Keybindings** to create them from a commented template; saving a file applies it immediately.

`settings.toml`

```toml
font_size = 14
font_family = "Consolas"   # the editor assumes a monospace font
tab_size = 4
insert_spaces = true
word_wrap = false
# terminal_shell = "pwsh.exe"
# agent_model = "claude-opus-5-5"
# agent_effort = "high"     # low, medium, high, xhigh or max
```

`keybindings.toml`

```toml
[keybindings]
"ctrl-k" = "command_palette"
"ctrl-p" = "none"          # unbind
```

## How it's built

A Cargo workspace of small crates:

| Crate | What it does |
|---|---|
| `buffer` | Text buffer: rope, cursor, selection, undo/redo, auto-indent |
| `syntax` | tree-sitter highlighting |
| `workspace` | File listing, fuzzy matching, project and in-file search and replace |
| `commands` | Commands, keymap, settings |
| `terminal` | ConPTY shell and VT emulator (`alacritty_terminal`) |
| `git` | Git operations through the `git` command line |
| `agent` | Claude API client, agent tools, checkpoints, key storage |
| `app` | The GPUI application |

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets
```

## Status

Cairn is early-stage but usable day to day. The agent has been tested end to end against a scripted stand-in for the API; its first runs against the live API are still to come.

**Planned:** language servers (completion, diagnostics, go-to-definition), a code-analysis and refactoring engine, and live collaboration. See [plan.md](plan.md) for the roadmap and [ElevatorPitch.md](ElevatorPitch.md) for the short version.

**Known limitations:** no multi-cursor editing, no side-by-side split terminals, and the editor assumes a monospace font. Syntax highlighting reparses the whole file on each edit (skipped above 2 MB). Windows only.

## License

MIT (see `Cargo.toml`).
