//! Rendering for the agent chat panel.

use agent::key::KeySource;
use agent::tools::{self, Risk};
use gpui::{div, prelude::*, px, rgb, AnyElement, Context, MouseButton};

use crate::app::*;
use crate::ui::*;
use crate::view::{small_button, toggle_button};

const PREVIEW_LINES: usize = 8;

fn clip_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let mut out = lines.iter().take(n).copied().collect::<Vec<_>>().join("\n");
    if lines.len() > n {
        out.push_str(&format!("\n… {} more lines", lines.len() - n));
    }
    out
}

/// Assistant text with ``` fenced code shown in a monospace block.
fn assistant_text(text: &str) -> AnyElement {
    let mut col = div().flex().flex_col().gap(px(6.0)).text_sm();
    for (i, part) in text.split("```").enumerate() {
        if i % 2 == 1 {
            // First line of a fence is the language tag.
            let code = part.split_once('\n').map_or(part, |(_, rest)| rest);
            col = col.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .bg(rgb(CRUST))
                    .rounded_sm()
                    .text_xs()
                    .child(code.trim_end().to_string()),
            );
        } else if !part.trim().is_empty() {
            col = col.child(div().child(part.trim().to_string()));
        }
    }
    col.into_any_element()
}

fn status_mark(s: ToolStatus) -> (&'static str, u32) {
    match s {
        ToolStatus::Pending => ("…", 0xf9e2af),
        ToolStatus::Running => ("▸", 0x89b4fa),
        ToolStatus::Done => ("✓", 0xa6e3a1),
        ToolStatus::Failed => ("✗", 0xf38ba8),
        ToolStatus::Rejected => ("⊘", 0xfab387),
    }
}

