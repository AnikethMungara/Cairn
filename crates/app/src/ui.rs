//! Small rendering helpers shared by the editor, tabs and input boxes.

use buffer::Buffer;
use gpui::{div, prelude::*, px, rgb, AnyElement, Rgba};
use syntax::Span;

pub const FG: u32 = 0xcdd6f4;
pub const DIM: u32 = 0x6c7086;
pub const SUBTLE: u32 = 0x9399b2;
pub const BASE: u32 = 0x1e1e2e;
pub const MANTLE: u32 = 0x181825;
pub const CRUST: u32 = 0x11111b;
pub const SURFACE: u32 = 0x313244;
pub const HOVER: u32 = 0x2a2b3c;
pub const ACCENT: u32 = 0x89b4fa;
pub const SELECTION_BG: u32 = 0x45475a;
pub const MATCH_BG: u32 = 0x4a4125;
pub const CURRENT_MATCH_BG: u32 = 0x7d6a2a;

/// A find match on one line: char columns and whether it is the current one.
pub type Mark = (usize, usize, bool);

/// Background state of a run of characters.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Back {
    None,
    Match,
    Current,
    Selected,
}

impl Back {
    fn color(self) -> Option<u32> {
        match self {
            Back::None => None,
            Back::Match => Some(MATCH_BG),
            Back::Current => Some(CURRENT_MATCH_BG),
            Back::Selected => Some(SELECTION_BG),
        }
    }
}

/// Catppuccin-ish color per highlight name (index = `syntax::NAMES`).
pub fn color_for(kind: usize) -> u32 {
    match syntax::NAMES[kind] {
        "keyword" => 0xcba6f7,
        "function" | "function.method" => 0x89b4fa,
        "function.builtin" => 0x89dceb,
        "type" | "type.builtin" | "constructor" | "module" => 0xf9e2af,
        "string" | "string.special" => 0xa6e3a1,
        "escape" => 0xf5c2e7,
        "number" | "constant" | "constant.builtin" | "boolean" => 0xfab387,
        "comment" => 0x6c7086,
        "operator" | "punctuation" | "punctuation.bracket" | "punctuation.delimiter" => 0x9399b2,
        "property" | "attribute" | "label" => 0x94e2d5,
        "variable.builtin" | "variable.parameter" => 0xeba0ac,
        "tag" => 0xf38ba8,
        _ => FG,
    }
}

/// Split one line into (text, color, background) runs.
pub fn runs(
    text: &str,
    spans: &[Span],
    sel: Option<(usize, usize)>,
    marks: &[Mark],
) -> Vec<(String, u32, Back)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut color = vec![FG; n];
    for s in spans {
        let end = s.cols.end.min(n);
        if s.cols.start < end {
            color[s.cols.start..end].fill(color_for(s.kind));
        }
    }
    let mut back = vec![Back::None; n];
    for &(a, b, current) in marks {
        let b = b.min(n);
        if a < b {
            back[a..b].fill(if current { Back::Current } else { Back::Match });
        }
    }
    if let Some((a, b)) = sel {
        let b = b.min(n);
        if a < b {
            back[a..b].fill(Back::Selected);
        }
    }
    let mut out: Vec<(String, u32, Back)> = Vec::new();
    for i in 0..n {
        let (c, bg) = (color[i], back[i]);
        match out.last_mut() {
            Some((t, lc, lb)) if *lc == c && *lb == bg => t.push(chars[i]),
            _ => out.push((chars[i].to_string(), c, bg)),
        }
    }
    out
}

pub fn caret() -> AnyElement {
    div()
        .w(px(2.0))
        .h(px(16.0))
        .flex_none()
        .bg(Rgba {
            r: 0.96,
            g: 0.88,
            b: 0.86,
            a: 1.0,
        })
        .into_any_element()
}

/// Colored pieces for one line, with an optional caret at `caret_col`.
pub fn line_pieces(
    text: &str,
    spans: &[Span],
    sel: Option<(usize, usize)>,
    marks: &[Mark],
    caret_col: Option<usize>,
) -> Vec<AnyElement> {
    let mut pieces: Vec<AnyElement> = Vec::new();
    let mut pos = 0usize;
    let mut placed = false;
    let mk = |s: String, c: u32, back: Back| {
        div()
            .text_color(rgb(c))
            .when_some(back.color(), |d, bg| d.bg(rgb(bg)))
            .child(s)
            .into_any_element()
    };
    for (t, c, b) in runs(text, spans, sel, marks) {
        let len = t.chars().count();
        match caret_col {
            Some(cc) if !placed && cc >= pos && cc < pos + len => {
                let k = cc - pos;
                let a: String = t.chars().take(k).collect();
                let rest: String = t.chars().skip(k).collect();
                if !a.is_empty() {
                    pieces.push(mk(a, c, b));
                }
                pieces.push(caret());
                pieces.push(mk(rest, c, b));
                placed = true;
            }
            _ => pieces.push(mk(t, c, b)),
        }
        pos += len;
    }
    if caret_col.is_some() && !placed {
        pieces.push(caret());
    }
    pieces
}

