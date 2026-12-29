//! Terminal dock and source-control panel logic.
//! (A child module of `app`, so it can use that module's private items.)

use std::sync::Arc;

use buffer::Buffer;
use gpui::{Context, KeyDownEvent, Window};
use syntax::Span;
use terminal::{encode_key, SpawnOptions, Terminal};

use super::*;

/// Height of the terminal tab strip.
pub const TERM_TAB_H: f32 = 26.0;

pub struct TermTab {
    pub term: Terminal,
    pub number: usize,
}

impl TermTab {
    pub fn label(&self) -> String {
        let t = self.term.title();
        if t.trim().is_empty() {
            format!("Terminal {}", self.number)
        } else {
            t
        }
    }
}

pub struct GitState {
    pub repo: Option<git::Repo>,
    pub status: Option<git::Status>,
    pub message: Buffer,
    /// Result of the last operation (or why there is no status).
    pub info: String,
    pub busy: bool,
    pub refreshing: bool,
}

impl GitState {
    pub fn new() -> GitState {
        GitState {
            repo: None,
            status: None,
            message: Buffer::new(),
            info: String::new(),
            busy: false,
            refreshing: false,
        }
    }
}

/// Per-line spans that color a unified diff.
pub fn diff_spans(text: &str) -> Vec<Vec<Span>> {
    let kind = |name: &str| syntax::NAMES.iter().position(|n| *n == name).unwrap_or(0);
    let (add, del, hunk, meta) = (
        kind("string"),
        kind("tag"),
        kind("keyword"),
        kind("comment"),
    );
    text.split('\n')
        .map(|line| {
            let n = line.chars().count();
            let k = if line.starts_with("+++") || line.starts_with("---") {
                Some(meta)
            } else if line.starts_with('+') {
                Some(add)
            } else if line.starts_with('-') {
                Some(del)
            } else if line.starts_with("@@") {
                Some(hunk)
            } else if line.starts_with("diff ")
                || line.starts_with("index ")
                || line.starts_with("new file")
                || line.starts_with("deleted file")
                || line.starts_with("rename ")
                || line.starts_with("similarity ")
            {
                Some(meta)
            } else {
                None
            };
            match k {
                Some(kind) if n > 0 => vec![Span { cols: 0..n, kind }],
                _ => Vec::new(),
            }
        })
        .collect()
}

impl Cairn {
    // ---- terminal ---------------------------------------------------------------

    pub fn on_terminal_wakeup(&mut self, cx: &mut Context<Self>) {
        let before = self.terminals.len();
        self.terminals.retain(|t| !t.term.exited());
        if self.terminals.len() != before {
            self.term_active = self.term_active.min(self.terminals.len().saturating_sub(1));
            if self.terminals.is_empty() {
                self.term_visible = false;
                if self.focus_target == Focus::Terminal {
                    self.focus_target = Focus::Editor;
                }
            }
        }
        cx.notify();
    }

    /// Columns and rows that fit the dock.
    fn terminal_grid(&self) -> (usize, usize) {
        let cols = ((self.layout.total_w - 12.0) / self.char_w)
            .floor()
            .max(20.0) as usize;
        let line_h = self.settings.line_height();
        let rows = ((self.term_h - TERM_TAB_H - 4.0) / line_h).floor().max(3.0) as usize;
        (cols, rows)
    }

