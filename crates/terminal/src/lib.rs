//! Embedded terminal: a ConPTY-backed shell and a VT emulator
//! (`alacritty_terminal`), exposed as plain data for the UI to draw.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

pub const DEFAULT_FG: u32 = 0xcdd6f4;
pub const DEFAULT_BG: u32 = 0x1e1e2e;
pub const SELECTION_BG: u32 = 0x585b70;

/// A text selection on the visible screen, as (row, col) cells (inclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub start: (usize, usize),
    pub end: (usize, usize),
}

impl Selection {
    /// (first, last) in reading order.
    pub fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        if self.start <= self.end {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        }
    }
}

const ANSI16: [u32; 16] = [
    0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, // normal
    0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8, // bright
];

/// xterm 256-color palette entry as 0xRRGGBB.
pub fn indexed_color(i: u8) -> u32 {
    match i {
        0..=15 => ANSI16[i as usize],
        16..=231 => {
            let n = i - 16;
            let lvl = |v: u8| -> u32 {
                if v == 0 {
                    0
                } else {
                    55 + 40 * v as u32
                }
            };
            (lvl(n / 36) << 16) | (lvl((n / 6) % 6) << 8) | lvl(n % 6)
        }
        232..=255 => {
            let g = 8 + 10 * (i as u32 - 232);
            (g << 16) | (g << 8) | g
        }
    }
}

fn rgb_u32(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn dim(c: u32) -> u32 {
    let ch = |s: u32| (((c >> s) & 0xff) * 2 / 3) << s;
    ch(16) | ch(8) | ch(0)
}

/// Resolve an emulator color. `None` means "the default foreground/background".
fn resolve(color: Color, palette: &alacritty_terminal::term::color::Colors) -> Option<u32> {
    match color {
        Color::Spec(rgb) => Some(rgb_u32(rgb.r, rgb.g, rgb.b)),
        Color::Indexed(i) => {
            if let Some(rgb) = palette[i as usize] {
                Some(rgb_u32(rgb.r, rgb.g, rgb.b))
            } else {
                Some(indexed_color(i))
            }
        }
        Color::Named(n) => {
            let idx = n as usize;
            if let Some(rgb) = palette[idx] {
                return Some(rgb_u32(rgb.r, rgb.g, rgb.b));
            }
            match n {
                NamedColor::Foreground
                | NamedColor::BrightForeground
                | NamedColor::DimForeground => None,
                NamedColor::Background | NamedColor::Cursor => None,
                other => {
                    let i = other as usize;
                    if i < 16 {
                        Some(ANSI16[i])
                    } else if (259..=266).contains(&i) {
                        Some(dim(ANSI16[i - 259]))
                    } else {
                        None
                    }
                }
            }
        }
    }
}

/// A run of cells with the same style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub fg: u32,
    /// `None` = default background.
    pub bg: Option<u32>,
    pub bold: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub cols: usize,
    pub rows: usize,
    pub lines: Vec<Vec<Run>>,
    /// Lines scrolled back from the bottom.
    pub display_offset: usize,
    /// Cursor cell (row, col), if visible.
    pub cursor: Option<(usize, usize)>,
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone)]
struct Listener {
    wake: Arc<dyn Fn() + Send + Sync>,
    title: Arc<Mutex<String>>,
    exited: Arc<AtomicBool>,
    sender: Arc<OnceLock<EventLoopSender>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::Wakeup => (self.wake)(),
            Event::Title(t) => {
                *self.title.lock().unwrap() = t;
                (self.wake)();
            }
            Event::ResetTitle => {
                self.title.lock().unwrap().clear();
                (self.wake)();
            }
            Event::PtyWrite(s) => {
                if let Some(tx) = self.sender.get() {
                    let _ = tx.send(Msg::Input(s.into_bytes().into()));
                }
            }
            Event::Exit | Event::ChildExit(_) => {
                self.exited.store(true, Ordering::SeqCst);
                (self.wake)();
            }
            _ => {}
        }
    }
}

pub struct SpawnOptions {
    /// Program to run (default: PowerShell on Windows).
    pub shell: Option<String>,
    /// Extra arguments for `shell`.
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub cols: usize,
    pub rows: usize,
    pub cell_width: u16,
    pub cell_height: u16,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    title: Arc<Mutex<String>>,
    exited: Arc<AtomicBool>,
    cols: usize,
    rows: usize,
}

