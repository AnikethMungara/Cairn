//! Rendering.

use std::fs;
use std::path::{Path, PathBuf};

use gpui::{
    div, font, prelude::*, px, rgb, uniform_list, AnyElement, App, Context, FocusHandle, Focusable,
    MouseButton, ScrollEvent, SharedString, Window,
};

use crate::app::*;
use crate::ui::*;

const TAB_H: f32 = 32.0;
const RESULT_ROW_H: f32 = 20.0;

struct TreeRow {
    path: PathBuf,
    name: String,
    depth: usize,
    is_dir: bool,
}

fn walk(app: &Cairn, dir: &Path, depth: usize, out: &mut Vec<TreeRow>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| {
        (
            !e.path().is_dir(),
            e.file_name().to_string_lossy().to_lowercase(),
        )
    });
    for e in entries {
        let path = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let is_dir = path.is_dir();
        if is_dir && SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        out.push(TreeRow {
            path: path.clone(),
            name,
            depth,
            is_dir,
        });
        if is_dir && app.expanded.contains(&path) {
            walk(app, &path, depth + 1, out);
        }
    }
}

/// Floating label shown while dragging a tab.
struct TabGhost(String);

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(4.0))
            .bg(rgb(SURFACE))
            .border_1()
            .border_color(rgb(ACCENT))
            .rounded_sm()
            .text_sm()
            .text_color(rgb(FG))
            .child(self.0.clone())
    }
}

impl Focusable for Cairn {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

pub(crate) fn small_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(6.0))
        .h(px(20.0))
        .flex()
        .items_center()
        .rounded_sm()
        .text_xs()
        .cursor_pointer()
        .text_color(rgb(SUBTLE))
        .hover(|d| d.bg(rgb(HOVER)))
        .child(label)
}

pub(crate) fn toggle_button(
    id: &'static str,
    label: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(5.0))
        .h(px(20.0))
        .flex()
        .items_center()
        .rounded_sm()
        .text_xs()
        .cursor_pointer()
        .when(on, |d| d.bg(rgb(SURFACE)).text_color(rgb(ACCENT)))
        .when(!on, |d| d.text_color(rgb(SUBTLE)))
        .hover(|d| d.bg(rgb(HOVER)))
        .child(label)
}