impl Cairn {
    fn render_approval(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let call = self.agent.awaiting.as_ref()?;
        let risk = tools::risk_of(&self.root, call);
        let is_edit = risk == Risk::Edit;
        let reading = call.name == "read_file";
        let s = |k: &str| call.input[k].as_str().unwrap_or("").to_string();
        let detail: AnyElement = match call.name.as_str() {
            "edit_file" => div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .text_xs()
                .child(
                    div()
                        .text_color(rgb(0xf38ba8))
                        .child(format!("- {}", clip_lines(&s("old_text"), PREVIEW_LINES))),
                )
                .child(
                    div()
                        .text_color(rgb(0xa6e3a1))
                        .child(format!("+ {}", clip_lines(&s("new_text"), PREVIEW_LINES))),
                )
                .into_any_element(),
            "write_file" => div()
                .text_xs()
                .text_color(rgb(SUBTLE))
                .child(clip_lines(&s("content"), PREVIEW_LINES))
                .into_any_element(),
            _ => div().into_any_element(),
        };
        Some(
            div()
                .flex_none()
                .mx(px(8.0))
                .mb(px(6.0))
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .bg(rgb(MANTLE))
                .border_1()
                .border_color(rgb(0xf9e2af))
                .rounded_md()
                .child(div().text_sm().child(match risk {
                    Risk::Sensitive if reading => "Allow reading a file that may hold secrets?",
                    Risk::Sensitive => "Allow a change to a file that may hold secrets?",
                    Risk::Edit => "Allow this file change?",
                    _ => "Allow this command?",
                }))
                .when(risk == Risk::Sensitive, |d| {
                    d.child(div().text_xs().text_color(rgb(0xf9e2af)).child(if reading {
                        "Its contents will be sent to the Anthropic API."
                    } else {
                        "The agent can't read it without asking too."
                    }))
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child(tools::describe(call)),
                )
                .child(detail)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            toggle_button("ag-approve", "Approve", true).on_click(
                                cx.listener(|this, _, _, cx| this.agent_approve(false, cx)),
                            ),
                        )
                        .child(
                            small_button("ag-reject", "Reject")
                                .on_click(cx.listener(|this, _, _, cx| this.agent_reject(cx))),
                        )
                        .when(is_edit, |d| {
                            d.child(
                                small_button("ag-approve-all", "Approve edits this session")
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.agent_approve(true, cx)),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn render_agent(&self, cx: &mut Context<Self>) -> AnyElement {
        let a = &self.agent;
        let focused = self.focus_target == Focus::AgentInput;

        let items = a.items.iter().enumerate().map(|(i, item)| -> AnyElement {
            match item {
                Item::User(t) => div()
                    .id(("ag-item", i))
                    .px(px(8.0))
                    .py(px(6.0))
                    .bg(rgb(SURFACE))
                    .rounded_md()
                    .text_sm()
                    .child(div().text_xs().text_color(rgb(DIM)).child("You"))
                    .child(t.clone())
                    .into_any_element(),
                Item::Assistant(t) => div()
                    .id(("ag-item", i))
                    .px(px(4.0))
                    .child(assistant_text(t))
                    .into_any_element(),
                Item::Tool {
                    summary,
                    status,
                    output,
                    ..
                } => {
                    let (mark, color) = status_mark(*status);
                    div()
                        .id(("ag-item", i))
                        .px(px(8.0))
                        .py(px(4.0))
                        .bg(rgb(MANTLE))
                        .border_l_2()
                        .border_color(rgb(color))
                        .rounded_sm()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .text_xs()
                                .child(div().text_color(rgb(color)).child(mark))
                                .child(div().child(summary.clone())),
                        )
                        .when(!output.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(DIM))
                                    .child(clip_lines(output, 6)),
                            )
                        })
                        .into_any_element()
                }
                Item::Notice(t) => div()
                    .id(("ag-item", i))
                    .px(px(4.0))
                    .text_xs()
                    .text_color(rgb(SUBTLE))
                    .child(t.clone())
                    .into_any_element(),
                Item::Error(t) => div()
                    .id(("ag-item", i))
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_xs()
                    .text_color(rgb(0xf38ba8))
                    .border_l_2()
                    .border_color(rgb(0xf38ba8))
                    .child(t.clone())
                    .into_any_element(),
            }
        });

        let key_note = match a.key_source {
            KeySource::Env => "key: environment variable",
            KeySource::Stored => "key: Credential Manager",
            KeySource::None => "no API key set",
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .pt(px(6.0))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child("AGENT")
                    .child(format!("{} · {}", self.settings.agent_model, key_note)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_1()
                    .px(px(4.0))
                    .py(px(4.0))
                    .child(small_button("ag-new", "New Chat").on_click(cx.listener(
                        |this, _, _, cx| this.agent_new_chat(cx),
                    )))
                    .child(
                        small_button("ag-undo", "Undo Last Run")
                            .on_click(cx.listener(|this, _, _, cx| this.agent_revert(cx))),
                    )
                    .child(
                        toggle_button("ag-auto", "Auto-approve edits", a.auto_edits).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.agent.auto_edits = !this.agent.auto_edits;
                                cx.notify();
                            }),
                        ),
                    )
                    .when(a.key_source == KeySource::None, |d| {
                        d.child(small_button("ag-key", "Set API Key…").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.agent_set_key_prompt();
                                cx.notify();
                            },
                        )))
                    }),
            )
            .child(
                div()
                    .id("agent-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&a.scroll)
                    .px(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .when(a.items.is_empty(), |d| {
                        d.child(
                            div()
                                .pt(px(12.0))
                                .text_sm()
                                .text_color(rgb(DIM))
                                .child("Ask about this project or tell the agent what to change. It can read and search files freely; writes and commands wait for your approval."),
                        )
                    })
                    .children(items)
                    .when(a.running && a.awaiting.is_none(), |d| {
                        d.child(div().text_xs().text_color(rgb(DIM)).child("working…"))
                    }),
            )
            .children(self.render_approval(cx))
            .child(
                div()
                    .flex_none()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("agent-input")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.focus_target = Focus::AgentInput;
                                    window.focus(&this.focus, cx);
                                    cx.notify();
                                }),
                            )
                            .child(multiline_input(
                                &a.input,
                                focused,
                                "Message the agent (Enter to send, Shift+Enter for a new line)",
                                6,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(DIM))
                                    .child(format!("{} in · {} out tokens", a.tokens_in, a.tokens_out)),
                            )
                            .child(if a.running {
                                small_button("ag-stop", "Stop")
                                    .on_click(cx.listener(|this, _, _, cx| this.agent_stop(cx)))
                                    .into_any_element()
                            } else {
                                toggle_button("ag-send", "Send", true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.agent_send(cx);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }
}