impl Terminal {
    /// Start a shell. `wake` is called (from another thread) whenever the
    /// screen changed, so the UI can redraw.
    pub fn spawn(
        opts: SpawnOptions,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Terminal> {
        let cols = opts.cols.max(2);
        let rows = opts.rows.max(1);
        let window_size = WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: opts.cell_width.max(1),
            cell_height: opts.cell_height.max(1),
        };
        let mut env = std::collections::HashMap::new();
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        let options = tty::Options {
            shell: opts
                .shell
                .map(|program| tty::Shell::new(program, opts.args)),
            working_directory: Some(opts.cwd),
            drain_on_exit: false,
            env,
            ..Default::default()
        };
        let pty = tty::new(&options, window_size, 0)?;

        let title = Arc::new(Mutex::new(String::new()));
        let exited = Arc::new(AtomicBool::new(false));
        let sender_cell = Arc::new(OnceLock::new());
        let listener = Listener {
            wake,
            title: title.clone(),
            exited: exited.clone(),
            sender: sender_cell.clone(),
        };
        let term = Term::new(Config::default(), &Size { cols, rows }, listener.clone());
        let term = Arc::new(FairMutex::new(term));
        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let sender = event_loop.channel();
        let _ = sender_cell.set(sender.clone());
        event_loop.spawn();
        Ok(Terminal {
            term,
            sender,
            title,
            exited,
            cols,
            rows,
        })
    }

