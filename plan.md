# Cairn — Plan

A native Windows code editor written entirely in Rust, in the style of Zed. It combines DevSync's IDE and collaboration features with Beacon's AI refactoring and analysis engine.

- **Platform:** Windows desktop (MSVC toolchain, Rust 1.100.1)
- **Language:** 100% Rust. No webview, Node or Python at runtime.
- **Inspiration:** DevSync (`C:\Projects\DevSync`), Beacon (`C:\Beacon`), Zed

## 1. Goals

1. A fast, GPU-rendered editor with a Zed-like feel.
2. Everything DevSync does: file tree, tabs, terminal, git, search, command palette, checkpoints, AI agent with tools, live collaboration.
3. Everything Beacon does: idle detection, AST and complexity analysis, RAG over the codebase, AI refactor suggestions applied as diffs, benchmarks, history, and skills and architecture views.
4. Local-first. Data lives in SQLite on the user's machine, with no cloud database.

## 2. Feature map

| Area | Source | Cairn feature |
|---|---|---|
| Editing | Zed | Rope buffer, multi-cursor, tree-sitter highlighting |
| Workspace | DevSync | File tree, tabs, split panes, project search and replace |
| Terminal | DevSync | Integrated terminal (ConPTY) |
| Git | DevSync | Status, stage, commit, push, pull, branches, diff view |
| Commands | DevSync | Command palette, remappable keybindings |
| Checkpoints | DevSync | Snapshot and revert workspace state |
| AI agent | DevSync | Streaming chat with tools: read, write, list, search, run |
| Collaboration | DevSync | CRDT rooms, remote cursors and presence |
| Idle detection | Beacon | "You seem stuck" trigger that offers help |
| Code analysis | Beacon | AST parsing, complexity metrics, anti-pattern detection |
| RAG | Beacon | Function-level chunking and embeddings for codebase context |
| Refactor | Beacon | AI suggestion shown as a diff, with apply and reject |
| Benchmarks | Beacon | Before and after performance comparison for refactors |
| History and insights | Beacon | Refactor history, skills view, architecture view |
| Language support | Zed | LSP client (rust-analyzer, pyright, and others) |

## 3. Tech stack

| Concern | Choice | Notes |
|---|---|---|
| UI | GPUI | Zed's framework. Young and its API changes, so pin a version. |
| Text buffer | `ropey` | |
| Syntax and AST | `tree-sitter` | Shared by highlighting and Beacon analysis |
| Async runtime | `tokio` | |
| Terminal | `alacritty_terminal` and `portable-pty` | ConPTY on Windows |
| Git | `gix` (or `git2`) | |
| Collaboration | `yrs` and `tokio-tungstenite` | Rust port of Yjs |
| LSP | `lsp-types` and a custom client | |
| AI | `reqwest` with SSE streaming | Claude API |
| Storage | `rusqlite` | History, checkpoints, benchmarks, embeddings |
| Search | `ignore` and `grep-searcher` | ripgrep's engine |
| Config | `serde` and `toml` | Settings and keybindings |

**Fallback:** if GPUI is too unstable on Windows, switch the UI layer to `egui` or `iced`. The other crates stay the same, so keep the UI thin.

## 4. Architecture

A Cargo workspace of focused crates:

```
Cairn/
├── Cargo.toml          # workspace
├── crates/
│   ├── app/            # GPUI shell: windows, panels, layout, commands
│   ├── editor/         # editor view, cursors, selections, rendering
│   ├── buffer/         # rope text buffer, undo, tree-sitter integration
│   ├── workspace/      # project, file tree, tabs, search, settings
│   ├── terminal/       # PTY and terminal view
│   ├── git/            # repo operations and diffs
│   ├── lsp/            # language server client
│   ├── collab/         # yrs rooms, presence, networking
│   ├── agent/          # Claude client, tool executor, sessions, checkpoints
│   ├── analysis/       # Beacon engine: AST, metrics, RAG, refactor, benchmarks
│   └── store/          # SQLite schema and queries
└── plan.md
```

Dependency direction: `app` depends on everything. `editor` depends on `buffer`. `agent` depends on `analysis`, `workspace` and `store`. `analysis` depends on `buffer` and `store`. No crate depends on `app`.

## 5. Milestones

Each milestone ends in something runnable and verified.

