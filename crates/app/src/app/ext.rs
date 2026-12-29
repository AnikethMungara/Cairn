//! File operations, prompts, disk watching, replace-in-file, settings and layout.
//! (A child module of `app`, so it can use that module's private items.)

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use buffer::Buffer;
use gpui::{Context, MouseMoveEvent, Window};
use syntax::Lang;

use super::*;

pub fn mtime_of(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

/// Flatten results into header/item rows for the virtualized list.
pub fn build_rows(results: &[Match]) -> Vec<ResRow> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < results.len() {
        let n = results[i..]
            .iter()
            .take_while(|m| m.path == results[i].path)
            .count();
        rows.push(ResRow::Header {
            path: results[i].path.clone(),
            count: n,
        });
        rows.extend((i..i + n).map(ResRow::Item));
        i += n;
    }
    rows
}

/// A name typed into a prompt: one or more normal path components.
fn validate_rel(name: &str, single: bool) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name".into());
    }
    let p = Path::new(name);
    let comps: Vec<_> = p.components().collect();
    if comps
        .iter()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err("Use a relative name without '..' or drive letters".into());
    }
    if single && comps.len() != 1 {
        return Err("A new name can't contain path separators".into());
    }
    Ok(p.to_path_buf())
}

impl Cairn {
    // ---- documents ------------------------------------------------------------

    pub(super) fn add_doc(&mut self, doc: Doc) -> usize {
        match self.docs.iter().position(|d| d.is_none()) {
            Some(slot) => {
                self.docs[slot] = Some(doc);
                slot
            }
            None => {
                self.docs.push(Some(doc));
                self.docs.len() - 1
            }
        }
    }

    pub fn new_untitled(&mut self, window: &mut Window) {
        self.untitled_counter += 1;
        let doc = Doc::new(None, "", false, self.untitled_counter);
        let id = self.add_doc(doc);
        let pane = &mut self.panes[self.focused_pane];
        pane.tabs.push(id);
        pane.active = pane.tabs.len() - 1;
        self.focus_target = Focus::Editor;
        self.update_title(window);
    }

    pub(super) fn save_as(&mut self, id: usize, cx: &mut Context<Self>) {
        let dir = self
            .doc(id)
            .and_then(|d| d.path.as_ref())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.root.clone());
        let name = self.doc(id).map(|d| d.title());
        let rx = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.finish_save_as(id, path);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_save_as(&mut self, id: usize, path: PathBuf) {
        if self.find_doc(&path).is_some_and(|other| other != id) {
            self.say(format!("{} is already open in another tab", path.display()));
            return;
        }
        let Some(doc) = self.doc_mut(id) else { return };
        let mut data = String::new();
        if doc.bom {
            data.push('\u{feff}');
        }
        data.push_str(&doc.buffer.text());
        match fs::write(&path, data) {
            Ok(()) => {
                doc.path = Some(path.clone());
                doc.lang = Lang::from_path(&path);
                doc.untitled = 0;
                doc.mtime = mtime_of(&path);
                doc.conflict = false;
                doc.overwrite_ok = false;
                doc.buffer.mark_saved();
                doc.rehighlight();
                self.say(format!("Saved {}", path.display()));
            }
            Err(e) => self.say(format!("Save failed: {e}")),
        }
    }

    pub fn reload_from_disk(&mut self, id: usize) {
        let Some(path) = self.doc(id).and_then(|d| d.path.clone()) else {
            self.say("Nothing to reload (untitled file)");
            return;
        };
        if self.reload_doc(id, &path) {
            let t = self.doc(id).map(|d| d.title()).unwrap_or_default();
            self.say(format!("Reloaded {t} from disk"));
        }
    }

    fn reload_doc(&mut self, id: usize, path: &Path) -> bool {
        let Ok(bytes) = fs::read(path) else {
            self.say(format!("Can't read {}", path.display()));
            return false;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            self.say(format!("{} is not UTF-8 text", path.display()));
            return false;
        };
        let bom = text.starts_with('\u{feff}');
        let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mtime = mtime_of(path);
        let Some(doc) = self.doc_mut(id) else {
            return false;
        };
        let (line, col) = doc.buffer.cursor_line_col();
        doc.buffer = Buffer::from_text(body);
        let off = doc.buffer.line_col_to_offset(line, col);
        doc.buffer.set_cursor(off);
        doc.bom = bom;
        doc.mtime = mtime;
        doc.conflict = false;
        doc.overwrite_ok = false;
        doc.rehighlight();
        if self.find.open && self.active_doc_id() == Some(id) {
            self.refind(false);
        }
        true
    }

