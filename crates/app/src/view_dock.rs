//! Rendering for the source-control panel and the terminal dock.

use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FontWeight, MouseButton, ScrollEvent};

use crate::app::dock::TERM_TAB_H;
use crate::app::*;
use crate::ui::*;
use crate::view::{small_button, toggle_button};

const GIT_ROW_H: f32 = 22.0;
const GIT_ROW_CAP: usize = 300;

fn code_color(code: char) -> u32 {
    match code {
        'M' => 0xf9e2af,
        'A' | '?' => 0xa6e3a1,
        'D' => 0xf38ba8,
        'R' | 'C' => 0x89b4fa,
        _ => 0xfab387,
    }
}

impl Cairn {
    fn git_row(
        &self,
        id: (&'static str, usize),
        code: char,
        path: &str,
        staged: bool,
        untracked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (dir, name) = match path.rsplit_once('/') {
            Some((d, n)) => (format!("{d}/"), n.to_string()),
            None => (String::new(), path.to_string()),
        };
        let open_path = path.to_string();
        let act_path = path.to_string();
        div()
            .id(id)
            .h(px(GIT_ROW_H))
            .px(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_sm()
            .cursor_pointer()
            .hover(|d| d.bg(rgb(HOVER)))
            .child(
                div()
                    .w(px(12.0))
                    .flex_none()
                    .text_color(rgb(code_color(code)))
                    .child(if code == '?' {
                        "U".to_string()
                    } else {
                        code.to_string()
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(name)
                    .child(div().text_xs().text_color(rgb(DIM)).pl(px(6.0)).child(dir)),
            )
            .when(!staged, |d| {
                let discard_path = path.to_string();
                d.child(small_button("git-discard", "↶").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let title = if untracked {
                            format!("Delete the new file {discard_path}? This cannot be undone.")
                        } else {
                            format!(
                                "Discard your changes to {discard_path}? This cannot be undone."
                            )
                        };
                        this.open_prompt(
                            PromptKind::GitDiscard {
                                path: discard_path.clone(),
                                untracked,
                            },
                            title,
                            "",
                        );
                        cx.stop_propagation();
                        cx.notify();
                    },
                )))
            })
            .child(
                small_button(
                    if staged { "git-unstage" } else { "git-stage" },
                    if staged { "−" } else { "+" },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if staged {
                        this.git_unstage(act_path.clone(), cx);
                    } else {
                        this.git_stage(act_path.clone(), cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_diff(open_path.clone(), staged, untracked, cx);
                cx.notify();
            }))
            .into_any_element()
    }

    pub(crate) fn render_git(&self, cx: &mut Context<Self>) -> AnyElement {
        let g = &self.git;
        let header = div()
            .flex_none()
            .px(px(8.0))
            .py(px(6.0))
            .text_xs()
            .text_color(rgb(DIM))
            .child("SOURCE CONTROL");

        let Some(st) = g.status.as_ref() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(header)
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .text_sm()
                        .text_color(rgb(SUBTLE))
                        .child(if g.info.is_empty() {
                            "Loading…".to_string()
                        } else {
                            g.info.clone()
                        }),
                )
                .child(
                    div()
                        .px(px(4.0))
                        .child(
                            small_button("git-refresh0", "Refresh").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.refresh_git(cx);
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .into_any_element();
        };

        let branch_label = format!(
            "⎇ {}{}{}",
            st.branch,
            if st.ahead > 0 {
                format!("  ↑{}", st.ahead)
            } else {
                String::new()
            },
            if st.behind > 0 {
                format!("  ↓{}", st.behind)
            } else {
                String::new()
            },
        );

        let mut rows: Vec<AnyElement> = Vec::new();
        let section = |label: String, button: AnyElement| {
            div()
                .h(px(GIT_ROW_H))
                .px(px(8.0))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .text_xs()
                .text_color(rgb(SUBTLE))
                .child(label)
                .child(button)
        };
        if !st.staged.is_empty() {
            rows.push(
                section(
                    format!("STAGED CHANGES ({})", st.staged.len()),
                    small_button("git-unstage-all", "Unstage All")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_command_by_id(commands::Command::GitUnstageAll, cx);
                        }))
                        .into_any_element(),
                )
                .into_any_element(),
            );
            for (i, c) in st.staged.iter().take(GIT_ROW_CAP).enumerate() {
                rows.push(self.git_row(("staged", i), c.code, &c.path, true, false, cx));
            }
        }
        let unstaged = st.changes.len() + st.untracked.len();
        if unstaged > 0 {
            rows.push(
                section(
                    format!("CHANGES ({unstaged})"),
                    small_button("git-stage-all", "Stage All")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.run_command_by_id(commands::Command::GitStageAll, cx);
                        }))
                        .into_any_element(),
                )
                .into_any_element(),
            );
            for (i, c) in st.changes.iter().take(GIT_ROW_CAP).enumerate() {
                rows.push(self.git_row(("change", i), c.code, &c.path, false, false, cx));
            }
            for (i, p) in st.untracked.iter().take(GIT_ROW_CAP).enumerate() {
                rows.push(self.git_row(("untracked", i), '?', p, false, true, cx));
            }
        }
        if st.is_clean() {
            rows.push(
                div()
                    .px(px(8.0))
                    .py(px(8.0))
                    .text_sm()
                    .text_color(rgb(DIM))
                    .child("No changes")
                    .into_any_element(),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id("git-branch")
                    .flex_none()
                    .mx(px(8.0))
                    .mb(px(4.0))
                    .px(px(6.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .text_sm()
                    .cursor_pointer()
                    .bg(rgb(SURFACE))
                    .hover(|d| d.bg(rgb(HOVER)))
                    .child(branch_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_branch_palette(cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .px(px(4.0))
                    .pb(px(4.0))
                    .child(small_button("git-refresh", "Refresh").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.refresh_git(cx);
                            cx.notify();
                        },
                    )))
                    .child(small_button("git-pull", "Pull").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.run_command_by_id(commands::Command::GitPull, cx);
                        },
                    )))
                    .child(small_button("git-push", "Push").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.run_command_by_id(commands::Command::GitPush, cx);
                        },
                    )))
                    .child(
                        small_button("git-newbranch", "New Branch").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.run_command_by_id(commands::Command::GitNewBranch, cx);
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .id("git-message")
                    .flex_none()
                    .px(px(8.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.focus_target = Focus::GitMessage;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        }),
                    )
                    .child(input_box(
                        &g.message,
                        self.focus_target == Focus::GitMessage,
                        "Commit message (Enter to commit)",
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .px(px(4.0))
                    .py(px(4.0))
                    .child(
                        toggle_button("git-commit", "Commit", !st.staged.is_empty()).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.git_commit(cx);
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .pb(px(4.0))
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child(g.info.lines().next().unwrap_or("").to_string()),
            )
            .child(
                div()
                    .id("git-rows")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    pub(crate) fn render_terminal_dock(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.term_visible || self.terminals.is_empty() {
            return None;
        }
        let line_h = self.settings.line_height();
        let focused = self.focus_target == Focus::Terminal;
        let active = self.term_active.min(self.terminals.len() - 1);
        let snap = self.terminals[active]
            .term
            .snapshot_with(focused, self.term_sel);

        let tabs = self.terminals.iter().enumerate().map(|(i, t)| {
            let is_active = i == active;
            div()
                .id(("term-tab", i))
                .h_full()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .pl(px(10.0))
                .pr(px(4.0))
                .text_xs()
                .cursor_pointer()
                .when(is_active, |d| d.bg(rgb(BASE)).text_color(rgb(FG)))
                .when(!is_active, |d| {
                    d.text_color(rgb(SUBTLE)).hover(|d| d.bg(rgb(HOVER)))
                })
                .child(t.label())
                .child(
                    div()
                        .id(("term-close", i))
                        .w(px(16.0))
                        .h(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .hover(|d| d.bg(rgb(SURFACE)))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_terminal(i);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.term_active = i;
                    this.focus_target = Focus::Terminal;
                    window.focus(&this.focus, cx);
                    cx.notify();
                }))
        });

        let lines = snap.lines.into_iter().map(|runs| {
            div()
                .flex()
                .flex_row()
                .flex_none()
                .h(px(line_h))
                .items_center()
                .whitespace_nowrap()
                .children(runs.into_iter().map(|r| {
                    div()
                        .text_color(rgb(r.fg))
                        .when_some(r.bg, |d, bg| d.bg(rgb(bg)))
                        .when(r.bold, |d| d.font_weight(FontWeight::BOLD))
                        .when(r.underline, |d| d.underline())
                        .child(r.text)
                }))
        });

        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .w_full()
                .h(px(self.term_h + DIVIDER))
                .child(
                    div()
                        .id("div-term")
                        .w_full()
                        .h(px(DIVIDER))
                        .flex_none()
                        .bg(rgb(CRUST))
                        .cursor_row_resize()
                        .hover(|d| d.bg(rgb(ACCENT)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.drag = Some(DragKind::Terminal);
                                cx.stop_propagation();
                            }),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .h(px(TERM_TAB_H))
                        .flex()
                        .flex_row()
                        .items_center()
                        .bg(rgb(MANTLE))
                        .children(tabs)
                        .child(small_button("term-new", "+").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.new_terminal();
                                cx.notify();
                            },
                        ))),
                )
                .child(
                    div()
                        .id("term-grid")
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .px(px(6.0))
                        .pt(px(2.0))
                        .bg(rgb(BASE))
                        .text_size(px(self.settings.font_size))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                                this.focus_target = Focus::Terminal;
                                window.focus(&this.focus, cx);
                                this.term_mouse_down(
                                    f32::from(ev.position.x),
                                    f32::from(ev.position.y),
                                );
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) && this.drag.is_none() {
                                this.term_mouse_drag(
                                    f32::from(ev.position.x),
                                    f32::from(ev.position.y),
                                );
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.term_mouse_up();
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _, window, cx| {
                                this.focus_target = Focus::Terminal;
                                window.focus(&this.focus, cx);
                                this.term_right_click(cx);
                                cx.notify();
                            }),
                        )
                        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                            let d = ev.delta.pixel_delta(px(line_h));
                            let lines = (f32::from(d.y) / line_h).round() as i32;
                            if lines != 0 {
                                if let Some(t) = this.terminals.get(this.term_active) {
                                    t.term.scroll(lines);
                                }
                                cx.notify();
                            }
                        }))
                        .children(lines),
                )
                .into_any_element(),
        )
    }
}