### M1 — Window and editor (DONE)
- Workspace scaffold, GPUI window opens.
- Open a folder, show a file tree, open a file in an editor.
- Edit, undo and redo, save. Syntax highlighting for Rust, Python, JavaScript, TypeScript, JSON and TOML.
- Selection (keyboard, mouse drag, double and triple click), clipboard, word movement, virtualized line rendering, scroll follows the cursor.
- **Done when:** you can open this repo in Cairn, edit a file, and save it. Verified by driving the real window: typing, saving, click placement, drag select, double-click select, select-all, copy and paste.
- Known gaps: no horizontal scroll or soft wrap, no multi-cursor, reparses the whole file on every edit (not incremental), no find in file.

### M2 — Workspace features (DONE)
- Tabs (per pane, dirty marker, close button, Ctrl+Tab cycling, discard-confirmation on unsaved close).
- Up to 3 split panes; the same file open in two panes shares one buffer.
- Project search and replace (`workspace` crate): case, whole-word and regex toggles, results grouped by file, click to jump to the match, replace-all with a confirm step. Respects `.gitignore`, skips binaries and files over 2 MB.
- Command palette (Ctrl+Shift+P) and fuzzy go-to-file (Ctrl+P).
- Remappable keybindings (`commands` crate): defaults overlaid by `%APPDATA%\Cairn\keybindings.toml`. "Preferences: Open Keybindings" creates a template, and saving that file reloads the keymap.
- Verified by driving the real window: quick-open, tabs, split, hit-testing in the second pane, search, replace-all on disk, custom keybinding and unbinding, dirty-close guard, dirty marker clearing after undo.
- Gap-fill pass: project search and replace now run on a background thread (stale results are dropped); find-in-file (Ctrl+F, F3 / Shift+F3, case/word/regex, all matches highlighted); vertical splits (Ctrl+Alt+\) with up to 6 panes in a column/row grid; tabs reorder by drag-and-drop (also between panes) or Ctrl+Shift+PageUp/PageDown; the palette scrolls past 12 rows; status messages clear after 8 seconds; search results highlight the match.
- Second gap-fill pass: replace inside a file (Ctrl+H, one or all), draggable sidebar/column/row dividers, a virtualized project-search list (5000 matches), auto-indent, horizontal scroll, `settings.toml` (font, size, tab size), file create/rename/delete from the explorer (right-click menu, Recycle Bin), open folder, untitled files and Save As (native dialogs), reload of files changed on disk (with a conflict warning when you have unsaved edits), an unsaved-changes prompt on window close, BOM preserved on save.
- Known gaps: no word wrap, no multi-cursor, whole-file reparse per edit (highlighting is skipped above 2 MB), monospace fonts only, no installer or app icon.
- Verified by driving the real window afterwards: mouse-wheel horizontal scroll, the native Save As dialog, the quit prompt on window close, and dragging a row divider. `tools/ui-smoke.ps1` is written but has not been run end to end.