impl Cairn {
    fn render_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = Vec::new();
        walk(self, &self.root, 0, &mut rows);
        let active_path = self
            .active_doc_id()
            .and_then(|i| self.doc(i))
            .and_then(|d| d.path.clone());
        let items = rows.into_iter().enumerate().map(|(i, row)| {
            let path = row.path.clone();
            let menu_path = row.path.clone();
            let is_dir = row.is_dir;
            let active = active_path.as_ref() == Some(&row.path);
            let selected = self.explorer_sel.as_ref() == Some(&row.path);
            let label = if row.is_dir {
                let open = self.expanded.contains(&row.path);
                format!("{} {}", if open { "v" } else { ">" }, row.name)
            } else {
                format!("  {}", row.name)
            };
            div()
                .id(("row", i))
                .pl(px(8.0 + 12.0 * row.depth as f32))
                .py(px(2.0))
                .text_sm()
                .text_color(rgb(if is_dir { 0xa6adc8 } else { FG }))
                .when(active, |d| d.bg(rgb(SURFACE)))
                .when(selected && !active, |d| d.bg(rgb(HOVER)))
                .hover(|d| d.bg(rgb(HOVER)))
                .child(label)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        this.explorer_sel = Some(menu_path.clone());
                        this.context_menu = Some((
                            f32::from(ev.position.x),
                            f32::from(ev.position.y),
                            menu_path.clone(),
                        ));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.explorer_sel = Some(path.clone());
                    if is_dir {
                        if !this.expanded.remove(&path) {
                            this.expanded.insert(path.clone());
                        }
                    } else {
                        this.open_path(path.clone(), window);
                        window.focus(&this.focus, cx);
                    }
                    cx.notify();
                }))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child(format!(
                        "EXPLORER · {}",
                        self.root
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .px(px(4.0))
                    .pb(px(4.0))
                    .child(
                        small_button("ex-new-file", "New File").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.explorer_new(false);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        small_button("ex-new-folder", "New Folder").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.explorer_new(true);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .id("explorer")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(items),
            )
            .into_any_element()
    }

    fn render_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.search;

        let list = uniform_list(
            "search-results",
            s.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _w, cx| {
                let mut out: Vec<AnyElement> = Vec::new();
                for ri in range {
                    let Some(row) = this.search.rows.get(ri).cloned() else {
                        continue;
                    };
                    match row {
                        ResRow::Header { path, count } => out.push(
                            div()
                                .h(px(RESULT_ROW_H))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .text_xs()
                                .text_color(rgb(SUBTLE))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(format!("{} ({count})", rel(&this.root, &path)))
                                .into_any_element(),
                        ),
                        ResRow::Item(idx) => {
                            let Some(m) = this.search.results.get(idx) else {
                                continue;
                            };
                            let (p, line, sc, ec) =
                                (m.path.clone(), m.line, m.start_col, m.end_col);
                            // Line without leading indentation, with the match highlighted.
                            let lead = m
                                .line_text
                                .chars()
                                .take_while(|c| c.is_whitespace())
                                .count();
                            let chars: Vec<char> =
                                m.line_text.chars().skip(lead).take(80).collect();
                            let ms = sc.saturating_sub(lead).min(chars.len());
                            let me = ec.saturating_sub(lead).min(chars.len());
                            let before: String = chars[..ms].iter().collect();
                            let hit: String = chars[ms..me].iter().collect();
                            let after: String = chars[me..].iter().collect();
                            out.push(
                                div()
                                    .id(("hit", idx))
                                    .h(px(RESULT_ROW_H))
                                    .pl(px(16.0))
                                    .pr(px(8.0))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .text_xs()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .hover(|d| d.bg(rgb(HOVER)))
                                    .child(format!("{:>4}  {before}", line + 1))
                                    .child(
                                        div().text_color(rgb(ACCENT)).bg(rgb(MATCH_BG)).child(hit),
                                    )
                                    .child(after)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_at(p.clone(), line, sc, ec, window);
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                }
                out
            }),
        )
        .flex_1();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child("SEARCH"),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("search-query")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_target = Focus::SearchQuery;
                                    window.focus(&this.focus, cx);
                                    cx.notify();
                                }),
                            )
                            .child(input_box(
                                &s.query,
                                self.focus_target == Focus::SearchQuery,
                                "Find (Enter to search)",
                            )),
                    )
                    .child(
                        div()
                            .id("search-replace")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_target = Focus::SearchReplace;
                                    window.focus(&this.focus, cx);
                                    cx.notify();
                                }),
                            )
                            .child(input_box(
                                &s.replace,
                                self.focus_target == Focus::SearchReplace,
                                "Replace (Enter to replace all)",
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1()
                            .child(
                                toggle_button("opt-case", "Aa", s.opts.case_sensitive).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.search.opts.case_sensitive =
                                            !this.search.opts.case_sensitive;
                                        this.run_search(cx);
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(toggle_button("opt-word", "ab", s.opts.whole_word).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.search.opts.whole_word = !this.search.opts.whole_word;
                                    this.run_search(cx);
                                    cx.notify();
                                }),
                            ))
                            .child(toggle_button("opt-regex", ".*", s.opts.regex).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.search.opts.regex = !this.search.opts.regex;
                                    this.run_search(cx);
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_xs()
                    .text_color(rgb(if s.armed { 0xf9e2af } else { SUBTLE }))
                    .child(s.message.clone()),
            )
            .child(list)
            .into_any_element()
    }

    fn render_tabs(&self, pane_idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let pane = &self.panes[pane_idx];
        let focused = pane_idx == self.focused_pane;
        let tabs = pane.tabs.iter().enumerate().map(|(ti, &doc_id)| {
            let active = ti == pane.active;
            let (title, dirty, conflict) = self
                .doc(doc_id)
                .map(|d| (d.title(), d.buffer.is_modified(), d.conflict))
                .unwrap_or_else(|| ("?".into(), false, false));
            let tab_title = title.clone();
            div()
                .id(("tab", pane_idx * 1000 + ti))
                .h_full()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pl(px(12.0))
                .pr(px(6.0))
                .text_sm()
                .cursor_pointer()
                .border_r_1()
                .border_color(rgb(CRUST))
                .when(active, |d| {
                    d.bg(rgb(BASE))
                        .text_color(rgb(FG))
                        .border_t_2()
                        .border_color(rgb(if focused { ACCENT } else { DIM }))
                })
                .when(!active, |d| {
                    d.bg(rgb(MANTLE))
                        .text_color(rgb(SUBTLE))
                        .hover(|d| d.bg(rgb(HOVER)))
                })
                .child(if conflict {
                    format!("⚠ {title}")
                } else {
                    title
                })
                .child(
                    div()
                        .id(("tab-close", pane_idx * 1000 + ti))
                        .w(px(16.0))
                        .h(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .text_xs()
                        .hover(|d| d.bg(rgb(SURFACE)))
                        .child(if dirty { "●" } else { "×" })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_tab(pane_idx, ti, false);
                            this.update_title(window);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focused_pane = pane_idx;
                    this.panes[pane_idx].active = ti;
                    this.update_title(window);
                    cx.notify();
                }))
                .on_drag(
                    TabDrag {
                        pane: pane_idx,
                        tab: ti,
                        title: tab_title,
                    },
                    |d: &TabDrag, _pos, _w, cx| cx.new(|_| TabGhost(d.title.clone())),
                )
                .drag_over::<TabDrag>(|d, _, _, _| d.bg(rgb(SURFACE)))
                .on_drop(cx.listener(move |this, d: &TabDrag, window, cx| {
                    this.move_tab(d.pane, d.tab, pane_idx, ti);
                    this.update_title(window);
                    cx.notify();
                }))
        });
        div()
            .h(px(TAB_H))
            .flex_none()
            .flex()
            .flex_row()
            .bg(rgb(MANTLE))
            .overflow_hidden()
            .children(tabs)
            .child(
                // Drop zone after the last tab: move a dragged tab to the end.
                div()
                    .id(("tab-end", pane_idx))
                    .flex_1()
                    .h_full()
                    .drag_over::<TabDrag>(|d, _, _, _| d.bg(rgb(SURFACE)))
                    .on_drop(cx.listener(move |this, d: &TabDrag, window, cx| {
                        let end = this.panes[pane_idx].tabs.len();
                        let to = if d.pane == pane_idx {
                            end.saturating_sub(1)
                        } else {
                            end
                        };
                        this.move_tab(d.pane, d.tab, pane_idx, to);
                        this.update_title(window);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_pane(
        &self,
        pane_idx: usize,
        row_in_col: usize,
        height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = &self.panes[pane_idx];
        let doc_id = pane.active_doc();
        let focused = pane_idx == self.focused_pane;
        let line_h = self.settings.line_height();
        let font_px = self.settings.font_size;

        let body: AnyElement = match doc_id.and_then(|d| self.doc(d).map(|doc| (d, doc))) {
            Some((doc_id, doc)) => div()
                .id(("body", pane_idx))
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _w, cx| {
                    let d = ev.delta.pixel_delta(px(line_h));
                    this.on_hscroll(pane_idx, f32::from(d.x), cx);
                }))
                .child(
                    uniform_list(
                        ("lines", pane_idx),
                        if self.wrapping(pane_idx) { pane.wrap.rows.len() } else { doc.buffer.line_count() },
                        cx.processor(move |this, range: std::ops::Range<usize>, _w, cx| {
                            let focus_target = this.focus_target;
                            let focused_pane = this.focused_pane;
                            let hscroll = this.panes.get(pane_idx).map_or(0, |p| p.hscroll);
                            let vis = this.vis_cols(pane_idx) + 2;
                            let wrapping = this.wrapping(pane_idx);
                            // (line, first col, end col) for each visual row in view.
                            let rows: Vec<(usize, usize, usize)> = if wrapping {
                                let w = &this.panes[pane_idx].wrap;
                                range.clone().filter_map(|r| w.rows.get(r).copied()).collect()
                            } else {
                                range.clone().map(|i| (i, hscroll, usize::MAX)).collect()
                            };
                            let Some(doc) = this.doc(doc_id) else {
                                return Vec::new();
                            };
                            let (cur_line, cur_col) = doc.buffer.cursor_line_col();
                            let show_caret =
                                pane_idx == focused_pane && focus_target == Focus::Editor;
                            let empty = Vec::new();
                            let mut items = Vec::new();
                            let finding = this.find.open
                                && pane_idx == focused_pane
                                && this.find.doc == Some(doc_id);
                            for (k_row, (i, start, end)) in rows.into_iter().enumerate() {
                                let row_id = range.start + k_row;
                                let text = doc.buffer.line(i);
                                let line_len = text.chars().count();
                                let spans = doc.spans.get(i).unwrap_or(&empty);
                                let caret = (show_caret && i == cur_line)
                                    .then_some(cur_col)
                                    .filter(|&c| {
                                        !wrapping || (c >= start && (c < end || (c == end && end >= line_len)))
                                    });
                                let marks: Vec<Mark> = if finding {
                                    let ms = &this.find.matches;
                                    let first = ms.partition_point(|m| m.line < i);
                                    ms[first..]
                                        .iter()
                                        .enumerate()
                                        .take_while(|(_, m)| m.line == i)
                                        .map(|(k, m)| {
                                            (
                                                m.start_col,
                                                m.end_col,
                                                this.find.current == Some(first + k),
                                            )
                                        })
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                let width = if wrapping { end - start } else { vis };
                                let v = window_line(
                                    &text,
                                    spans,
                                    line_selection(&doc.buffer, i),
                                    &marks,
                                    caret,
                                    start,
                                    width,
                                );
                                let pieces =
                                    line_pieces(&v.text, &v.spans, v.sel, &v.marks, v.caret);
                                let gutter = if wrapping && start > 0 { String::new() } else { format!("{}", i + 1) };
                                items.push(
                                    div()
                                        .id(("line", pane_idx * 10_000_000 + row_id))
                                        .flex()
                                        .flex_row()
                                        .h(px(line_h))
                                        .items_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, ev, window, cx| {
                                                this.on_line_down(
                                                    pane_idx, doc_id, i, start, end, ev, window, cx,
                                                )
                                            }),
                                        )
                                        .on_mouse_move(cx.listener(move |this, ev, _w, cx| {
                                            this.on_line_drag(pane_idx, doc_id, i, start, end, ev, cx)
                                        }))
                                        .child(
                                            div()
                                                .w(px(GUTTER_W))
                                                .flex_none()
                                                .pr(px(12.0))
                                                .flex()
                                                .justify_end()
                                                .text_color(rgb(if i == cur_line {
                                                    FG
                                                } else {
                                                    DIM
                                                }))
                                                .child(gutter),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .whitespace_nowrap()
                                                .children(pieces),
                                        ),
                                );
                            }
                            items
                        }),
                    )
                    .track_scroll(&pane.scroll)
                    .size_full()
                    .text_size(px(font_px)),
                )
                .into_any_element(),
            None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(DIM))
                .child("Ctrl+P: go to file   ·   Ctrl+Shift+P: commands   ·   Ctrl+Shift+F: search   ·   Ctrl+N: new file")
                .into_any_element(),
        };

        div()
            .id(("pane", pane_idx))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .when(row_in_col > 0, |d| d.border_t_1().border_color(rgb(CRUST)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if this.focused_pane != pane_idx {
                        this.focused_pane = pane_idx;
                        this.update_title(window);
                        cx.notify();
                    }
                }),
            )
            .child(self.render_tabs(pane_idx, cx))
            .when(!focused, |d| d.opacity(0.92))
            .children((focused && self.find.open).then(|| self.render_find_bar(cx)))
            .child(body)
            .into_any_element()
    }

    fn render_find_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let f = &self.find;
        let find_focused = self.focus_target == Focus::Find;
        let repl_focused = self.focus_target == Focus::FindReplace;
        let status = if let Some(e) = &f.error {
            let short: String = e.lines().next().unwrap_or("").chars().take(40).collect();
            (short, 0xf38ba8)
        } else if f.input.line(0).is_empty() {
            (String::new(), SUBTLE)
        } else if f.matches.is_empty() {
            ("No results".to_string(), 0xf38ba8)
        } else {
            (
                format!("{} of {}", f.current.map_or(0, |c| c + 1), f.matches.len()),
                SUBTLE,
            )
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .w(px(22.0))
                .h(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .text_xs()
                .cursor_pointer()
                .text_color(rgb(SUBTLE))
                .hover(|d| d.bg(rgb(HOVER)))
                .child(label)
        };
        let row1 = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(
                button("find-chevron", if f.show_replace { "▾" } else { "▸" }).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.find.show_replace = !this.find.show_replace;
                        cx.notify();
                    }),
                ),
            )
            .child(
                div()
                    .id("find-input")
                    .w(px(260.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.focus_target = Focus::Find;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }),
                    )
                    .child(input_box(&f.input, find_focused, "Find")),
            )
            .child(
                div()
                    .w(px(76.0))
                    .text_xs()
                    .text_color(rgb(status.1))
                    .child(status.0),
            )
            .child(
                toggle_button("find-case", "Aa", f.opts.case_sensitive).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.find.opts.case_sensitive = !this.find.opts.case_sensitive;
                        this.refind(true);
                        cx.notify();
                    },
                )),
            )
            .child(
                toggle_button("find-word", "ab", f.opts.whole_word).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.find.opts.whole_word = !this.find.opts.whole_word;
                        this.refind(true);
                        cx.notify();
                    },
                )),
            )
            .child(
                toggle_button("find-regex", ".*", f.opts.regex).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.find.opts.regex = !this.find.opts.regex;
                        this.refind(true);
                        cx.notify();
                    },
                )),
            )
            .child(
                button("find-prev", "▲").on_click(cx.listener(|this, _, _, cx| {
                    this.find_step(false);
                    cx.notify();
                })),
            )
            .child(
                button("find-next", "▼").on_click(cx.listener(|this, _, _, cx| {
                    this.find_step(true);
                    cx.notify();
                })),
            )
            .child(
                button("find-close", "×").on_click(cx.listener(|this, _, _, cx| {
                    this.close_find();
                    cx.notify();
                })),
            );
        let row2 = f.show_replace.then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(div().w(px(22.0)))
                .child(
                    div()
                        .id("replace-input")
                        .w(px(260.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.focus_target = Focus::FindReplace;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }),
                        )
                        .child(input_box(&f.replace, repl_focused, "Replace")),
                )
                .child(small_button("replace-one", "Replace").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.replace_current();
                        cx.notify();
                    },
                )))
                .child(small_button("replace-all", "All").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.replace_all_in_file();
                        cx.notify();
                    },
                )))
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px(px(8.0))
            .py(px(4.0))
            .bg(rgb(MANTLE))
            .border_t_1()
            .border_color(rgb(CRUST))
            .child(row1)
            .children(row2)
            .into_any_element()
    }

    fn render_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        if p.kind == PaletteKind::Prompt {
            let text_prompt = matches!(
                p.prompt,
                Some(
                    PromptKind::NewFile(_)
                        | PromptKind::NewFolder(_)
                        | PromptKind::Rename(_)
                        | PromptKind::NewBranch
                        | PromptKind::ApiKey
                )
            );
            return Some(
                div()
                    .absolute()
                    .top(px(48.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w(px(620.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p(px(8.0))
                            .bg(rgb(MANTLE))
                            .border_1()
                            .border_color(rgb(SURFACE))
                            .rounded_md()
                            .shadow_lg()
                            .child(div().text_sm().child(p.title.clone()))
                            .when(text_prompt, |d| {
                                if matches!(p.prompt, Some(PromptKind::ApiKey)) {
                                    // Show bullets, never the key.
                                    let dots =
                                        buffer::Buffer::from_text(&"•".repeat(p.input.len_chars()));
                                    d.child(input_box(&dots, true, ""))
                                } else {
                                    d.child(input_box(&p.input, true, ""))
                                }
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(DIM))
                                    .child("Enter to confirm  ·  Esc to cancel"),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let placeholder = match p.kind {
            PaletteKind::Commands => "Type a command...",
            _ => "Go to file...",
        };
        let items = p
            .entries
            .iter()
            .enumerate()
            .skip(p.top)
            .take(PALETTE_ROWS)
            .map(|(i, e)| {
                let selected = i == p.selected;
                div()
                    .id(("pal", i))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .gap_4()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_sm()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(rgb(SURFACE)))
                    .hover(|d| d.bg(rgb(HOVER)))
                    .child(div().whitespace_nowrap().child(e.label.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(e.hint.clone()),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.accept_palette(i, window, cx)),
                    )
            });
        Some(
            div()
                .absolute()
                .top(px(48.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(620.0))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p(px(6.0))
                        .bg(rgb(MANTLE))
                        .border_1()
                        .border_color(rgb(SURFACE))
                        .rounded_md()
                        .shadow_lg()
                        .child(input_box(&p.input, true, placeholder))
                        .child(div().flex().flex_col().children(items))
                        .when(p.entries.len() > PALETTE_ROWS, |d| {
                            d.child(
                                div()
                                    .px(px(10.0))
                                    .text_xs()
                                    .text_color(rgb(DIM))
                                    .child(format!("{} of {}", p.selected + 1, p.entries.len())),
                            )
                        })
                        .when(p.entries.is_empty(), |d| {
                            d.child(
                                div()
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .text_sm()
                                    .text_color(rgb(DIM))
                                    .child("No matches"),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_context_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (x, y, _) = self.context_menu.as_ref()?;
        let item = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px(px(12.0))
                .py(px(4.0))
                .text_sm()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(SURFACE)))
                .child(label)
        };
        Some(
            div()
                .absolute()
                .left(px(*x))
                .top(px(*y))
                .w(px(180.0))
                .flex()
                .flex_col()
                .py(px(4.0))
                .bg(rgb(MANTLE))
                .border_1()
                .border_color(rgb(SURFACE))
                .rounded_md()
                .shadow_lg()
                .child(item("cm-new-file", "New File...").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.explorer_new(false);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ))
                .child(item("cm-new-folder", "New Folder...").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.explorer_new(true);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ))
                .child(item("cm-rename", "Rename...").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.explorer_rename();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ))
                .child(item("cm-delete", "Delete (Recycle Bin)").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        this.explorer_delete();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        )
    }
}

impl Render for Cairn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Monospace advance (for mouse hit-testing).
        let family: SharedString = self.settings.font_family.clone().into();
        let ts = window.text_system();
        let fid = ts.resolve_font(&font(family.clone()));
        if let Ok(adv) = ts.advance(fid, px(self.settings.font_size), 'm') {
            self.char_w = f32::from(adv.width);
        }

        // Window title follows the active document.
        let title = match self.active_doc_id().and_then(|i| self.doc(i)) {
            Some(d) => format!("{} — Cairn", d.title()),
            None => "Cairn".to_string(),
        };
        if title != self.last_title {
            window.set_window_title(&title);
            self.last_title = title;
        }

        // Layout: sidebar | divider | columns separated by dividers; rows stacked in a column.
        self.normalize_layout();
        let cols = self.columns();
        let vp = window.viewport_size();
        let total_w = f32::from(vp.width);
        let term_total = if self.term_visible && !self.terminals.is_empty() {
            self.term_h + DIVIDER
        } else {
            0.0
        };
        let total_h = f32::from(vp.height) - STATUS_H - term_total;
        let side_total = if self.sidebar_visible {
            self.sidebar_w + DIVIDER
        } else {
            0.0
        };
        let avail_w = (total_w - side_total - DIVIDER * (cols.len() as f32 - 1.0)).max(100.0);
        let n = self.panes.len();
        self.pane_left = vec![side_total; n];
        let mut layout = Layout {
            total_w,
            viewport_h: f32::from(vp.height),
            avail_w,
            avail_h: total_h,
            col_left: Vec::new(),
            pane_w: vec![avail_w; n],
        };
        let mut x = side_total;
        for (ci, col) in cols.iter().enumerate() {
            let w = self.col_fracs[ci] * avail_w;
            layout.col_left.push(x);
            for &pi in col {
                self.pane_left[pi] = x;
                layout.pane_w[pi] = w;
            }
            x += w + DIVIDER;
        }
        self.layout = layout;
        for pi in 0..self.panes.len() {
            self.ensure_wrap(pi);
        }

        if self.find.open && self.find.doc != self.active_doc_id() {
            self.refind(false);
        }
        self.schedule_status_expiry(cx);
        self.sync_terminal_size();
        let terminal_dock = self.render_terminal_dock(cx);

        let sidebar = self.sidebar_visible.then(|| {
            div()
                .w(px(self.sidebar_w))
                .h_full()
                .flex_none()
                .bg(rgb(MANTLE))
                .overflow_hidden()
                .child(match self.sidebar {
                    SidebarKind::Explorer => self.render_explorer(cx),
                    SidebarKind::Search => self.render_search(cx),
                    SidebarKind::Git => self.render_git(cx),
                    SidebarKind::Agent => self.render_agent(cx),
                })
        });
        let sidebar_divider = self.sidebar_visible.then(|| {
            div()
                .id("div-sidebar")
                .w(px(DIVIDER))
                .h_full()
                .flex_none()
                .bg(rgb(CRUST))
                .cursor_col_resize()
                .hover(|d| d.bg(rgb(ACCENT)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.drag = Some(DragKind::Sidebar);
                        cx.stop_propagation();
                    }),
                )
        });

        let mut columns: Vec<AnyElement> = Vec::new();
        for (ci, col) in cols.iter().enumerate() {
            if ci > 0 {
                columns.push(
                    div()
                        .id(("div-col", ci))
                        .w(px(DIVIDER))
                        .h_full()
                        .flex_none()
                        .bg(rgb(CRUST))
                        .cursor_col_resize()
                        .hover(|d| d.bg(rgb(ACCENT)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.drag = Some(DragKind::Col(ci - 1));
                                cx.stop_propagation();
                            }),
                        )
                        .into_any_element(),
                );
            }
            let rows = col.len();
            let avail_h = total_h - DIVIDER * (rows as f32 - 1.0);
            let mut stacked: Vec<AnyElement> = Vec::new();
            for (row, &pi) in col.iter().enumerate() {
                if row > 0 {
                    stacked.push(
                        div()
                            .id(("div-row", ci * 100 + row))
                            .w_full()
                            .h(px(DIVIDER))
                            .flex_none()
                            .bg(rgb(CRUST))
                            .cursor_row_resize()
                            .hover(|d| d.bg(rgb(ACCENT)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.drag = Some(DragKind::Row(ci, row - 1));
                                    cx.stop_propagation();
                                }),
                            )
                            .into_any_element(),
                    );
                }
                let h = self.panes[pi].h_frac * avail_h;
                stacked.push(self.render_pane(pi, row, h, cx));
            }
            columns.push(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(self.col_fracs[ci] * avail_w))
                    .h_full()
                    .overflow_hidden()
                    .children(stacked)
                    .into_any_element(),
            );
        }

        let (line, col) = self
            .active_doc_id()
            .and_then(|i| self.doc(i))
            .map(|d| d.buffer.cursor_line_col())
            .unwrap_or((0, 0));
        let lang_label = self
            .active_doc_id()
            .and_then(|i| self.doc(i))
            .map(|d| {
                d.lang
                    .map(|l| format!("{l:?}"))
                    .unwrap_or_else(|| "Plain Text".into())
            })
            .unwrap_or_default();

        div()
            .id("root")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev, window, cx| this.on_key(ev, window, cx)))
            .on_mouse_move(cx.listener(|this, ev, _, cx| this.on_drag_move(ev, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.context_menu.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BASE))
            .text_color(rgb(FG))
            .font_family(family)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .overflow_hidden()
                    .children(sidebar)
                    .children(sidebar_divider)
                    .children(columns),
            )
            .children(terminal_dock)
            .child(
                div()
                    .h(px(STATUS_H))
                    .flex_none()
                    .px(px(12.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .bg(rgb(CRUST))
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child(self.status.clone())
                    .child(format!("{lang_label}   Ln {}, Col {}", line + 1, col + 1)),
            )
            .children(self.render_palette(cx))
            .children(self.render_context_menu(cx))
    }
}