    pub fn new_terminal(&mut self) {
        let (cols, rows) = self.terminal_grid();
        let tx = self.term_wake.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = tx.try_send(());
        });
        let opts = SpawnOptions {
            shell: self.settings.terminal_shell.clone(),
            args: Vec::new(),
            cwd: self.root.clone(),
            cols,
            rows,
            cell_width: self.char_w as u16,
            cell_height: self.settings.line_height() as u16,
        };
        match Terminal::spawn(opts, wake) {
            Ok(term) => {
                self.term_counter += 1;
                self.terminals.push(TermTab {
                    term,
                    number: self.term_counter,
                });
                self.term_active = self.terminals.len() - 1;
                self.term_visible = true;
                self.focus_target = Focus::Terminal;
            }
            Err(e) => self.say(format!("Can't start the terminal: {e}")),
        }
    }

    pub fn toggle_terminal(&mut self) {
        if self.terminals.is_empty() {
            self.new_terminal();
        } else if !self.term_visible {
            self.term_visible = true;
            self.focus_target = Focus::Terminal;
        } else if self.focus_target == Focus::Terminal {
            self.term_visible = false;
            self.focus_target = Focus::Editor;
        } else {
            self.focus_target = Focus::Terminal;
        }
    }

    pub fn close_terminal(&mut self, index: usize) {
        if index >= self.terminals.len() {
            return;
        }
        self.terminals.remove(index);
        self.term_active = self.term_active.min(self.terminals.len().saturating_sub(1));
        if self.terminals.is_empty() {
            self.term_visible = false;
            if self.focus_target == Focus::Terminal {
                self.focus_target = Focus::Editor;
            }
        }
    }

    /// Resize every terminal to the dock (called from render).
    pub fn sync_terminal_size(&mut self) {
        if !self.term_visible {
            return;
        }
        let (cols, rows) = self.terminal_grid();
        let (cw, ch) = (self.char_w as u16, self.settings.line_height() as u16);
        for t in &mut self.terminals {
            t.term.resize(cols, rows, cw, ch);
        }
    }

    /// Screen cell under a window position (clamped to the grid).
    fn term_cell_at(&self, x: f32, y: f32) -> (usize, usize) {
        let line_h = self.settings.line_height();
        let top = self.layout.viewport_h - STATUS_H - self.term_h + TERM_TAB_H + 2.0;
        let (cols, rows) = self
            .terminals
            .get(self.term_active)
            .map_or((1, 1), |t| t.term.size());
        let col = ((x - 6.0) / self.char_w).floor().max(0.0) as usize;
        let row = ((y - top) / line_h).floor().max(0.0) as usize;
        (
            row.min(rows.saturating_sub(1)),
            col.min(cols.saturating_sub(1)),
        )
    }

    pub fn term_mouse_down(&mut self, x: f32, y: f32) {
        let cell = self.term_cell_at(x, y);
        self.term_sel = Some(terminal::Selection {
            start: cell,
            end: cell,
        });
    }

    pub fn term_mouse_drag(&mut self, x: f32, y: f32) {
        let cell = self.term_cell_at(x, y);
        if let Some(sel) = self.term_sel.as_mut() {
            sel.end = cell;
        }
    }

    /// A click without a drag is not a selection.
    pub fn term_mouse_up(&mut self) {
        if self.term_sel.is_some_and(|s| s.start == s.end) {
            self.term_sel = None;
        }
    }

    /// Copy the selection to the clipboard. Returns false if nothing was selected.
    pub fn term_copy(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(sel) = self.term_sel else {
            return false;
        };
        let Some(t) = self.terminals.get(self.term_active) else {
            return false;
        };
        let text = t.term.selected_text(sel);
        if text.is_empty() {
            return false;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.say("Copied");
        true
    }

    /// Right click: copy the selection if there is one, otherwise paste.
    pub fn term_right_click(&mut self, cx: &mut Context<Self>) {
        if self.term_copy(cx) {
            self.term_sel = None;
        } else if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            if let Some(t) = self.terminals.get(self.term_active) {
                t.term.paste(&text);
            }
        }
    }

    /// Handle a key while the terminal has focus. Always consumes the key.
    pub fn terminal_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let chord = Chord::new(ctrl, k.modifiers.shift, k.modifiers.alt, &k.key);

        // App-level shortcuts that still work inside the terminal.
        if let Some(cmd) = self.keymap.lookup(&chord) {
            if matches!(
                cmd,
                Command::ToggleTerminal
                    | Command::NewTerminal
                    | Command::CloseTerminal
                    | Command::CommandPalette
                    | Command::QuickOpen
                    | Command::ShowSearch
                    | Command::ShowGit
                    | Command::ShowExplorer
                    | Command::ToggleSidebar
                    | Command::FocusNextPane
                    | Command::OpenFolder
            ) {
                return self.run_command(cmd, window, cx);
            }
        }
        // Copy: Ctrl+Shift+C, or Ctrl+C while text is selected (otherwise Ctrl+C interrupts).
        if ctrl && k.key == "c" && (k.modifiers.shift || self.term_sel.is_some()) {
            if self.term_copy(cx) {
                self.term_sel = None;
            }
            return;
        }
        // Paste: Ctrl+V and Ctrl+Shift+V.
        if ctrl && k.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                if let Some(t) = self.terminals.get(self.term_active) {
                    t.term.paste(&text);
                }
            }
            return;
        }
        if let Some(t) = self.terminals.get(self.term_active) {
            let bytes = encode_key(
                &k.key,
                k.key_char.as_deref(),
                ctrl,
                k.modifiers.alt,
                k.modifiers.shift,
                t.term.app_cursor(),
            );
            if let Some(b) = bytes {
                self.term_sel = None;
                // Typing snaps the view back to the prompt.
                t.term.scroll_to_bottom();
                t.term.write(b);
            }
        }
    }

    // ---- git ----------------------------------------------------------------------

    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git.refreshing {
            return;
        }
        self.git.refreshing = true;
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let repo = git::Repo::discover(&root);
            let status = repo.as_ref().map(|r| r.status());
            (repo, status)
        });
        cx.spawn(async move |this, cx| {
            let (repo, status) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.git.refreshing = false;
                this.git.repo = repo;
                match status {
                    Some(Ok(s)) => this.git.status = Some(s),
                    Some(Err(e)) => {
                        this.git.status = None;
                        this.git.info = e;
                    }
                    None => {
                        this.git.status = None;
                        this.git.info = "This folder is not a git repository".into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Run a git operation off the UI thread, then refresh the status.
    pub fn git_op(
        &mut self,
        label: &'static str,
        clear_message: bool,
        cx: &mut Context<Self>,
        f: impl FnOnce(git::Repo) -> Result<String, String> + Send + 'static,
    ) {
        let Some(repo) = self.git.repo.clone() else {
            self.say("This folder is not a git repository");
            return;
        };
        if self.git.busy {
            self.say("A git operation is already running");
            return;
        }
        self.git.busy = true;
        self.git.info = format!("{label}…");
        let task = cx.background_executor().spawn(async move { f(repo) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.git.busy = false;
                match result {
                    Ok(msg) => {
                        this.git.info = if msg.is_empty() {
                            format!("{label}: done")
                        } else {
                            msg
                        };
                        if clear_message {
                            this.git.message = Buffer::new();
                        }
                    }
                    Err(e) => this.git.info = format!("{label} failed: {e}"),
                }
                this.say(this.git.info.lines().next().unwrap_or("").to_string());
                this.refresh_git(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_stage(&mut self, path: String, cx: &mut Context<Self>) {
        self.git_op("Stage", false, cx, move |r| {
            r.stage(&[path]).map(|_| String::new())
        });
    }

    pub fn git_unstage(&mut self, path: String, cx: &mut Context<Self>) {
        self.git_op("Unstage", false, cx, move |r| {
            r.unstage(&[path]).map(|_| String::new())
        });
    }

    pub fn git_commit(&mut self, cx: &mut Context<Self>) {
        let msg = self.git.message.line(0);
        if msg.trim().is_empty() {
            self.say("Enter a commit message first");
            return;
        }
        if self
            .git
            .status
            .as_ref()
            .is_some_and(|s| s.staged.is_empty())
        {
            self.say("Nothing is staged — stage changes first");
            return;
        }
        self.git_op("Commit", true, cx, move |r| {
            r.commit(&msg).map(|s| format!("Committed {s}"))
        });
    }

    pub fn git_checkout(&mut self, branch: String, cx: &mut Context<Self>) {
        self.git_op("Checkout", false, cx, move |r| {
            r.checkout(&branch).map(|_| format!("Switched to {branch}"))
        });
    }

    pub fn git_create_branch(&mut self, name: String, cx: &mut Context<Self>) {
        self.git_op("Create branch", false, cx, move |r| {
            r.create_branch(&name)
                .map(|_| format!("Created and switched to {name}"))
        });
    }

    /// List branches in the background, then open the branch picker.
    pub fn open_branch_palette(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git.repo.clone() else {
            self.say("This folder is not a git repository");
            return;
        };
        let task = cx
            .background_executor()
            .spawn(async move { repo.branches() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((branches, current)) => {
                        this.open_palette_with(PaletteKind::Branches, branches, &current);
                    }
                    Err(e) => this.say(format!("Can't list branches: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show a unified diff of one file in a read-only tab.
    pub fn open_diff(
        &mut self,
        path: String,
        staged: bool,
        untracked: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo.clone() else {
            return;
        };
        let label = format!(
            "{path} ({})",
            if staged {
                "staged"
            } else if untracked {
                "new"
            } else {
                "diff"
            }
        );
        let task = {
            let path = path.clone();
            cx.background_executor()
                .spawn(async move { repo.diff(&path, staged, untracked) })
        };
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(text) => {
                        this.show_virtual(label, &text);
                    }
                    Err(e) => this.say(format!("Can't diff {path}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show read-only text (a diff) in a tab in the focused pane, reusing a tab with the same label.
    pub fn show_virtual(&mut self, label: String, text: &str) -> usize {
        let spans = diff_spans(text);
        let existing = self.docs.iter().position(|d| {
            d.as_ref()
                .is_some_and(|d| d.label.as_deref() == Some(label.as_str()))
        });
        let id = match existing {
            Some(id) => {
                let doc = self.doc_mut(id).expect("doc exists");
                doc.buffer = Buffer::from_text(text);
                doc.buffer.set_readonly(true);
                doc.spans = spans;
                id
            }
            None => {
                let mut doc = Doc::new(None, text, false, 0);
                doc.label = Some(label);
                doc.fixed_spans = true;
                doc.buffer.set_readonly(true);
                doc.spans = spans;
                self.add_doc(doc)
            }
        };
        let pane = &mut self.panes[self.focused_pane];
        match pane.tabs.iter().position(|&t| t == id) {
            Some(i) => pane.active = i,
            None => {
                pane.tabs.push(id);
                pane.active = pane.tabs.len() - 1;
            }
        }
        self.focus_target = Focus::Editor;
        id
    }

    /// Open the branch (or other list) picker with `items`.
    pub(super) fn open_palette_with(
        &mut self,
        kind: PaletteKind,
        items: Vec<String>,
        current: &str,
    ) {
        self.palette = Some(Palette {
            kind,
            input: Buffer::new(),
            title: current.to_string(),
            prompt: None,
            selected: 0,
            top: 0,
            files: items,
            entries: Vec::new(),
        });
        self.focus_target = Focus::Palette;
        self.refilter_palette();
    }
}