### M3 — Terminal and git (DONE)
- **Terminal** (`terminal` crate): ConPTY shell via `alacritty_terminal` (VT emulation, 256/true color, scrollback, alt screen, bracketed paste), a docked panel with tabs (Ctrl+` toggles, "Terminal: New/Kill Terminal"), draggable height, wheel scrollback, Ctrl+C reaches the shell, resize follows the panel, shells that exit close their tab. `terminal_shell` in `settings.toml` picks the program (default PowerShell).
- **Git** (`git` crate, wraps the `git` CLI so your credential helpers and hooks apply): source-control panel (Ctrl+Shift+G) with branch and ahead/behind, staged/changes/untracked lists, stage/unstage per file or all, commit, push, pull (fast-forward only), branch checkout and create, and a colored read-only diff tab per file. All git work runs off the UI thread.
- Verified by driving the real window: terminal commands and output, Ctrl+C, scrollback, exit; the git panel, a diff, stage + commit (checked with `git log`), branch create and the branch picker. Unit tests cover key encoding, a real ConPTY command round trip, and the whole git workflow against real temporary repositories.
- Known gaps: no text selection or copy in the terminal (paste works), no split terminals, no discard-changes action, no merge-conflict UI, pull is fast-forward only, push/pull can't prompt for credentials (they fail with git's message instead).

### M4 — AI agent (DONE, not yet run against the live API)
- **Agent panel** (Ctrl+Shift+A): streaming chat with Claude through the Messages API (`agent` crate, raw HTTP over `ureq`; there is no Rust SDK). Model defaults to `claude-opus-5-5`, effort `high`, both set in `settings.toml`. Server-side refusal fallbacks and automatic prompt caching are on; thinking blocks are kept and replayed unchanged.
- **Tools:** `list_files`, `read_file`, `search` (run freely, except that files which look like they hold secrets - `.env`, private keys, credential stores - need approval even to read, and `search` leaves them out; `read_file` streams, so any range of a file over 1 MB can be read), `write_file`, `edit_file` and `run_command` (each waits for your approval, with a diff or command preview). Everything is confined to the project folder (no `..`, no absolute escapes, no writes inside `.git`). Commands time out (default 60 s, max 300 s) and are killed on stop.
- **Control:** Stop at any time (kills a running command), reject any action, "Approve edits this session", a 30-step cap per message, and tool input is validated before it runs (eager input streaming means the API doesn't).
- **Undo:** each run records the original content of every file the agent wrote or edited; "Agent: Undo Last Run's File Changes" restores them (and removes files it created). Open files reload automatically.
- **API key:** the `ANTHROPIC_API_KEY` environment variable, or "Agent: Set API Key..." which stores it in Windows Credential Manager. It is never written into the project.
- Verified: 22 unit tests (stream parsing with thinking and split tool JSON, invalid tool JSON, request shape, HTTP errors, cancel, sandbox escapes, every tool, command timeout and cancel, checkpoints) plus a local mock of the API server. Then drove the real window against a scripted mock server: streaming text, an auto-run read, an approval card with a diff for an edit, an approval for a command, the tool-result round trips (request history alternates correctly), the final answer, and Undo restoring the file.
- **Not verified:** a call to the real Anthropic API. The request shape follows the current API reference, but the first live run is the real test.
- Known gaps: checkpoints live in memory (lost on restart) and cover write/edit only, not what a command changed; no conversation history between sessions; chat text is plain (code fences get a block, no full Markdown); no image or file attachments; single conversation at a time.

### Limitations pass (after M4)
Fixed: terminal text selection and copy (mouse drag, Ctrl+Shift+C, or Ctrl+C while text is selected; right-click copies or pastes); soft word wrap (Alt+Shift+W or `word_wrap` in settings; arrows move by visual row, clicks and find land correctly); big files are highlighted on a background thread; agent conversations and undo checkpoints are saved per project (`%APPDATA%\Cairngent`) and restored on start; git "discard changes" with a confirm step; an app icon (embedded in the exe and shown in the title bar) and `tools/package.ps1`, which builds a 7 MB zip with a per-user installer.
Verified by driving the real window (word wrap, terminal copy to the clipboard, git discard, restart persistence of an agent chat) and by unit tests (wrap map, selection, checkpoint store, discard against real repos). The packaged zip was installed, launched and uninstalled from a temporary folder.
Not fixed (needs a deeper change): multi-cursor editing (the buffer holds one selection), proportional fonts (hit-testing assumes a fixed character width), side-by-side split terminals, code signing.

### M5 — Beacon engine
- Tree-sitter AST analysis and complexity metrics.
- Function-level chunking, embeddings and retrieval (RAG).
- Idle detection and refactor suggestions shown as an inline diff.
- Benchmark runner, plus history, skills and architecture views stored in SQLite.

### M6 — Collaboration
- `yrs` documents synced over WebSocket rooms.
- Presence and remote cursors.
- Auth (JWT or a shared room token).

### M7 — Language servers
- LSP client: diagnostics, completion, hover, go-to-definition.

## 6. Risks

| Risk | Mitigation |
|---|---|
| GPUI instability or thin Windows docs | Pin a version, keep the UI layer thin, keep the egui/iced fallback open |
| Building an editor widget is hard | Use `ropey` and `tree-sitter`, and keep M1 small |
| Terminal rendering on Windows | Use `alacritty_terminal` and `portable-pty`, which already handle ConPTY |
| Collaboration correctness | Use `yrs` instead of a custom CRDT |
| AI agent safety | Confine tools to the workspace root, require approval for writes and commands, never log secrets |
| Scope creep | Ship milestones in order, and cut M6 and M7 before cutting quality in M1 to M5 |

## 7. Conventions

- Rust 2021 or later, `cargo fmt` and `cargo clippy` clean.
- Unit tests per crate. Integration tests for the agent tool sandbox and the buffer.
- API keys come from environment variables or the OS credential store, never from committed files.
- Don't copy secrets or credentials from DevSync or Beacon (for example the Firebase service-account JSON).

## 8. Open questions

- ~~Final product name~~ Decided: **Cairn** (renamed from the working name "Sharedboard").
- Collaboration server: self-hosted relay or peer-to-peer.
- Which AI providers beyond Claude (DevSync also supports OpenAI).
- Whether Beacon's benchmarks stay Python-oriented or become language-agnostic.

## 9. Next step

Start M1: create the Cargo workspace, add `buffer`, `editor` and `app` crates, and get a GPUI window rendering a file from disk.