/// Selected column range of `line` given a buffer selection, if any.
pub fn line_selection(buf: &Buffer, line: usize) -> Option<(usize, usize)> {
    let r = buf.selection()?;
    let ((sl, sc), (el, ec)) = (
        buf.offset_to_line_col(r.start),
        buf.offset_to_line_col(r.end),
    );
    if line < sl || line > el {
        return None;
    }
    let a = if line == sl { sc } else { 0 };
    let b = if line == el {
        ec
    } else {
        buf.line_len(line) + 1
    };
    Some((a, b))
}

/// A single-line input box showing `buf` (with caret when `focused`).
pub fn input_box(buf: &Buffer, focused: bool, placeholder: &str) -> gpui::Div {
    let text = buf.line(0);
    let (_, col) = buf.cursor_line_col();
    let body = div()
        .flex()
        .flex_row()
        .whitespace_nowrap()
        .overflow_hidden();
    let body = if text.is_empty() && !focused {
        body.text_color(rgb(DIM)).child(placeholder.to_string())
    } else if text.is_empty() {
        body.child(caret())
    } else {
        body.children(line_pieces(
            &text,
            &[],
            line_selection(buf, 0),
            &[],
            focused.then_some(col),
        ))
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(24.0))
        .px(px(6.0))
        .bg(rgb(CRUST))
        .border_1()
        .border_color(rgb(if focused { ACCENT } else { SURFACE }))
        .rounded_sm()
        .text_sm()
        .child(body)
}

/// One line prepared for rendering through a horizontal window.
pub struct LineView {
    pub text: String,
    pub spans: Vec<Span>,
    pub sel: Option<(usize, usize)>,
    pub marks: Vec<Mark>,
    pub caret: Option<usize>,
}

/// Clip a line to columns `hscroll..hscroll + width`, shifting spans, selection,
/// find marks and caret into the clipped coordinates.
pub fn window_line(
    text: &str,
    spans: &[Span],
    sel: Option<(usize, usize)>,
    marks: &[Mark],
    caret: Option<usize>,
    hscroll: usize,
    width: usize,
) -> LineView {
    let chars: Vec<char> = text.chars().collect();
    let start = hscroll.min(chars.len());
    let end = (hscroll + width).min(chars.len());
    let clip = |a: usize, b: usize| -> Option<(usize, usize)> {
        // Selections may extend one cell past the end (the newline).
        if b <= start || a > end {
            return None;
        }
        Some((a.saturating_sub(start), b.min(end + 1) - start))
    };
    LineView {
        text: chars[start..end].iter().collect(),
        spans: spans
            .iter()
            .filter(|s| s.cols.end > start && s.cols.start < end)
            .map(|s| Span {
                cols: s.cols.start.saturating_sub(start)..s.cols.end.min(end) - start,
                kind: s.kind,
            })
            .collect(),
        sel: sel.and_then(|(a, b)| clip(a, b)),
        marks: marks
            .iter()
            .filter_map(|&(a, b, cur)| clip(a, b).map(|(a, b)| (a, b, cur)))
            .collect(),
        caret: caret.filter(|&c| c >= start && c <= end).map(|c| c - start),
    }
}

/// A multi-line input (chat box): shows up to `max_lines` lines around the cursor.
pub fn multiline_input(
    buf: &Buffer,
    focused: bool,
    placeholder: &str,
    max_lines: usize,
) -> gpui::Div {
    let (cur_line, cur_col) = buf.cursor_line_col();
    let total = buf.line_count();
    let first = (cur_line + 1)
        .saturating_sub(max_lines)
        .min(total.saturating_sub(1));
    let empty = buf.len_chars() == 0;
    let mut rows: Vec<gpui::AnyElement> = Vec::new();
    if empty {
        rows.push(
            div()
                .flex()
                .flex_row()
                .child(if focused {
                    caret()
                } else {
                    div().into_any_element()
                })
                .child(div().text_color(rgb(DIM)).child(placeholder.to_string()))
                .into_any_element(),
        );
    } else {
        for i in first..(first + max_lines).min(total) {
            let text = buf.line(i);
            let caret_col = (focused && i == cur_line).then_some(cur_col);
            rows.push(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .min_h(px(18.0))
                    .children(line_pieces(
                        &text,
                        &[],
                        line_selection(buf, i),
                        &[],
                        caret_col,
                    ))
                    .into_any_element(),
            );
        }
    }
    div()
        .flex()
        .flex_col()
        .px(px(8.0))
        .py(px(6.0))
        .bg(rgb(CRUST))
        .border_1()
        .border_color(rgb(if focused { ACCENT } else { SURFACE }))
        .rounded_sm()
        .text_sm()
        .children(rows)
}