    pub fn write(&self, bytes: impl Into<std::borrow::Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            let _ = self.sender.send(Msg::Input(bytes));
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn resize(&mut self, cols: usize, rows: usize, cell_width: u16, cell_height: u16) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        self.term.lock().resize(Size { cols, rows });
        let _ = self.sender.send(Msg::Resize(WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: cell_width.max(1),
            cell_height: cell_height.max(1),
        }));
    }

    /// Scroll the view back (positive) or forward (negative) by `lines`.
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// Jump back to the live screen (end of scrollback).
    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    pub fn title(&self) -> String {
        self.title.lock().unwrap().clone()
    }

    pub fn exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }

    /// Applications (vim, less) switch the arrow keys to "application" mode.
    pub fn app_cursor(&self) -> bool {
        self.term.lock().mode().contains(TermMode::APP_CURSOR)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.term.lock().mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Paste text (wrapped in bracketed-paste markers when the app asked for them).
    pub fn paste(&self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\n', "\r");
        if self.bracketed_paste() {
            self.write(format!("\x1b[200~{text}\x1b[201~").into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    /// The visible screen as styled runs. With `show_cursor`, the cursor cell is inverted.
    pub fn snapshot(&self, show_cursor: bool) -> Snapshot {
        self.snapshot_with(show_cursor, None)
    }

    /// Like `snapshot`, highlighting a text selection.
    pub fn snapshot_with(&self, show_cursor: bool, selection: Option<Selection>) -> Snapshot {
        let term = self.term.lock();
        let content = term.renderable_content();
        let (cols, rows) = (self.cols, self.rows);
        let offset = content.display_offset as i32;

        #[derive(Clone)]
        struct Cell {
            c: char,
            fg: u32,
            bg: Option<u32>,
            bold: bool,
            underline: bool,
        }
        let blank = Cell {
            c: ' ',
            fg: DEFAULT_FG,
            bg: None,
            bold: false,
            underline: false,
        };
        let mut grid = vec![vec![blank; cols]; rows];

        for item in content.display_iter {
            let row = item.point.line.0 + offset;
            let col = item.point.column.0;
            if row < 0 || row as usize >= rows || col >= cols {
                continue;
            }
            let cell = item.cell;
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = resolve(cell.fg, content.colors);
            let mut bg = resolve(cell.bg, content.colors);
            if cell.flags.contains(Flags::INVERSE) {
                let f = fg.unwrap_or(DEFAULT_FG);
                let b = bg.unwrap_or(DEFAULT_BG);
                fg = Some(b);
                bg = Some(f);
            }
            let mut fgv = fg.unwrap_or(DEFAULT_FG);
            if cell.flags.contains(Flags::DIM) {
                fgv = dim(fgv);
            }
            grid[row as usize][col] = Cell {
                c: if cell.flags.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    cell.c
                },
                fg: fgv,
                bg,
                bold: cell.flags.intersects(Flags::BOLD),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            };
        }

        if let Some(sel) = selection {
            let ((r0, c0), (r1, c1)) = sel.ordered();
            for (r, row) in grid.iter_mut().enumerate().take(r1 + 1).skip(r0) {
                let from = if r == r0 { c0 } else { 0 };
                let to = if r == r1 { c1 } else { cols.saturating_sub(1) };
                for cell in row.iter_mut().take(to + 1).skip(from) {
                    cell.bg = Some(SELECTION_BG);
                    if cell.fg == SELECTION_BG {
                        cell.fg = DEFAULT_FG;
                    }
                }
            }
        }

        let mut cursor = None;
        let hide = !term.mode().contains(TermMode::SHOW_CURSOR)
            || content.cursor.shape == CursorShape::Hidden;
        if !hide {
            let row = content.cursor.point.line.0 + offset;
            let col = content.cursor.point.column.0;
            if row >= 0 && (row as usize) < rows && col < cols {
                cursor = Some((row as usize, col));
                if show_cursor {
                    let c = &mut grid[row as usize][col];
                    let (f, b) = (c.fg, c.bg.unwrap_or(DEFAULT_BG));
                    c.fg = b;
                    c.bg = Some(f);
                }
            }
        }

        let lines = grid
            .into_iter()
            .map(|row| {
                let mut runs: Vec<Run> = Vec::new();
                for c in row {
                    match runs.last_mut() {
                        Some(r)
                            if r.fg == c.fg
                                && r.bg == c.bg
                                && r.bold == c.bold
                                && r.underline == c.underline =>
                        {
                            r.text.push(c.c)
                        }
                        _ => runs.push(Run {
                            text: c.c.to_string(),
                            fg: c.fg,
                            bg: c.bg,
                            bold: c.bold,
                            underline: c.underline,
                        }),
                    }
                }
                runs
            })
            .collect();
        Snapshot {
            cols,
            rows,
            lines,
            display_offset: content.display_offset,
            cursor,
        }
    }

    /// The text under `sel` (trailing blanks trimmed on each row).
    pub fn selected_text(&self, sel: Selection) -> String {
        let snap = self.snapshot(false);
        let ((r0, c0), (r1, c1)) = sel.ordered();
        let mut out = Vec::new();
        for (r, line) in snap.lines.iter().enumerate().take(r1 + 1).skip(r0) {
            let row: Vec<char> = line.iter().flat_map(|run| run.text.chars()).collect();
            let from = if r == r0 { c0 } else { 0 };
            let to = if r == r1 {
                (c1 + 1).min(row.len())
            } else {
                row.len()
            };
            let text: String = row.get(from..to.max(from)).unwrap_or(&[]).iter().collect();
            out.push(text.trim_end().to_string());
        }
        out.join(
            "
",
        )
    }

    /// Plain text of the visible screen (for tests and copy).
    pub fn screen_text(&self) -> String {
        self.snapshot(false)
            .lines
            .iter()
            .map(|runs| {
                runs.iter()
                    .map(|r| r.text.as_str())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

/// Bytes to send to the shell for a key press, or `None` for keys the terminal ignores.
/// `key` is the GPUI key name (`"enter"`, `"a"`, `"f5"` ...), `key_char` the text it types.
pub fn encode_key(
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    // xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let csi = |final_byte: char| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if modifier > 1 {
            format!("\x1b[{n};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let arrow = |c: char| -> Vec<u8> {
        if app_cursor && modifier == 1 {
            format!("\x1bO{c}").into_bytes()
        } else {
            csi(c)
        }
    };
    let out = match key {
        "enter" => b"\r".to_vec(),
        "tab" if shift => b"\x1b[Z".to_vec(),
        "tab" => b"\t".to_vec(),
        "backspace" => {
            if alt {
                b"\x1b\x7f".to_vec()
            } else {
                b"\x7f".to_vec()
            }
        }
        "escape" => b"\x1b".to_vec(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => csi('H'),
        "end" => csi('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => {
            if ctrl {
                // Ctrl+letter and a few punctuation keys are control bytes.
                let c = key.chars().next().filter(|_| key.chars().count() == 1)?;
                let b = match c {
                    'a'..='z' => c as u8 - b'a' + 1,
                    ' ' | '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '7' | '-' => 0x1f,
                    _ => return None,
                };
                return Some(if alt { vec![0x1b, b] } else { vec![b] });
            }
            let text = key_char.filter(|t| !t.is_empty())?;
            let mut v = Vec::new();
            if alt {
                v.push(0x1b);
            }
            v.extend_from_slice(text.as_bytes());
            return Some(v);
        }
    };
    Some(
        if alt && !matches!(key, "backspace") && out.first() != Some(&0x1b) {
            let mut v = vec![0x1b];
            v.extend(out);
            v
        } else {
            out
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn plain_keys_and_enter() {
        assert_eq!(
            encode_key("a", Some("a"), false, false, false, false).unwrap(),
            b"a"
        );
        assert_eq!(
            encode_key("a", Some("A"), false, false, true, false).unwrap(),
            b"A"
        );
        assert_eq!(
            encode_key("enter", None, false, false, false, false).unwrap(),
            b"\r"
        );
        assert_eq!(
            encode_key("backspace", None, false, false, false, false).unwrap(),
            b"\x7f"
        );
        assert_eq!(
            encode_key("é", Some("é"), false, false, false, false).unwrap(),
            "é".as_bytes()
        );
        assert_eq!(encode_key("shift", None, false, false, true, false), None);
    }

    #[test]
    fn control_and_alt() {
        assert_eq!(
            encode_key("c", Some("c"), true, false, false, false).unwrap(),
            vec![3]
        );
        assert_eq!(
            encode_key("d", Some("d"), true, false, false, false).unwrap(),
            vec![4]
        );
        assert_eq!(
            encode_key("l", Some("l"), true, false, false, false).unwrap(),
            vec![12]
        );
        assert_eq!(
            encode_key("x", Some("x"), false, true, false, false).unwrap(),
            b"\x1bx"
        );
        assert_eq!(
            encode_key("c", Some("c"), true, true, false, false).unwrap(),
            vec![0x1b, 3]
        );
        assert_eq!(encode_key("1", Some("1"), true, false, false, false), None);
    }

    #[test]
    fn arrows_and_navigation() {
        assert_eq!(
            encode_key("up", None, false, false, false, false).unwrap(),
            b"\x1b[A"
        );
        assert_eq!(
            encode_key("up", None, false, false, false, true).unwrap(),
            b"\x1bOA"
        );
        assert_eq!(
            encode_key("left", None, true, false, false, false).unwrap(),
            b"\x1b[1;5D"
        );
        assert_eq!(
            encode_key("right", None, false, false, true, true).unwrap(),
            b"\x1b[1;2C"
        );
        assert_eq!(
            encode_key("home", None, false, false, false, false).unwrap(),
            b"\x1b[H"
        );
        assert_eq!(
            encode_key("delete", None, false, false, false, false).unwrap(),
            b"\x1b[3~"
        );
        assert_eq!(
            encode_key("pageup", None, false, false, false, false).unwrap(),
            b"\x1b[5~"
        );
        assert_eq!(
            encode_key("tab", None, false, false, true, false).unwrap(),
            b"\x1b[Z"
        );
        assert_eq!(
            encode_key("f5", None, false, false, false, false).unwrap(),
            b"\x1b[15~"
        );
        assert_eq!(
            encode_key("f1", None, false, false, false, false).unwrap(),
            b"\x1bOP"
        );
    }

    #[test]
    fn selection_ordering() {
        let s = Selection {
            start: (3, 5),
            end: (1, 2),
        };
        assert_eq!(s.ordered(), ((1, 2), (3, 5)));
        let s = Selection {
            start: (1, 2),
            end: (1, 2),
        };
        assert_eq!(s.ordered(), ((1, 2), (1, 2)));
    }

    #[test]
    fn palette_colors() {
        assert_eq!(indexed_color(1), 0xf38ba8);
        assert_eq!(indexed_color(16), 0x000000);
        assert_eq!(indexed_color(231), 0xffffff);
        assert_eq!(indexed_color(196), 0xff0000);
        assert_eq!(indexed_color(232), 0x080808);
        assert_eq!(indexed_color(255), 0xeeeeee);
    }

    /// Runs a real command through ConPTY and reads it back from the emulator.
    #[test]
    fn runs_a_command_and_renders_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let (cmd, args): (String, Vec<String>) = if cfg!(windows) {
            (
                "cmd.exe".into(),
                vec!["/c".into(), "echo cairn-ok && cd".into()],
            )
        } else {
            ("sh".into(), vec!["-c".into(), "echo cairn-ok; pwd".into()])
        };
        let t = Terminal::spawn(
            SpawnOptions {
                shell: Some(cmd),
                args,
                cwd: dir.path().to_path_buf(),
                cols: 80,
                rows: 10,
                cell_width: 8,
                cell_height: 16,
            },
            Arc::new(|| {}),
        )
        .expect("spawn shell");
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut text = String::new();
        while Instant::now() < deadline {
            text = t.screen_text();
            if text.contains("cairn-ok") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(text.contains("cairn-ok"), "screen was:\n{text}");
        assert_eq!(t.size(), (80, 10));
        // Select the row holding the echoed text and read it back; check it is highlighted.
        let row = t
            .screen_text()
            .lines()
            .position(|l| l.contains("cairn-ok"))
            .expect("row with output");
        let sel = Selection {
            start: (row, 0),
            end: (row, 79),
        };
        assert_eq!(t.selected_text(sel), "cairn-ok");
        let snap = t.snapshot_with(false, Some(sel));
        assert!(snap.lines[row].iter().all(|r| r.bg == Some(SELECTION_BG)));
        // A resize is accepted and reflected.
        let mut t = t;
        t.resize(100, 20, 8, 16);
        assert_eq!(t.size(), (100, 20));
        assert_eq!(t.snapshot(false).rows, 20);
    }
}