    /// Poll open files for changes made outside the editor.
    pub fn poll_disk(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for id in 0..self.docs.len() {
            let Some(doc) = self.doc(id) else { continue };
            let Some(path) = doc.path.clone() else {
                continue;
            };
            let now = mtime_of(&path);
            if now.is_none() || now == doc.mtime {
                continue;
            }
            let title = doc.title();
            if doc.buffer.is_modified() {
                let doc = self.doc_mut(id).expect("doc exists");
                doc.mtime = now;
                doc.conflict = true;
                self.say(format!(
                    "{title} changed on disk and has unsaved edits — Ctrl+S twice overwrites, or run \"Reload from Disk\""
                ));
            } else if self.reload_doc(id, &path) {
                self.say(format!("Reloaded {title} (changed on disk)"));
            }
            changed = true;
        }
        if self.sidebar_visible && self.sidebar == SidebarKind::Git {
            self.refresh_git(cx);
        }
        if changed {
            cx.notify();
        }
    }

    pub fn start_disk_watcher(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            if this.update(cx, |t, cx| t.poll_disk(cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    // ---- syntax highlighting ----------------------------------------------------

    /// Re-highlight after an edit. Small files are done inline; big files are parsed
    /// on a background thread (the old colors stay until the new ones arrive).
    pub fn rehighlight_doc(&mut self, id: usize, cx: &mut Context<Self>) {
        const INLINE_MAX_CHARS: usize = 60_000;
        let Some(doc) = self.doc_mut(id) else { return };
        if doc.fixed_spans {
            return;
        }
        if doc.buffer.len_chars() <= INLINE_MAX_CHARS {
            doc.rehighlight();
            return;
        }
        let Some(lang) = doc.lang else { return };
        if doc.highlight_pending {
            return; // the running pass re-checks the revision when it finishes
        }
        doc.highlight_pending = true;
        let rev = doc.buffer.revision();
        let text = doc.buffer.text();
        let task = cx
            .background_executor()
            .spawn(async move { syntax::highlight(lang, &text) });
        cx.spawn(async move |this, cx| {
            let spans = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.doc_mut(id) else { return };
                d.highlight_pending = false;
                if d.buffer.revision() == rev {
                    d.spans = spans;
                } else {
                    this.rehighlight_doc(id, cx); // edited meanwhile: go again
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- open folder -----------------------------------------------------------

    pub fn open_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.agent_switch_project(cx);
                this.set_root(path);
                this.reload_agent_for_root();
                this.refresh_git(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// After the root changes: start the agent view fresh and load the new project's chat.
    pub fn reload_agent_for_root(&mut self) {
        let tx = self.agent.tx.clone();
        let auto = self.agent.auto_edits;
        self.agent = AgentState::new(tx);
        self.agent.auto_edits = auto;
        self.agent.key_source = agent::key::source();
        self.load_agent();
    }

    pub fn set_root(&mut self, path: PathBuf) {
        if self.docs.iter().flatten().any(|d| d.buffer.is_modified()) {
            self.say("Save or close files with unsaved changes before opening another folder");
            return;
        }
        let path = path.canonicalize().unwrap_or(path);
        self.docs.clear();
        self.panes = vec![Pane::new(0)];
        self.focused_pane = 0;
        self.col_fracs.clear();
        self.palette = None;
        self.find.open = false;
        self.focus_target = Focus::Editor;
        self.expanded.clear();
        self.expanded.insert(path.clone());
        self.explorer_sel = None;
        self.search.results.clear();
        self.search.rows.clear();
        self.search.searched = None;
        self.search.message.clear();
        self.sidebar = SidebarKind::Explorer;
        self.git = GitState::new();
        self.say(format!("Opened folder {}", path.display()));
        self.root = path;
    }

    // ---- prompts & explorer operations -------------------------------------------

    pub fn open_prompt(&mut self, kind: PromptKind, title: String, initial: &str) {
        let mut input = Buffer::from_text(initial);
        input.select_all();
        self.palette = Some(Palette {
            kind: PaletteKind::Prompt,
            input,
            title,
            prompt: Some(kind),
            selected: 0,
            top: 0,
            files: Vec::new(),
            entries: Vec::new(),
        });
        self.focus_target = Focus::Palette;
    }

    fn rel_display(&self, p: &Path) -> String {
        p.strip_prefix(&self.root)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// The path explorer commands act on: the selection, else the active file.
    pub fn explorer_target(&self) -> Option<PathBuf> {
        self.explorer_sel.clone().or_else(|| {
            self.active_doc_id()
                .and_then(|i| self.doc(i))
                .and_then(|d| d.path.clone())
        })
    }

    fn explorer_dir(&self) -> PathBuf {
        match self.explorer_target() {
            Some(p) if p.is_dir() => p,
            Some(p) => p
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.root.clone()),
            None => self.root.clone(),
        }
    }

    pub fn explorer_new(&mut self, folder: bool) {
        let dir = self.explorer_dir();
        let title = format!(
            "New {} in {}",
            if folder { "folder" } else { "file" },
            match self.rel_display(&dir) {
                s if s.is_empty() => ".".to_string(),
                s => s,
            }
        );
        let kind = if folder {
            PromptKind::NewFolder(dir)
        } else {
            PromptKind::NewFile(dir)
        };
        self.open_prompt(kind, title, "");
    }

    pub fn explorer_rename(&mut self) {
        let Some(p) = self.explorer_target() else {
            self.say("Select a file in the explorer first");
            return;
        };
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        self.open_prompt(
            PromptKind::Rename(p.clone()),
            format!("Rename {name} to"),
            &name,
        );
    }

    pub fn explorer_delete(&mut self) {
        let Some(p) = self.explorer_target() else {
            self.say("Select a file in the explorer first");
            return;
        };
        let title = format!(
            "Move {} to the Recycle Bin? Enter to confirm, Esc to cancel",
            self.rel_display(&p)
        );
        self.open_prompt(PromptKind::Delete(p), title, "");
    }

    pub fn request_close(&mut self, window: &mut Window) -> bool {
        let n = self
            .docs
            .iter()
            .flatten()
            .filter(|d| d.buffer.is_modified())
            .count();
        if n == 0 || self.allow_close {
            return true;
        }
        let _ = window;
        self.open_prompt(
            PromptKind::Quit,
            format!("{n} file(s) have unsaved changes. Quit and discard them? Enter to quit, Esc to cancel"),
            "",
        );
        false
    }

    pub fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.palette.as_ref() else {
            return;
        };
        let Some(kind) = p.prompt.clone() else { return };
        let text = p.input.line(0);
        if let PromptKind::GitDiscard { path, untracked } = kind.clone() {
            self.close_palette();
            self.git_op("Discard", false, cx, move |r| {
                r.discard(&path, untracked)
                    .map(|_| format!("Discarded changes to {path}"))
            });
            return cx.notify();
        }
        if matches!(kind, PromptKind::ApiKey) {
            match agent::key::save(&text) {
                Ok(()) => {
                    self.close_palette();
                    self.agent.key_source = agent::key::source();
                    self.say("API key stored in Windows Credential Manager");
                }
                Err(e) => self.say(e),
            }
            return cx.notify();
        }
        if matches!(kind, PromptKind::NewBranch) {
            let name = text.trim().to_string();
            if name.is_empty() || name.contains(char::is_whitespace) {
                self.say("Branch names can't be empty or contain spaces");
            } else {
                self.close_palette();
                self.git_create_branch(name, cx);
            }
            return cx.notify();
        }
        match self.run_prompt(kind, &text, window) {
            Ok(()) => {
                if self.palette.as_ref().is_some_and(|p| p.prompt.is_some()) {
                    self.close_palette();
                }
            }
            Err(e) => self.say(e),
        }
        cx.notify();
    }

    fn run_prompt(
        &mut self,
        kind: PromptKind,
        text: &str,
        window: &mut Window,
    ) -> Result<(), String> {
        match kind {
            PromptKind::NewFile(dir) => {
                let rel = validate_rel(text, false)?;
                let path = dir.join(rel);
                if path.exists() {
                    return Err(format!("{} already exists", self.rel_display(&path)));
                }
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::File::create(&path).map_err(|e| e.to_string())?;
                self.reveal_in_explorer(&path);
                self.close_palette();
                self.open_path(path, window);
            }
            PromptKind::NewFolder(dir) => {
                let rel = validate_rel(text, false)?;
                let path = dir.join(rel);
                if path.exists() {
                    return Err(format!("{} already exists", self.rel_display(&path)));
                }
                fs::create_dir_all(&path).map_err(|e| e.to_string())?;
                self.expanded.insert(path.clone());
                self.explorer_sel = Some(path.clone());
                self.say(format!("Created folder {}", self.rel_display(&path)));
            }
            PromptKind::Rename(old) => {
                let rel = validate_rel(text, true)?;
                let new = old.with_file_name(rel);
                if new == old {
                    return Ok(());
                }
                if new.exists() {
                    return Err(format!("{} already exists", self.rel_display(&new)));
                }
                fs::rename(&old, &new).map_err(|e| e.to_string())?;
                self.remap_paths(&old, &new);
                self.say(format!("Renamed to {}", self.rel_display(&new)));
            }
            PromptKind::Delete(path) => {
                trash::delete(&path).map_err(|e| format!("Delete failed: {e}"))?;
                self.close_docs_under(&path);
                if self
                    .explorer_sel
                    .as_ref()
                    .is_some_and(|s| s.starts_with(&path))
                {
                    self.explorer_sel = None;
                }
                self.say(format!(
                    "Moved {} to the Recycle Bin",
                    self.rel_display(&path)
                ));
            }
            PromptKind::NewBranch | PromptKind::ApiKey | PromptKind::GitDiscard { .. } => {}
            PromptKind::Quit => {
                self.allow_close = true;
                window.remove_window();
            }
        }
        Ok(())
    }

    fn reveal_in_explorer(&mut self, path: &Path) {
        let mut p = path.parent();
        while let Some(d) = p {
            if d == self.root || !d.starts_with(&self.root) {
                break;
            }
            self.expanded.insert(d.to_path_buf());
            p = d.parent();
        }
        self.explorer_sel = Some(path.to_path_buf());
    }

    /// After a rename, point open docs, expanded folders and the selection at the new path.
    fn remap_paths(&mut self, old: &Path, new: &Path) {
        let remap =
            |p: &Path| -> Option<PathBuf> { p.strip_prefix(old).ok().map(|rest| new.join(rest)) };
        for doc in self.docs.iter_mut().flatten() {
            if let Some(np) = doc.path.as_deref().and_then(remap) {
                doc.lang = Lang::from_path(&np);
                doc.path = Some(np);
            }
        }
        let expanded: Vec<PathBuf> = self.expanded.drain().collect();
        self.expanded = expanded
            .into_iter()
            .map(|p| remap(&p).unwrap_or(p))
            .collect();
        self.explorer_sel = self
            .explorer_sel
            .as_deref()
            .and_then(remap)
            .or_else(|| self.explorer_sel.take());
        if self.explorer_sel.is_none() {
            self.explorer_sel = Some(new.to_path_buf());
        }
    }

    fn close_docs_under(&mut self, path: &Path) {
        let ids: Vec<usize> = (0..self.docs.len())
            .filter(|&i| {
                self.doc(i)
                    .and_then(|d| d.path.as_deref())
                    .is_some_and(|p| p.starts_with(path))
            })
            .collect();
        for pane in &mut self.panes {
            let active_doc = pane.active_doc();
            pane.tabs.retain(|t| !ids.contains(t));
            pane.active = match active_doc {
                Some(d) if !ids.contains(&d) => pane.tabs.iter().position(|&t| t == d).unwrap_or(0),
                _ => pane.active.min(pane.tabs.len().saturating_sub(1)),
            };
        }
        self.drop_unreferenced_docs();
    }

    // ---- settings ----------------------------------------------------------------

    pub fn load_settings(&mut self) {
        match fs::read_to_string(&self.settings_path) {
            Ok(src) => match commands::settings::Settings::from_toml(&src) {
                Ok((s, warnings)) => {
                    self.settings = s;
                    if let Some(w) = warnings.first() {
                        self.say(format!("Settings: {w}"));
                    }
                }
                Err(e) => {
                    self.settings = Default::default();
                    self.say(format!("Settings file error (using defaults): {e}"));
                }
            },
            Err(_) => self.settings = Default::default(),
        }
    }

    pub(super) fn open_config_file(&mut self, path: PathBuf, template: &str, window: &mut Window) {
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = fs::create_dir_all(dir);
            }
            if let Err(e) = fs::write(&path, template) {
                self.say(format!("Can't create {}: {e}", path.display()));
                return;
            }
        }
        self.open_path(path, window);
    }

    // ---- replace in file -------------------------------------------------------------

    pub fn open_replace(&mut self) {
        self.open_find();
        if self.find.open {
            self.find.show_replace = true;
            if !self.find.input.line(0).is_empty() {
                self.focus_target = Focus::FindReplace;
            }
        }
    }

    /// Replace the current match (if selected), then move to the next.
    pub fn replace_current(&mut self) {
        let Some(idx) = self.find.current else {
            self.find_step(true);
            return;
        };
        let Some(m) = self.find.matches.get(idx).copied() else {
            return;
        };
        let q = self.find.input.line(0);
        let r = self.find.replace.line(0);
        let opts = self.find.opts;
        let Some(id) = self.active_doc_id() else {
            return;
        };
        let Some(doc) = self.doc_mut(id) else { return };
        let a = doc.buffer.line_col_to_offset(m.line, m.start_col);
        let b = doc.buffer.line_col_to_offset(m.line, m.end_col);
        if doc.buffer.selection() != Some(a..b) {
            // The match isn't selected yet: select it first (like most editors).
            self.select_match(idx);
            return;
        }
        let line = doc.buffer.line(m.line);
        match workspace::expand_replacement(&line, &q, &r, &opts, m.start_col) {
            Ok(rep) => {
                doc.buffer.insert(&rep);
                doc.rehighlight();
                self.refind(true);
            }
            Err(e) => self.say(e),
        }
    }

    pub fn replace_all_in_file(&mut self) {
        let q = self.find.input.line(0);
        let r = self.find.replace.line(0);
        if q.is_empty() {
            return;
        }
        let opts = self.find.opts;
        let Some(id) = self.active_doc_id() else {
            return;
        };
        let Some(doc) = self.doc_mut(id) else { return };
        match workspace::replace_text(&doc.buffer.text(), &q, &r, &opts) {
            Ok((_, 0)) => self.say("No matches to replace"),
            Ok((new, n)) => {
                doc.buffer.replace_all_text(&new);
                doc.rehighlight();
                self.refind(false);
                self.say(format!("Replaced {n} occurrences in this file"));
            }
            Err(e) => self.say(e),
        }
    }

    // ---- layout ------------------------------------------------------------------------

    /// Make sure column/row fractions are valid (equal when the structure changed).
    pub fn normalize_layout(&mut self) {
        let cols = self.columns();
        let ok = self.col_fracs.len() == cols.len()
            && (self.col_fracs.iter().sum::<f32>() - 1.0).abs() < 0.01;
        if !ok {
            self.col_fracs = vec![1.0 / cols.len() as f32; cols.len()];
        }
        for col in &cols {
            let sum: f32 = col.iter().map(|&i| self.panes[i].h_frac).sum();
            if (sum - 1.0).abs() > 0.01 {
                for &i in col {
                    self.panes[i].h_frac = 1.0 / col.len() as f32;
                }
            }
        }
    }

    pub fn on_drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if ev.pressed_button != Some(gpui::MouseButton::Left) {
            self.drag = None;
            return;
        }
        const MIN: f32 = 0.08;
        let (x, y) = (f32::from(ev.position.x), f32::from(ev.position.y));
        match drag {
            DragKind::Sidebar => {
                self.sidebar_w = x.clamp(140.0, (self.layout.total_w * 0.6).max(200.0));
            }
            DragKind::Terminal => {
                let max = (self.layout.viewport_h * 0.8).max(120.0);
                self.term_h = (self.layout.viewport_h - STATUS_H - y).clamp(100.0, max);
            }
            DragKind::Col(i) => {
                if i + 1 < self.col_fracs.len() && self.layout.avail_w > 0.0 {
                    let left = self.layout.col_left.get(i).copied().unwrap_or(0.0);
                    let pair = self.col_fracs[i] + self.col_fracs[i + 1];
                    let f = ((x - left) / self.layout.avail_w).clamp(MIN, pair - MIN);
                    self.col_fracs[i] = f;
                    self.col_fracs[i + 1] = pair - f;
                }
            }
            DragKind::Row(col, j) => {
                let cols = self.columns();
                if let Some(c) = cols.get(col) {
                    if j + 1 < c.len() && self.layout.avail_h > 0.0 {
                        let above: f32 = c[..j].iter().map(|&p| self.panes[p].h_frac).sum();
                        let pair = self.panes[c[j]].h_frac + self.panes[c[j + 1]].h_frac;
                        let f = (y / self.layout.avail_h - above).clamp(MIN, pair - MIN);
                        self.panes[c[j]].h_frac = f;
                        self.panes[c[j + 1]].h_frac = pair - f;
                    }
                }
            }
        }
        cx.notify();
    }

    /// Visible text columns in a pane.
    pub fn vis_cols(&self, pane: usize) -> usize {
        let w = self.layout.pane_w.get(pane).copied().unwrap_or(600.0);
        (((w - GUTTER_W) / self.char_w).floor() as usize).max(10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rel_accepts_normal_names() {
        assert_eq!(validate_rel("a.txt", true).unwrap(), PathBuf::from("a.txt"));
        assert_eq!(
            validate_rel("  sub/x.rs ", false).unwrap(),
            PathBuf::from("sub/x.rs")
        );
    }

    #[test]
    fn validate_rel_rejects_escapes_and_empty() {
        assert!(validate_rel("", false).is_err());
        assert!(validate_rel("   ", false).is_err());
        assert!(validate_rel("../x", false).is_err());
        assert!(validate_rel("a/../../x", false).is_err());
        assert!(validate_rel("C:/x", false).is_err());
        assert!(validate_rel("/x", false).is_err());
        assert!(validate_rel("a/b", true).is_err()); // rename: single component only
    }

    #[test]
    fn build_rows_groups_by_file() {
        let m = |p: &str, line| Match {
            path: PathBuf::from(p),
            line,
            start_col: 0,
            end_col: 1,
            line_text: String::new(),
        };
        let results = vec![m("a", 0), m("a", 3), m("b", 1)];
        let rows = build_rows(&results);
        assert_eq!(rows.len(), 5); // 2 headers + 3 items
        assert!(matches!(&rows[0], ResRow::Header { count: 2, .. }));
        assert!(matches!(rows[1], ResRow::Item(0)));
        assert!(matches!(rows[2], ResRow::Item(1)));
        assert!(matches!(&rows[3], ResRow::Header { count: 1, .. }));
        assert!(matches!(rows[4], ResRow::Item(2)));
        assert!(build_rows(&[]).is_empty());
    }

    #[test]
    fn legacy_config_is_copied_once() {
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join("Sharedboard");
        fs::create_dir(&old).unwrap();
        fs::write(
            old.join("settings.toml"),
            "font_size = 17
",
        )
        .unwrap();
        fs::write(
            old.join("keybindings.toml"),
            "[keybindings]
",
        )
        .unwrap();
        std::env::set_var("APPDATA", d.path());
        migrate_legacy_config();
        let new = d.path().join("Cairn");
        assert_eq!(
            fs::read_to_string(new.join("settings.toml")).unwrap(),
            "font_size = 17
"
        );
        assert!(new.join("keybindings.toml").exists());
        // A second run must not overwrite what the user has since changed.
        fs::write(
            new.join("settings.toml"),
            "font_size = 20
",
        )
        .unwrap();
        migrate_legacy_config();
        assert_eq!(
            fs::read_to_string(new.join("settings.toml")).unwrap(),
            "font_size = 20
"
        );
    }
}
