//! Application state and behavior (no rendering).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use buffer::Buffer;
use commands::{Chord, Command, Keymap};
use gpui::{
    ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, ScrollStrategy, SharedString, UniformListScrollHandle, Window,
};
use syntax::{Lang, Span};
use workspace::{Match, SearchOptions, TextMatch};

use crate::input::{edit_key, Edit};

pub mod agent_ui;
pub mod dock;
mod ext;
pub use agent_ui::{AgentMsg, AgentState, Item, ToolStatus};
pub use dock::{GitState, TermTab};
pub use ext::{build_rows, mtime_of};

pub const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
];
pub const DIVIDER: f32 = 4.0;
pub const STATUS_H: f32 = 22.0;
pub const GUTTER_W: f32 = 48.0;
pub const MAX_PANES: usize = 6;
pub const PALETTE_ROWS: usize = 12;
pub const SEARCH_LIMIT: usize = 5000;

pub const KEYBINDINGS_TEMPLATE: &str = "\
# Cairn keybindings. Entries here override the defaults.
# Format:  \"<modifiers>-<key>\" = \"<command id>\"   (use \"none\" to unbind)
# Modifiers: ctrl, shift, alt.  Examples:
#
# [keybindings]
# \"ctrl-k\" = \"command_palette\"
# \"ctrl-p\" = \"none\"
#
# Command ids: save, close_tab, next_tab, prev_tab, split_right, split_down,
# close_split, focus_next_pane, toggle_sidebar, show_explorer, show_search,
# command_palette, quick_open, undo, redo, select_all, copy, cut, paste, find,
# find_next, find_prev, replace, move_tab_left, move_tab_right, new_file, save_as,
# open_folder, reload_from_disk, explorer_new_file, explorer_new_folder,
# explorer_rename, explorer_delete, toggle_terminal, new_terminal, close_terminal,
# show_git, git_refresh, git_commit, git_stage_all, git_unstage_all, git_push,
# git_pull, git_checkout, git_new_branch, open_keybindings, open_settings,
# reload_keybindings

[keybindings]
";

pub struct Doc {
    pub path: Option<PathBuf>,
    pub buffer: Buffer,
    pub lang: Option<Lang>,
    pub spans: Vec<Vec<Span>>,
    /// The file started with a UTF-8 BOM (kept on save).
    pub bom: bool,
    /// Modification time when last read or written.
    pub mtime: Option<SystemTime>,
    /// Changed on disk while it had unsaved edits.
    pub conflict: bool,
    /// The user was warned about `conflict` and may overwrite on the next save.
    pub overwrite_ok: bool,
    /// 1-based number for untitled docs (0 for files with a path).
    pub untitled: usize,
    /// Tab title for virtual documents (diffs).
    pub label: Option<String>,
    /// Spans are set explicitly (diffs); never re-highlight.
    pub fixed_spans: bool,
}

/// Files above this size are not syntax-highlighted (parsing is not incremental).
const HIGHLIGHT_MAX_BYTES: usize = 2 * 1024 * 1024;

impl Doc {
    pub fn new(path: Option<PathBuf>, text: &str, bom: bool, untitled: usize) -> Doc {
        Doc {
            lang: path.as_deref().and_then(Lang::from_path),
            path,
            buffer: Buffer::from_text(text),
            spans: Vec::new(),
            bom,
            mtime: None,
            conflict: false,
            overwrite_ok: false,
            untitled,
            label: None,
            fixed_spans: false,
        }
    }

    pub fn rehighlight(&mut self) {
        if self.fixed_spans {
            return;
        }
        self.spans = match self.lang {
            Some(l) if self.buffer.len_chars() <= HIGHLIGHT_MAX_BYTES => {
                syntax::highlight(l, &self.buffer.text())
            }
            _ => Vec::new(),
        };
    }

    pub fn title(&self) -> String {
        if let Some(l) = &self.label {
            return l.clone();
        }
        match self.path.as_ref().and_then(|p| p.file_name()) {
            Some(n) => n.to_string_lossy().to_string(),
            None => format!("untitled-{}", self.untitled.max(1)),
        }
    }
}

pub struct Pane {
    /// Layout column; panes sharing a column stack top to bottom.
    pub col: usize,
    /// Indices into `Cairn::docs`.
    pub tabs: Vec<usize>,
    pub active: usize,
    pub scroll: UniformListScrollHandle,
    /// First visible text column (horizontal scroll).
    pub hscroll: usize,
    /// Fraction of its column's height.
    pub h_frac: f32,
}

impl Pane {
    pub fn new(col: usize) -> Pane {
        Pane {
            col,
            tabs: Vec::new(),
            active: 0,
            scroll: UniformListScrollHandle::new(),
            hscroll: 0,
            h_frac: 1.0,
        }
    }

