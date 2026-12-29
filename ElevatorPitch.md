# Cairn — Elevator Pitch

**Cairn is a fast, native Windows code editor written entirely in Rust, with an AI coding agent built in.**

It renders on the GPU through GPUI (the UI framework behind Zed), so it starts quickly and stays smooth. There is no Electron, no webview and no Node runtime. The editor, terminal, git client and AI agent are one small native program.

Cairn takes the best of three projects:

| From | What Cairn takes |
|---|---|
| **DevSync** (web IDE) | The full IDE: file explorer, tabs, split panes, terminal, git, search, command palette |
| **Beacon** (refactoring tool) | Code analysis and AI refactoring, planned as the agent's built-in brain |
| **Zed** | The speed and feel of a GPU-rendered native editor |

**The idea in one line:** a real editor you can live in, with an agent that works inside your project and asks before it touches anything.

---

## What is built today

Everything below works and was checked by running the real app. Four of the seven planned milestones are done.

### The editor
- Rope-backed text buffer with undo/redo, mouse and keyboard selection, clipboard, word movement and auto-indent.
- Syntax highlighting for Rust, Python, JavaScript, TypeScript, JSON and TOML.
- Find and replace in a file (case, whole-word and regex options), soft word wrap, horizontal scroll, configurable font, size and tab width. Big files are highlighted on a background thread so typing stays smooth.

### The workspace
- File explorer with new, rename and delete (delete goes to the Recycle Bin) and a right-click menu.
- Tabs you can drag to reorder or move between panes, and split panes in rows and columns with draggable dividers.
- Project-wide search and replace on a background thread, fuzzy "go to file" (Ctrl+P) and a command palette (Ctrl+Shift+P).
- Every shortcut is remappable in a TOML file.
- Safety: unsaved-change prompts, automatic reload of files changed on disk (with a conflict warning if you have unsaved edits), Save As, Open Folder.

### Terminal and git
- Docked terminal (ConPTY, PowerShell by default) with colors, scrollback, tabs, resizing, and mouse text selection with copy and paste.
- Source-control panel: stage, unstage, discard, commit, push, pull, branch switch and create, and a colored diff for each file. It uses your own `git`, so your credentials and hooks apply.

### The AI agent
- A Claude-powered chat panel (Ctrl+Shift+A) that streams its answers.
- It reads and searches your project on its own, but **asks before it writes a file or runs a command**. You see a diff or the exact command first.
- It cannot touch anything outside your project folder, you can stop it at any moment, and **"Undo Last Run" restores every file it changed**.
- Your API key lives in the environment or in Windows Credential Manager, never in your project.
- Conversations and undo checkpoints are saved per project, so they survive a restart.

### By the numbers
- 8 Rust crates in one workspace (`buffer`, `syntax`, `workspace`, `commands`, `terminal`, `git`, `agent`, `app`).
- 90 automated tests, clippy-clean, with CI configured for Windows.
- A packaged installer (`tools/package.ps1`): a 7 MB zip with a per-user install script, and an app icon.

### Honest status
- The agent has been run end to end against a scripted stand-in for the API, but **not yet against the live Anthropic API**. The first live run is the real test.
- Windows only for now.

---

## What is still to be built

| Milestone | What it adds | Why it matters |
|---|---|---|
| **M7 — Language servers** | Error squiggles, autocomplete, hover info and go-to-definition for any language that has a language server (rust-analyzer, pyright and others) | Turns Cairn from a good editor into one you can use for daily coding |
| **M5 — The Beacon engine** | Code analysis (complexity, anti-patterns), a searchable index of your codebase, "you seem stuck" detection, AI refactor suggestions shown as diffs, benchmarks and history | Gives the agent deep knowledge of your code instead of just file reads |
| **M6 — Live collaboration** | Several people editing the same file at once, with shared cursors and presence | Pair programming without leaving the editor |

M5 and M6 are large projects in their own right. M5 needs an index and embeddings, language-aware analysis and a safe benchmark runner. M6 changes how the editor stores text, so that edits merge instead of conflict.

### Smaller things on the list
- Multi-cursor editing.
- Split terminals (side by side).
- Proportional-font support (the editor assumes a monospace font).
- A code-signed installer (the current one is an unsigned zip with a script).

---

## In one sentence

**Cairn is already a working native editor with a terminal, git and a safe AI agent. Next comes language intelligence, then deep codebase understanding, then real-time collaboration.**