    pub fn active_doc(&self) -> Option<usize> {
        self.tabs.get(self.active).copied()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Editor,
    SearchQuery,
    SearchReplace,
    Palette,
    Find,
    FindReplace,
    Terminal,
    GitMessage,
    AgentInput,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SidebarKind {
    Explorer,
    Search,
    Git,
    Agent,
}

#[derive(Clone, Debug)]
pub enum PaletteAction {
    Command(Command),
    File(String),
    Branch(String),
}

#[derive(Clone, Debug)]
pub struct PaletteEntry {
    pub label: String,
    pub hint: String,
    pub action: PaletteAction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaletteKind {
    Commands,
    Files,
    Branches,
    /// Text or confirmation prompt (see `Palette::prompt`).
    Prompt,
}

#[derive(Clone, Debug)]
pub enum PromptKind {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    Delete(PathBuf),
    NewBranch,
    ApiKey,
    Quit,
}

#[derive(Clone, Debug)]
pub enum ResRow {
    Header { path: PathBuf, count: usize },
    Item(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum DragKind {
    Sidebar,
    /// Divider between column i and i+1.
    Col(usize),
    /// Divider between rows j and j+1 of a column.
    Row(usize, usize),
    /// The border above the terminal dock.
    Terminal,
}

/// Geometry computed during render, used for mouse hit-testing and dragging.
#[derive(Default, Clone)]
pub struct Layout {
    pub total_w: f32,
    pub viewport_h: f32,
    pub avail_w: f32,
    pub avail_h: f32,
    pub col_left: Vec<f32>,
    pub pane_w: Vec<f32>,
}

pub struct Palette {
    pub kind: PaletteKind,
    pub input: Buffer,
    pub title: String,
    pub prompt: Option<PromptKind>,
    pub selected: usize,
    /// First visible row.
    pub top: usize,
    pub files: Vec<String>,
    pub entries: Vec<PaletteEntry>,
}

pub struct SearchState {
    pub query: Buffer,
    pub replace: Buffer,
    pub opts: SearchOptions,
    pub results: Vec<Match>,
    pub message: String,
    /// Replace-all needs a second Enter to confirm.
    pub armed: bool,
    /// Incremented per search/replace so stale async results are dropped.
    pub gen: u64,
    pub busy: bool,
    /// The query the current `results` belong to.
    pub searched: Option<(String, SearchOptions)>,
    pub rows: Vec<ResRow>,
}

pub struct FindState {
    pub open: bool,
    pub input: Buffer,
    pub opts: SearchOptions,
    pub matches: Vec<TextMatch>,
    pub current: Option<usize>,
    pub error: Option<String>,
    /// Doc the matches were computed for.
    pub doc: Option<usize>,
    pub replace: Buffer,
    pub show_replace: bool,
}

/// Dragged tab (for reordering / moving between panes).
#[derive(Clone)]
pub struct TabDrag {
    pub pane: usize,
    pub tab: usize,
    pub title: String,
}

pub struct Cairn {
    pub root: PathBuf,
    pub expanded: HashSet<PathBuf>,
    pub docs: Vec<Option<Doc>>,
    pub panes: Vec<Pane>,
    pub focused_pane: usize,
    pub focus_target: Focus,
    pub sidebar_visible: bool,
    pub sidebar: SidebarKind,
    pub palette: Option<Palette>,
    pub search: SearchState,
    pub find: FindState,
    pub keymap: Keymap,
    pub keybindings_path: PathBuf,
    pub status: SharedString,
    pub focus: FocusHandle,
    pub char_w: f32,
    /// Window x of each pane's left edge (set during render, used for hit-testing).
    pub pane_left: Vec<f32>,
    /// (pane, doc) awaiting a second Ctrl+W to discard unsaved changes.
    pub confirm_close: Option<(usize, usize)>,
    pub status_gen: u64,
    pub status_timer: u64,
    pub settings: commands::settings::Settings,
    pub settings_path: PathBuf,
    pub untitled_counter: usize,
    pub explorer_sel: Option<PathBuf>,
    /// Right-click menu: window position and target path.
    pub context_menu: Option<(f32, f32, PathBuf)>,
    pub sidebar_w: f32,
    pub col_fracs: Vec<f32>,
    pub drag: Option<DragKind>,
    pub layout: Layout,
    pub allow_close: bool,
    pub last_title: String,
    pub terminals: Vec<TermTab>,
    pub term_active: usize,
    pub term_visible: bool,
    pub term_h: f32,
    pub term_counter: usize,
    pub term_wake: async_channel::Sender<()>,
    pub git: GitState,
    pub agent: AgentState,
}

pub fn keybindings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Cairn").join("keybindings.toml")
}

/// Before the rename, settings lived in `%APPDATA%\Sharedboard`. Copy them over once.
pub fn migrate_legacy_config() {
    let new_dir = keybindings_path().with_file_name("");
    let old_dir = new_dir.with_file_name("Sharedboard");
    if new_dir.exists() || !old_dir.is_dir() {
        return;
    }
    if fs::create_dir_all(&new_dir).is_err() {
        return;
    }
    for name in ["keybindings.toml", "settings.toml"] {
        let _ = fs::copy(old_dir.join(name), new_dir.join(name));
    }
}

impl Cairn {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut expanded = HashSet::new();
        expanded.insert(root.clone());
        let (term_wake, wake_rx) = async_channel::bounded::<()>(1);
        let (agent_tx, agent_rx) = async_channel::unbounded::<AgentMsg>();
        let mut app = Self {
            root,
            expanded,
            docs: Vec::new(),
            panes: vec![Pane::new(0)],
            focused_pane: 0,
            focus_target: Focus::Editor,
            sidebar_visible: true,
            sidebar: SidebarKind::Explorer,
            palette: None,
            search: SearchState {
                query: Buffer::new(),
                replace: Buffer::new(),
                opts: SearchOptions::default(),
                results: Vec::new(),
                message: String::new(),
                armed: false,
                gen: 0,
                busy: false,
                searched: None,
                rows: Vec::new(),
            },
            find: FindState {
                open: false,
                input: Buffer::new(),
                opts: SearchOptions::default(),
                matches: Vec::new(),
                current: None,
                error: None,
                doc: None,
                replace: Buffer::new(),
                show_replace: false,
            },
            keymap: Keymap::defaults(),
            keybindings_path: keybindings_path(),
            status: "Ready — Ctrl+P to open a file, Ctrl+Shift+P for commands".into(),
            focus: cx.focus_handle(),
            char_w: 8.0,
            pane_left: vec![260.0],
            confirm_close: None,
            status_gen: 0,
            status_timer: u64::MAX,
            settings: Default::default(),
            settings_path: keybindings_path().with_file_name("settings.toml"),
            untitled_counter: 0,
            explorer_sel: None,
            context_menu: None,
            sidebar_w: 260.0,
            col_fracs: Vec::new(),
            drag: None,
            layout: Layout::default(),
            allow_close: false,
            last_title: String::new(),
            terminals: Vec::new(),
            term_active: 0,
            term_visible: false,
            term_h: 240.0,
            term_counter: 0,
            term_wake,
            git: GitState::new(),
            agent: AgentState::new(agent_tx),
        };
        cx.spawn(async move |this, cx| {
            while wake_rx.recv().await.is_ok() {
                if this.update(cx, |t, cx| t.on_terminal_wakeup(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = agent_rx.recv().await {
                if this.update(cx, |t, cx| t.on_agent_msg(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        migrate_legacy_config();
        app.load_keymap();
        app.load_settings();
        app.start_disk_watcher(cx);
        app.refresh_git(cx);
        app
    }

    /// Show a transient status message (cleared automatically after a few seconds).
    pub fn say(&mut self, msg: impl Into<SharedString>) {
        self.status = msg.into();
        self.status_gen += 1;
    }

    /// Called from render: schedule expiry of the current status message once.
    pub fn schedule_status_expiry(&mut self, cx: &mut Context<Self>) {
        if self.status.is_empty() || self.status_timer == self.status_gen {
            return;
        }
        self.status_timer = self.status_gen;
        let gen = self.status_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                if this.status_gen == gen {
                    this.status = "".into();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- keymap -----------------------------------------------------------

    pub fn load_keymap(&mut self) {
        match fs::read_to_string(&self.keybindings_path) {
            Ok(src) => match Keymap::from_toml(&src) {
                Ok((km, warnings)) => {
                    self.keymap = km;
                    if let Some(w) = warnings.first() {
                        self.say(format!("Keybindings: {w}"));
                    }
                }
                Err(e) => {
                    self.keymap = Keymap::defaults();
                    self.say(format!("Keybindings file error (using defaults): {e}"));
                }
            },
            Err(_) => self.keymap = Keymap::defaults(),
        }
    }

    // ---- documents & panes -----------------------------------------------

    pub fn doc(&self, id: usize) -> Option<&Doc> {
        self.docs.get(id).and_then(|d| d.as_ref())
    }

    pub fn doc_mut(&mut self, id: usize) -> Option<&mut Doc> {
        self.docs.get_mut(id).and_then(|d| d.as_mut())
    }

    pub fn active_doc_id(&self) -> Option<usize> {
        self.panes.get(self.focused_pane)?.active_doc()
    }

    fn find_doc(&self, path: &Path) -> Option<usize> {
        self.docs
            .iter()
            .position(|d| d.as_ref().is_some_and(|d| d.path.as_deref() == Some(path)))
    }

    /// Open `path` in the focused pane (reusing an existing tab/doc). Returns the doc id.
    pub fn open_path(&mut self, path: PathBuf, window: &mut Window) -> Option<usize> {
        let id = match self.find_doc(&path) {
            Some(id) => id,
            None => {
                let bytes = match fs::read(&path) {
                    Ok(b) => b,
                    Err(e) => {
                        self.say(format!("Can't open {}: {e}", path.display()));
                        return None;
                    }
                };
                let Ok(text) = String::from_utf8(bytes) else {
                    self.say(format!("{} is not UTF-8 text", path.display()));
                    return None;
                };
                let bom = text.starts_with('\u{feff}');
                let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
                let mut doc = Doc::new(Some(path.clone()), body, bom, 0);
                doc.mtime = mtime_of(&path);
                doc.rehighlight();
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
        self.say(format!("{}", path.display()));
        self.update_title(window);
        Some(id)
    }

    /// Open a file and select a char range on `line`.
    pub fn open_at(
        &mut self,
        path: PathBuf,
        line: usize,
        sc: usize,
        ec: usize,
        window: &mut Window,
    ) {
        let Some(id) = self.open_path(path, window) else {
            return;
        };
        if let Some(doc) = self.doc_mut(id) {
            let a = doc.buffer.line_col_to_offset(line, sc);
            let b = doc.buffer.line_col_to_offset(line, ec);
            doc.buffer.move_to(a, false);
            doc.buffer.move_to(b, true);
        }
        self.panes[self.focused_pane]
            .scroll
            .scroll_to_item(line, ScrollStrategy::Center);
    }

    /// Split the focused pane: below it (`down`) or into a new column to its right.
    fn split(&mut self, down: bool) {
        if self.panes.len() >= MAX_PANES {
            self.say(format!("At most {MAX_PANES} panes"));
            return;
        }
        let fp = self.focused_pane;
        let col = self.panes[fp].col;
        let new_col = if down { col } else { col + 1 };
        if !down {
            for p in &mut self.panes {
                if p.col > col {
                    p.col += 1;
                }
            }
        }
        let mut pane = Pane::new(new_col);
        if let Some(id) = self.active_doc_id() {
            pane.tabs.push(id);
        }
        let at = if down {
            fp + 1
        } else {
            self.panes
                .iter()
                .rposition(|p| p.col == col)
                .map_or(fp + 1, |i| i + 1)
        };
        self.panes.insert(at, pane);
        self.focused_pane = at;
    }

    /// Renumber columns 0..n in order (after a pane is removed).
    fn normalize_columns(&mut self) {
        let mut next = 0;
        let mut last: Option<usize> = None;
        for p in &mut self.panes {
            if last != Some(p.col) {
                if last.is_some() {
                    next += 1;
                }
                last = Some(p.col);
            }
            p.col = next;
        }
    }

    /// Pane indices grouped by column, left to right.
    pub fn columns(&self) -> Vec<Vec<usize>> {
        let mut cols: Vec<Vec<usize>> = Vec::new();
        let mut last = None;
        for (i, p) in self.panes.iter().enumerate() {
            if last == Some(p.col) {
                cols.last_mut().unwrap().push(i);
            } else {
                cols.push(vec![i]);
                last = Some(p.col);
            }
        }
        cols
    }

    /// Move a tab within or between panes (used by drag-and-drop and the move commands).
    pub fn move_tab(&mut self, from_pane: usize, from_tab: usize, to_pane: usize, to_tab: usize) {
        let Some(&doc) = self.panes.get(from_pane).and_then(|p| p.tabs.get(from_tab)) else {
            return;
        };
        if to_pane >= self.panes.len() {
            return;
        }
        if from_pane == to_pane {
            let pane = &mut self.panes[to_pane];
            let to = to_tab.min(pane.tabs.len().saturating_sub(1));
            let d = pane.tabs.remove(from_tab);
            pane.tabs.insert(to, d);
            pane.active = to;
        } else {
            self.panes[from_pane].tabs.remove(from_tab);
            let fp = &mut self.panes[from_pane];
            if fp.active >= fp.tabs.len() {
                fp.active = fp.tabs.len().saturating_sub(1);
            } else if from_tab < fp.active {
                fp.active -= 1;
            }
            let tp = &mut self.panes[to_pane];
            match tp.tabs.iter().position(|&t| t == doc) {
                Some(i) => tp.active = i,
                None => {
                    let at = to_tab.min(tp.tabs.len());
                    tp.tabs.insert(at, doc);
                    tp.active = at;
                }
            }
        }
        self.focused_pane = to_pane;
        self.drop_unreferenced_docs();
    }

    pub fn update_title(&self, window: &mut Window) {
        let t = match self.active_doc_id().and_then(|i| self.doc(i)) {
            Some(d) => format!("{} — Cairn", d.title()),
            None => "Cairn".to_string(),
        };
        window.set_window_title(&t);
    }

    fn drop_unreferenced_docs(&mut self) {
        for id in 0..self.docs.len() {
            if self.docs[id].is_some() && !self.panes.iter().any(|p| p.tabs.contains(&id)) {
                self.docs[id] = None;
            }
        }
    }

    pub fn close_tab(&mut self, pane_idx: usize, tab_idx: usize, force: bool) {
        let Some(&doc_id) = self.panes.get(pane_idx).and_then(|p| p.tabs.get(tab_idx)) else {
            return;
        };
        let dirty = self.doc(doc_id).is_some_and(|d| d.buffer.is_modified());
        let only_ref = self
            .panes
            .iter()
            .filter(|p| p.tabs.contains(&doc_id))
            .count()
            == 1;
        if dirty && only_ref && !force && self.confirm_close != Some((pane_idx, doc_id)) {
            self.confirm_close = Some((pane_idx, doc_id));
            self.say("Unsaved changes — press Ctrl+W again to discard them");
            return;
        }
        self.confirm_close = None;
        let pane = &mut self.panes[pane_idx];
        pane.tabs.remove(tab_idx);
        if pane.active >= pane.tabs.len() {
            pane.active = pane.tabs.len().saturating_sub(1);
        } else if tab_idx < pane.active {
            pane.active -= 1;
        }
        self.drop_unreferenced_docs();
    }

    pub fn save_doc(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc_mut(id) else { return };
        if doc.buffer.is_readonly() {
            self.say("This view is read-only");
            return;
        }
        let Some(path) = doc.path.clone() else {
            self.save_as(id, cx);
            return;
        };
        if doc.conflict && !doc.overwrite_ok {
            doc.overwrite_ok = true;
            let title = doc.title();
            self.say(format!(
                "{title} changed on disk — press Ctrl+S again to overwrite it"
            ));
            return;
        }
        let mut data = String::new();
        if doc.bom {
            data.push('\u{feff}');
        }
        data.push_str(&doc.buffer.text());
        match fs::write(&path, data) {
            Ok(()) => {
                doc.buffer.mark_saved();
                doc.conflict = false;
                doc.overwrite_ok = false;
                doc.mtime = mtime_of(&path);
                self.say(format!("Saved {}", path.display()));
                if self.sidebar_visible && self.sidebar == SidebarKind::Git {
                    self.refresh_git(cx);
                }
                if path == self.keybindings_path {
                    self.load_keymap();
                    if self.status.starts_with("Saved") {
                        self.say("Saved — keybindings reloaded");
                    }
                } else if path == self.settings_path {
                    self.load_settings();
                    if self.status.starts_with("Saved") {
                        self.say("Saved — settings applied");
                    }
                }
            }
            Err(e) => self.say(format!("Save failed: {e}")),
        }
        self.update_title(window);
    }

    /// Scroll so the cursor is visible (vertically and horizontally).
    pub fn reveal_cursor(&mut self) {
        let Some(id) = self.active_doc_id() else {
            return;
        };
        let Some(doc) = self.doc(id) else { return };
        let (line, col) = doc.buffer.cursor_line_col();
        let vis = self.vis_cols(self.focused_pane);
        let pane = &mut self.panes[self.focused_pane];
        pane.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        if col < pane.hscroll {
            pane.hscroll = col.saturating_sub(4);
        } else if col + 2 >= pane.hscroll + vis {
            pane.hscroll = (col + 6).saturating_sub(vis);
        }
    }

    // ---- commands ---------------------------------------------------------

    pub fn run_command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            Command::Save => {
                if let Some(id) = self.active_doc_id() {
                    self.save_doc(id, window, cx);
                }
            }
            Command::SaveAs => {
                if let Some(id) = self.active_doc_id() {
                    self.save_as(id, cx);
                }
            }
            Command::NewFile => self.new_untitled(window),
            Command::OpenFolder => self.open_folder_dialog(cx),
            Command::ReloadFromDisk => {
                if let Some(id) = self.active_doc_id() {
                    self.reload_from_disk(id);
                }
            }
            Command::ExplorerNewFile => self.explorer_new(false),
            Command::ExplorerNewFolder => self.explorer_new(true),
            Command::ExplorerRename => self.explorer_rename(),
            Command::ExplorerDelete => self.explorer_delete(),
            Command::CloseTab => {
                let p = self.focused_pane;
                let a = self.panes[p].active;
                self.close_tab(p, a, false);
                self.update_title(window);
            }
            Command::NextTab | Command::PrevTab => {
                let pane = &mut self.panes[self.focused_pane];
                let n = pane.tabs.len();
                if n > 1 {
                    pane.active = if cmd == Command::NextTab {
                        (pane.active + 1) % n
                    } else {
                        (pane.active + n - 1) % n
                    };
                }
                self.update_title(window);
            }
            Command::SplitRight | Command::SplitDown => self.split(cmd == Command::SplitDown),
            Command::CloseSplit => {
                if self.panes.len() > 1 {
                    self.panes.remove(self.focused_pane);
                    self.focused_pane = self.focused_pane.min(self.panes.len() - 1);
                    self.normalize_columns();
                    self.drop_unreferenced_docs();
                    self.update_title(window);
                }
            }
            Command::MoveTabLeft | Command::MoveTabRight => {
                let p = self.focused_pane;
                let a = self.panes[p].active;
                let n = self.panes[p].tabs.len();
                let to = if cmd == Command::MoveTabLeft {
                    a.checked_sub(1)
                } else {
                    (a + 1 < n).then_some(a + 1)
                };
                if let Some(to) = to {
                    self.move_tab(p, a, p, to);
                }
            }
            Command::Find => self.open_find(),
            Command::Replace => self.open_replace(),
            Command::FindNext => self.find_step(true),
            Command::FindPrev => self.find_step(false),
            Command::FocusNextPane => {
                self.focused_pane = (self.focused_pane + 1) % self.panes.len();
                self.focus_target = Focus::Editor;
                self.update_title(window);
            }
            Command::ToggleSidebar => self.sidebar_visible = !self.sidebar_visible,
            Command::ShowExplorer => {
                self.sidebar = SidebarKind::Explorer;
                self.sidebar_visible = true;
                self.focus_target = Focus::Editor;
            }
            Command::ShowSearch => {
                self.sidebar = SidebarKind::Search;
                self.sidebar_visible = true;
                self.focus_target = Focus::SearchQuery;
                // Seed the query from a single-line selection.
                if let Some(t) = self
                    .active_doc_id()
                    .and_then(|i| self.doc(i))
                    .and_then(|d| d.buffer.selected_text())
                    .filter(|t| !t.contains('\n') && !t.is_empty())
                {
                    self.search.query = Buffer::from_text(&t);
                    self.search.query.select_all();
                }
            }
            Command::CommandPalette => self.open_palette(PaletteKind::Commands),
            Command::QuickOpen => self.open_palette(PaletteKind::Files),
            Command::Undo
            | Command::Redo
            | Command::SelectAll
            | Command::Copy
            | Command::Cut
            | Command::Paste => self.edit_command(cmd, cx),
            Command::ToggleTerminal => self.toggle_terminal(),
            Command::NewTerminal => self.new_terminal(),
            Command::CloseTerminal => self.close_terminal(self.term_active),
            Command::ShowGit => {
                self.sidebar = SidebarKind::Git;
                self.sidebar_visible = true;
                self.refresh_git(cx);
            }
            Command::GitRefresh => self.refresh_git(cx),
            Command::GitCommit => self.git_commit(cx),
            Command::GitStageAll => self.git_op("Stage all", false, cx, |r| {
                r.stage_all().map(|_| String::new())
            }),
            Command::GitUnstageAll => self.git_op("Unstage all", false, cx, |r| {
                r.unstage_all().map(|_| String::new())
            }),
            Command::GitPush => self.git_op("Push", false, cx, |r| r.push()),
            Command::GitPull => self.git_op("Pull", false, cx, |r| r.pull()),
            Command::GitCheckout => self.open_branch_palette(cx),
            Command::GitNewBranch => {
                self.open_prompt(PromptKind::NewBranch, "New branch name".into(), "");
            }
            Command::ShowAgent => self.show_agent(),
            Command::AgentSetKey => self.agent_set_key_prompt(),
            Command::AgentClearKey => self.agent_clear_key(),
            Command::AgentNewChat => self.agent_new_chat(cx),
            Command::AgentStop => self.agent_stop(cx),
            Command::AgentRevert => self.agent_revert(cx),
            Command::OpenKeybindings => {
                let p = self.keybindings_path.clone();
                self.open_config_file(p, KEYBINDINGS_TEMPLATE, window);
            }
            Command::OpenSettings => {
                let p = self.settings_path.clone();
                self.open_config_file(p, commands::settings::TEMPLATE, window);
            }
            Command::ReloadKeybindings => {
                self.say("Keybindings reloaded");
                self.load_keymap();
                self.load_settings();
            }
        }
        self.reveal_cursor();
        cx.notify();
    }

    /// Run a command from a click handler (no window needed for these).
    pub fn run_command_by_id(&mut self, cmd: Command, cx: &mut Context<Self>) {
        match cmd {
            Command::GitUnstageAll => self.git_op("Unstage all", false, cx, |r| {
                r.unstage_all().map(|_| String::new())
            }),
            Command::GitStageAll => self.git_op("Stage all", false, cx, |r| {
                r.stage_all().map(|_| String::new())
            }),
            Command::GitPush => self.git_op("Push", false, cx, |r| r.push()),
            Command::GitPull => self.git_op("Pull", false, cx, |r| r.pull()),
            Command::GitNewBranch => {
                self.open_prompt(PromptKind::NewBranch, "New branch name".into(), "");
            }
            _ => {}
        }
        cx.notify();
    }

    /// Editing commands act on whichever buffer has focus.
    fn edit_command(&mut self, cmd: Command, cx: &mut Context<Self>) {
        let target = self.focus_target;
        let Some(buf) = self.focused_buffer() else {
            return;
        };
        let mut changed = false;
        match cmd {
            Command::Undo => changed = buf.undo(),
            Command::Redo => changed = buf.redo(),
            Command::SelectAll => buf.select_all(),
            Command::Copy => {
                if let Some(t) = buf.selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                }
            }
            Command::Cut => {
                if let Some(t) = buf.cut() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                    changed = true;
                }
            }
            Command::Paste => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let t = t.replace("\r\n", "\n");
                    // Single-line inputs take only the first line.
                    let t = if matches!(target, Focus::Editor | Focus::AgentInput) {
                        t
                    } else {
                        t.lines().next().unwrap_or("").to_string()
                    };
                    buf.insert(&t);
                    changed = true;
                }
            }
            _ => {}
        }
        if changed {
            self.after_edit(target);
        }
    }

    pub fn focused_buffer(&mut self) -> Option<&mut Buffer> {
        match self.focus_target {
            Focus::Editor => {
                let id = self.active_doc_id()?;
                self.doc_mut(id).map(|d| &mut d.buffer)
            }
            Focus::SearchQuery => Some(&mut self.search.query),
            Focus::SearchReplace => Some(&mut self.search.replace),
            Focus::Palette => self.palette.as_mut().map(|p| &mut p.input),
            Focus::Find => Some(&mut self.find.input),
            Focus::FindReplace => Some(&mut self.find.replace),
            Focus::GitMessage => Some(&mut self.git.message),
            Focus::AgentInput => Some(&mut self.agent.input),
            Focus::Terminal => None,
        }
    }

    pub(super) fn after_edit(&mut self, target: Focus) {
        match target {
            Focus::Editor => {
                if let Some(id) = self.active_doc_id() {
                    if let Some(d) = self.doc_mut(id) {
                        d.rehighlight();
                    }
                }
                if self.find.open {
                    self.refind(false);
                }
            }
            Focus::SearchQuery | Focus::SearchReplace => self.search.armed = false,
            Focus::Palette => self.refilter_palette(),
            Focus::Find => self.refind(true),
            Focus::FindReplace | Focus::GitMessage | Focus::Terminal | Focus::AgentInput => {}
        }
    }

    // ---- palette ----------------------------------------------------------

    fn open_palette(&mut self, kind: PaletteKind) {
        let files = if kind == PaletteKind::Files {
            workspace::list_files(&self.root, 50_000)
                .into_iter()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect()
        } else {
            Vec::new()
        };
        self.palette = Some(Palette {
            kind,
            input: Buffer::new(),
            title: String::new(),
            prompt: None,
            selected: 0,
            top: 0,
            files,
            entries: Vec::new(),
        });
        self.focus_target = Focus::Palette;
        self.refilter_palette();
    }

    pub fn close_palette(&mut self) {
        self.palette = None;
        self.focus_target = Focus::Editor;
    }

    fn refilter_palette(&mut self) {
        let Some(p) = self.palette.as_mut() else {
            return;
        };
        let q = p.input.line(0);
        p.selected = 0;
        p.top = 0;
        p.entries = match p.kind {
            PaletteKind::Commands => {
                let titles: Vec<String> =
                    Command::ALL.iter().map(|c| c.title().to_string()).collect();
                workspace::fuzzy_filter(&q, &titles, 200)
                    .into_iter()
                    .filter_map(|t| {
                        let cmd = *Command::ALL.iter().find(|c| c.title() == t)?;
                        Some(PaletteEntry {
                            label: t.clone(),
                            hint: self.keymap.shortcut_for(cmd).unwrap_or_default(),
                            action: PaletteAction::Command(cmd),
                        })
                    })
                    .collect()
            }
            PaletteKind::Files => workspace::fuzzy_filter(&q, &p.files, 200)
                .into_iter()
                .map(|f| PaletteEntry {
                    label: f.rsplit('/').next().unwrap_or(f).to_string(),
                    hint: f.clone(),
                    action: PaletteAction::File(f.clone()),
                })
                .collect(),
            PaletteKind::Branches => workspace::fuzzy_filter(&q, &p.files, 200)
                .into_iter()
                .map(|b| PaletteEntry {
                    label: b.clone(),
                    hint: if *b == p.title {
                        "current".into()
                    } else {
                        String::new()
                    },
                    action: PaletteAction::Branch(b.clone()),
                })
                .collect(),
            PaletteKind::Prompt => Vec::new(),
        };
    }

    pub fn accept_palette(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .palette
            .as_ref()
            .and_then(|p| p.entries.get(index))
            .cloned()
        else {
            return;
        };
        self.close_palette();
        match entry.action {
            PaletteAction::Command(c) => self.run_command(c, window, cx),
            PaletteAction::File(f) => {
                let path = self.root.join(f);
                self.open_path(path, window);
            }
            PaletteAction::Branch(b) => self.git_checkout(b, cx),
        }
        cx.notify();
    }

    // ---- project search ----------------------------------------------------

    pub fn run_search(&mut self, cx: &mut Context<Self>) {
        let q = self.search.query.line(0);
        self.search.armed = false;
        self.search.gen += 1;
        if q.is_empty() {
            self.search.results.clear();
            self.search.rows.clear();
            self.search.searched = None;
            self.search.busy = false;
            self.search.message = String::new();
            return;
        }
        let gen = self.search.gen;
        let opts = self.search.opts;
        let root = self.root.clone();
        self.search.busy = true;
        self.search.message = "Searching…".into();
        let key = (q.clone(), opts);
        let task = cx
            .background_executor()
            .spawn(async move { workspace::search(&root, &q, &opts, SEARCH_LIMIT) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.search.gen != gen {
                    return; // superseded by a newer search
                }
                this.search.busy = false;
                match result {
                    Ok(r) => {
                        let files = r.iter().map(|m| &m.path).collect::<HashSet<_>>().len();
                        this.search.message = if r.len() >= SEARCH_LIMIT {
                            format!(
                                "{}+ results in {files}+ files (showing first {SEARCH_LIMIT})",
                                r.len()
                            )
                        } else {
                            format!("{} results in {files} files", r.len())
                        };
                        this.search.rows = build_rows(&r);
                        this.search.results = r;
                        this.search.searched = Some(key);
                    }
                    Err(e) => {
                        this.search.results.clear();
                        this.search.rows.clear();
                        this.search.searched = None;
                        this.search.message = format!("Error: {e}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) {
        let q = self.search.query.line(0);
        let r = self.search.replace.line(0);
        if q.is_empty() || self.search.busy {
            return;
        }
        // Results must belong to the current query; otherwise search first.
        let current = Some((q.clone(), self.search.opts));
        if self.search.searched != current {
            self.run_search(cx);
            return;
        }
        if self.search.results.is_empty() {
            return;
        }
        if !self.search.armed {
            let files = self
                .search
                .results
                .iter()
                .map(|m| &m.path)
                .collect::<HashSet<_>>()
                .len();
            self.search.armed = true;
            self.search.message = format!(
                "Replace {q:?} with {r:?} in {files} files? Press Enter again to confirm, Esc to cancel."
            );
            return;
        }
        self.search.armed = false;
        self.search.gen += 1;
        let gen = self.search.gen;
        self.search.busy = true;
        self.search.message = "Replacing…".into();
        let (root, opts) = (self.root.clone(), self.search.opts);
        let task = cx
            .background_executor()
            .spawn(async move { workspace::replace_in_files(&root, &q, &r, &opts) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.search.gen != gen {
                    return;
                }
                this.search.busy = false;
                match result {
                    Ok((summary, changed)) => {
                        // Refresh open, unmodified docs from disk.
                        let mut stale = 0;
                        for path in &changed {
                            let Some(id) = this.find_doc(path) else {
                                continue;
                            };
                            if this.doc(id).is_some_and(|d| d.buffer.is_modified()) {
                                stale += 1;
                            } else if let Ok(text) = fs::read_to_string(path) {
                                if let Some(d) = this.doc_mut(id) {
                                    d.buffer = Buffer::from_text(&text);
                                    d.rehighlight();
                                }
                            }
                        }
                        let mut msg = format!(
                            "Replaced {} occurrences in {} files",
                            summary.replacements, summary.files
                        );
                        if stale > 0 {
                            msg.push_str(&format!(
                                " — {stale} open file(s) with unsaved edits were not reloaded"
                            ));
                        }
                        this.say(msg.clone());
                        this.search.message = msg;
                        this.search.results.clear();
                        this.search.rows.clear();
                        this.search.searched = None;
                        this.run_search(cx);
                        // run_search overwrites the message; restore the summary.
                        this.search.message = this.status.to_string();
                    }
                    Err(e) => this.search.message = format!("Replace failed: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- find in file ---------------------------------------------------------

    pub fn open_find(&mut self) {
        if self.active_doc_id().is_none() {
            return;
        }
        // Seed from a single-line selection.
        if let Some(t) = self
            .active_doc_id()
            .and_then(|i| self.doc(i))
            .and_then(|d| d.buffer.selected_text())
            .filter(|t| !t.contains('\n') && !t.is_empty())
        {
            self.find.input = Buffer::from_text(&t);
        }
        self.find.open = true;
        self.focus_target = Focus::Find;
        self.find.input.select_all();
        self.refind(true);
    }

    pub fn close_find(&mut self) {
        self.find.open = false;
        self.focus_target = Focus::Editor;
    }

    /// Recompute matches in the active doc. With `jump`, select the first match
    /// at/after the cursor.
    pub fn refind(&mut self, jump: bool) {
        let q = self.find.input.line(0);
        let doc_id = self.active_doc_id();
        self.find.doc = doc_id;
        self.find.matches.clear();
        self.find.current = None;
        self.find.error = None;
        let Some((text, (cl, cc))) = doc_id.and_then(|i| self.doc(i)).map(|d| {
            // Anchor at the selection start so incremental typing re-finds the same match.
            let at = d.buffer.selection().map_or(d.buffer.cursor(), |r| r.start);
            (d.buffer.text(), d.buffer.offset_to_line_col(at))
        }) else {
            return;
        };
        if q.is_empty() {
            return;
        }
        match workspace::find_in_text(&text, &q, &self.find.opts, 20_000) {
            Ok(m) => self.find.matches = m,
            Err(e) => {
                self.find.error = Some(e);
                return;
            }
        }
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        let idx = self
            .find
            .matches
            .iter()
            .position(|m| (m.line, m.start_col) >= (cl, cc))
            .unwrap_or(0);
        self.find.current = Some(idx);
        if jump {
            self.select_match(idx);
        }
    }

    fn select_match(&mut self, idx: usize) {
        let Some(m) = self.find.matches.get(idx).copied() else {
            return;
        };
        let Some(id) = self.active_doc_id() else {
            return;
        };
        if let Some(d) = self.doc_mut(id) {
            let a = d.buffer.line_col_to_offset(m.line, m.start_col);
            let b = d.buffer.line_col_to_offset(m.line, m.end_col);
            d.buffer.move_to(a, false);
            d.buffer.move_to(b, true);
        }
        self.find.current = Some(idx);
        self.panes[self.focused_pane]
            .scroll
            .scroll_to_item(m.line, ScrollStrategy::Center);
    }

    pub fn find_step(&mut self, forward: bool) {
        if !self.find.open {
            self.open_find();
            return;
        }
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        let cur = self.find.current.unwrap_or(0);
        let next = if forward {
            (cur + 1) % n
        } else {
            (cur + n - 1) % n
        };
        self.select_match(next);
    }

    // ---- keyboard -----------------------------------------------------------

    pub fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let key = k.key.as_str();
        let ctrl = k.modifiers.control || k.modifiers.platform;

        // The terminal gets every key except a few app shortcuts.
        if self.focus_target == Focus::Terminal {
            return self.terminal_key(ev, window, cx);
        }

        // Commit message box.
        if self.focus_target == Focus::GitMessage {
            match key {
                "enter" => {
                    self.git_commit(cx);
                    return cx.notify();
                }
                "escape" => {
                    self.focus_target = Focus::Editor;
                    return cx.notify();
                }
                _ => {}
            }
        }

        // Agent chat box: Enter sends, Shift+Enter adds a line, Esc stops or leaves.
        if self.focus_target == Focus::AgentInput {
            match key {
                "enter" if !k.modifiers.shift => {
                    self.agent_send(cx);
                    return cx.notify();
                }
                "escape" => {
                    if self.agent.running {
                        self.agent_stop(cx);
                    } else {
                        self.focus_target = Focus::Editor;
                    }
                    return cx.notify();
                }
                _ => {}
            }
        }

        // Right-click menu: any key dismisses it.
        if self.context_menu.take().is_some() && key == "escape" {
            return cx.notify();
        }

        // Palette / prompt navigation.
        if self.focus_target == Focus::Palette && self.palette.is_some() {
            let is_prompt = self
                .palette
                .as_ref()
                .is_some_and(|p| p.kind == PaletteKind::Prompt);
            match key {
                "escape" => {
                    self.close_palette();
                    return cx.notify();
                }
                "enter" if is_prompt => return self.submit_prompt(window, cx),
                "enter" => {
                    let i = self.palette.as_ref().map_or(0, |p| p.selected);
                    return self.accept_palette(i, window, cx);
                }
                "up" | "down" if !is_prompt => {
                    if let Some(p) = self.palette.as_mut() {
                        let n = p.entries.len();
                        if n > 0 {
                            p.selected = if key == "up" {
                                (p.selected + n - 1) % n
                            } else {
                                (p.selected + 1) % n
                            };
                            if p.selected < p.top {
                                p.top = p.selected;
                            } else if p.selected >= p.top + PALETTE_ROWS {
                                p.top = p.selected + 1 - PALETTE_ROWS;
                            }
                        }
                    }
                    return cx.notify();
                }
                _ => {}
            }
        }

        // Find bar navigation.
        if matches!(self.focus_target, Focus::Find | Focus::FindReplace) {
            match key {
                "enter" if ctrl => {
                    self.replace_all_in_file();
                    return cx.notify();
                }
                "enter" => {
                    if self.focus_target == Focus::FindReplace {
                        self.replace_current();
                    } else {
                        self.find_step(!k.modifiers.shift);
                    }
                    return cx.notify();
                }
                "tab" if self.find.show_replace => {
                    self.focus_target = if self.focus_target == Focus::Find {
                        Focus::FindReplace
                    } else {
                        Focus::Find
                    };
                    return cx.notify();
                }
                "escape" => {
                    self.close_find();
                    return cx.notify();
                }
                _ => {}
            }
        }

        // Search input navigation.
        if matches!(self.focus_target, Focus::SearchQuery | Focus::SearchReplace) {
            match key {
                "tab" if !k.modifiers.control => {
                    self.focus_target = if self.focus_target == Focus::SearchQuery {
                        Focus::SearchReplace
                    } else {
                        Focus::SearchQuery
                    };
                    return cx.notify();
                }
                "enter" => {
                    if self.focus_target == Focus::SearchQuery {
                        self.run_search(cx);
                    } else {
                        self.replace_all(cx);
                    }
                    return cx.notify();
                }
                "escape" => {
                    if self.search.armed {
                        self.search.armed = false;
                        self.search.message = "Replace cancelled".into();
                    } else {
                        self.focus_target = Focus::Editor;
                    }
                    return cx.notify();
                }
                _ => {}
            }
        }

        // Keymap commands.
        let chord = Chord::new(ctrl, k.modifiers.shift, k.modifiers.alt, key);
        if let Some(cmd) = self.keymap.lookup(&chord) {
            // Rename is only meaningful from the explorer/editor, not while typing in an input.
            if self.focus_target == Focus::Palette
                && matches!(
                    cmd,
                    Command::Save
                        | Command::CloseTab
                        | Command::NextTab
                        | Command::PrevTab
                        | Command::ExplorerRename
                )
            {
                return;
            }
            return self.run_command(cmd, window, cx);
        }

        // Plain text editing.
        let target = self.focus_target;
        let multiline = matches!(target, Focus::Editor | Focus::AgentInput);
        if target == Focus::Editor && self.active_doc_id().is_none() {
            return;
        }
        let unit = self.settings.indent_unit();
        let Some(buf) = self.focused_buffer() else {
            return;
        };
        let result = if target == Focus::Editor && key == "enter" && !ctrl {
            buf.insert_newline_indent(&unit);
            Edit::Edited
        } else {
            edit_key(buf, k, multiline, &unit)
        };
        match result {
            Edit::Ignored => return,
            Edit::Moved => {}
            Edit::Edited => self.after_edit(target),
        }
        if target == Focus::Editor {
            self.reveal_cursor();
        }
        cx.notify();
    }

    // ---- mouse ----------------------------------------------------------------

    fn col_at(&self, pane: usize, doc: usize, line: usize, x: Pixels) -> usize {
        let left = self.pane_left.get(pane).copied().unwrap_or(0.0);
        let hscroll = self.panes.get(pane).map_or(0, |p| p.hscroll);
        let rel = (f32::from(x) - (left + GUTTER_W)) / self.char_w;
        let len = self.doc(doc).map_or(0, |d| d.buffer.line_len(line));
        (rel.round().max(0.0) as usize + hscroll).min(len)
    }

    pub fn on_line_down(
        &mut self,
        pane: usize,
        doc: usize,
        line: usize,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.button != MouseButton::Left {
            return;
        }
        if self.focused_pane != pane {
            self.focused_pane = pane;
            self.update_title(window);
        }
        self.focus_target = Focus::Editor;
        window.focus(&self.focus, cx);
        let col = self.col_at(pane, doc, line, ev.position.x);
        if let Some(d) = self.doc_mut(doc) {
            let off = d.buffer.line_col_to_offset(line, col);
            match ev.click_count {
                2 => d.buffer.select_word_at(off),
                3.. => d.buffer.select_line_at(off),
                _ => d.buffer.move_to(off, ev.modifiers.shift),
            }
        }
        cx.notify();
    }

    pub fn on_line_drag(
        &mut self,
        pane: usize,
        doc: usize,
        line: usize,
        ev: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if ev.pressed_button != Some(MouseButton::Left)
            || pane != self.focused_pane
            || self.drag.is_some()
        {
            return;
        }
        let col = self.col_at(pane, doc, line, ev.position.x);
        if let Some(d) = self.doc_mut(doc) {
            let off = d.buffer.line_col_to_offset(line, col);
            if off != d.buffer.cursor() {
                d.buffer.move_to(off, true);
                cx.notify();
            }
        }
    }

    /// Horizontal wheel / trackpad scroll over a pane.
    pub fn on_hscroll(&mut self, pane: usize, dx_px: f32, cx: &mut Context<Self>) {
        if dx_px == 0.0 || pane >= self.panes.len() {
            return;
        }
        let cols = (-dx_px / self.char_w).round() as i64;
        if cols == 0 {
            return;
        }
        let p = &mut self.panes[pane];
        p.hscroll = (p.hscroll as i64 + cols).clamp(0, 10_000) as usize;
        cx.notify();
    }
}
