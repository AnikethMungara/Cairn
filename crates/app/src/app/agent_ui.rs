//! The coding agent: conversation state, the tool loop, approvals and undo.
//! (A child module of `app`, so it can use that module's private items.)

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use agent::api::{self, ApiConfig, Event, Turn};
use agent::convo::{self, Checkpoint};
use agent::tools::{self, Risk, ToolCall, ToolResult};
use buffer::Buffer;
use gpui::{Context, ScrollHandle};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::*;

/// Safety valve: model calls per user message.
const MAX_STEPS: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ToolStatus {
    /// Waiting for the user to approve.
    Pending,
    Running,
    Done,
    Failed,
    Rejected,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Item {
    User(String),
    Assistant(String),
    Tool {
        id: String,
        summary: String,
        status: ToolStatus,
        output: String,
    },
    Notice(String),
    Error(String),
}

pub enum AgentMsg {
    Event {
        gen: u64,
        ev: Event,
    },
    Turn {
        gen: u64,
        result: Result<Turn, String>,
    },
    Tool {
        gen: u64,
        id: String,
        result: ToolResult,
    },
}

pub struct AgentState {
    pub items: Vec<Item>,
    /// The API conversation (assistant content kept exactly as received).
    pub messages: Vec<Value>,
    pub input: Buffer,
    pub running: bool,
    pub gen: u64,
    pub cancel: Arc<AtomicBool>,
    pub queue: VecDeque<ToolCall>,
    pub results: Vec<Value>,
    pub inflight: bool,
    /// A write or command waiting for approval.
    pub awaiting: Option<ToolCall>,
    pub auto_edits: bool,
    pub checkpoints: Vec<Checkpoint>,
    current: Checkpoint,
    /// Index into `items` of the assistant text being streamed.
    streaming: Option<usize>,
    steps: usize,
    pub tx: async_channel::Sender<AgentMsg>,
    pub scroll: ScrollHandle,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub key_source: agent::key::KeySource,
}

impl AgentState {
    pub fn new(tx: async_channel::Sender<AgentMsg>) -> Self {
        AgentState {
            items: Vec::new(),
            messages: Vec::new(),
            input: Buffer::new(),
            running: false,
            gen: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            queue: VecDeque::new(),
            results: Vec::new(),
            inflight: false,
            awaiting: None,
            auto_edits: false,
            checkpoints: Vec::new(),
            current: Checkpoint::default(),
            streaming: None,
            steps: 0,
            tx,
            scroll: ScrollHandle::new(),
            tokens_in: 0,
            tokens_out: 0,
            key_source: agent::key::KeySource::None,
        }
    }

    fn tool_item(&mut self, id: &str) -> Option<&mut Item> {
        self.items
            .iter_mut()
            .rev()
            .find(|i| matches!(i, Item::Tool { id: i_id, .. } if i_id == id))
    }

    fn set_tool(&mut self, id: &str, status: ToolStatus, output: Option<String>) {
        if let Some(Item::Tool {
            status: s,
            output: o,
            ..
        }) = self.tool_item(id)
        {
            *s = status;
            if let Some(out) = output {
                *o = out;
            }
        }
    }
}

impl Cairn {
    fn agent_config(&self) -> Option<ApiConfig> {
        let api_key = agent::key::load()?;
        Some(ApiConfig {
            base_url: self
                .settings
                .agent_base_url
                .clone()
                .unwrap_or_else(|| api::DEFAULT_BASE_URL.to_string()),
            api_key,
            model: self.settings.agent_model.clone(),
            effort: self.settings.agent_effort.clone(),
            max_tokens: 64_000,
            system: tools::system_prompt(&self.root),
        })
    }

    pub fn show_agent(&mut self) {
        self.sidebar = SidebarKind::Agent;
        self.sidebar_visible = true;
        self.sidebar_w = self.sidebar_w.max(420.0);
        self.focus_target = Focus::AgentInput;
        self.agent.key_source = agent::key::source();
    }

    pub fn agent_set_key_prompt(&mut self) {
        self.open_prompt(
            PromptKind::ApiKey,
            "Paste your Anthropic API key (stored in Windows Credential Manager, never in a file)"
                .into(),
            "",
        );
    }

    pub fn agent_clear_key(&mut self) {
        match agent::key::delete() {
            Ok(()) => {
                self.agent.key_source = agent::key::source();
                self.say("Stored API key removed")
            }
            Err(e) => self.say(format!("No stored key to remove ({e})")),
        }
    }

    /// Send the text in the agent input box.
    pub fn agent_send(&mut self, cx: &mut Context<Self>) {
        if self.agent.running {
            return;
        }
        let text = self.agent.input.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.agent_config().is_none() {
            self.say("Set your Anthropic API key first");
            self.agent_set_key_prompt();
            return;
        }
        self.agent.input = Buffer::new();
        self.agent.items.push(Item::User(text.clone()));
        self.agent.messages.push(convo::user_text(&text));
        let label: String = text.chars().take(40).collect();
        self.agent.current = Checkpoint::new(label);
        self.agent.steps = 0;
        self.start_turn(cx);
    }

    fn start_turn(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = self.agent_config() else {
            self.agent.running = false;
            return;
        };
        self.agent.running = true;
        self.agent.cancel = Arc::new(AtomicBool::new(false));
        self.agent.streaming = None;
        self.agent.steps += 1;
        let gen = self.agent.gen;
        let tx = self.agent.tx.clone();
        let cancel = self.agent.cancel.clone();
        let messages = self.agent.messages.clone();
        std::thread::spawn(move || {
            let tools = tools::definitions();
            let result = api::stream_message(&cfg, &messages, &tools, &cancel, &mut |ev| {
                let _ = tx.send_blocking(AgentMsg::Event { gen, ev });
            });
            let _ = tx.send_blocking(AgentMsg::Turn { gen, result });
        });
        self.agent.scroll.scroll_to_bottom();
        cx.notify();
    }

    pub fn on_agent_msg(&mut self, msg: AgentMsg, cx: &mut Context<Self>) {
        match msg {
            AgentMsg::Event { gen, ev } => {
                if gen != self.agent.gen {
                    return;
                }
                if let Event::Text(t) = ev {
                    match self.agent.streaming {
                        Some(i) => {
                            if let Some(Item::Assistant(s)) = self.agent.items.get_mut(i) {
                                s.push_str(&t);
                            }
                        }
                        None => {
                            self.agent.items.push(Item::Assistant(t));
                            self.agent.streaming = Some(self.agent.items.len() - 1);
                        }
                    }
                    self.agent.scroll.scroll_to_bottom();
                }
            }
            AgentMsg::Turn { gen, result } => {
                if gen != self.agent.gen {
                    return;
                }
                self.on_turn(result, cx);
            }
            AgentMsg::Tool { gen, id, result } => {
                if gen != self.agent.gen {
                    return;
                }
                self.on_tool_done(id, result, cx);
            }
        }
        cx.notify();
    }

    fn on_turn(&mut self, result: Result<Turn, String>, cx: &mut Context<Self>) {
        self.agent.streaming = None;
        let turn = match result {
            Ok(t) => t,
            Err(e) => {
                self.agent.running = false;
                if e == "Cancelled" {
                    self.agent.items.push(Item::Notice("Stopped.".into()));
                } else {
                    self.agent.items.push(Item::Error(e));
                }
                self.finish_run();
                return;
            }
        };
        self.agent.tokens_in += turn.input_tokens;
        self.agent.tokens_out += turn.output_tokens;
        if !turn.content.is_empty() {
            self.agent
                .messages
                .push(convo::assistant_message(&turn.content));
        }
        // Show the text if it did not stream (or the stream produced none).
        let text = convo::turn_text(&turn.content);
        let shown = self
            .agent
            .items
            .iter()
            .rev()
            .take(1)
            .any(|i| matches!(i, Item::Assistant(_)));
        if !text.is_empty() && !shown {
            self.agent.items.push(Item::Assistant(text));
        }

        match turn.stop_reason.as_str() {
            "tool_use" => {
                let calls = convo::tool_calls(&turn.content, &turn.invalid_inputs);
                for c in &calls {
                    self.agent.items.push(Item::Tool {
                        id: c.id.clone(),
                        summary: tools::describe(c),
                        status: ToolStatus::Pending,
                        output: String::new(),
                    });
                }
                self.agent.queue = calls.into();
                self.agent.results.clear();
                self.advance_tools(cx);
            }
            "refusal" => {
                self.agent.running = false;
                self.agent.items.push(Item::Notice(
                    "The model declined this request. Try rephrasing it, or ask for something narrower."
                        .into(),
                ));
                convo::close_dangling_tool_use(&mut self.agent.messages, "Declined");
                self.finish_run();
            }
            "max_tokens" => {
                self.agent.running = false;
                self.agent.items.push(Item::Notice(
                    "The reply hit the output limit and was cut off. Ask it to continue in smaller steps.".into(),
                ));
                convo::close_dangling_tool_use(
                    &mut self.agent.messages,
                    "The response was cut off (max_tokens); its tool calls were not run.",
                );
                self.finish_run();
            }
            _ => {
                self.agent.running = false;
                self.finish_run();
            }
        }
    }

    /// Run queued tool calls until one needs approval or all are done.
    fn advance_tools(&mut self, cx: &mut Context<Self>) {
        loop {
            if self.agent.inflight || self.agent.awaiting.is_some() {
                return;
            }
            let Some(call) = self.agent.queue.pop_front() else {
                break;
            };
            if let Err(e) = tools::validate(&call) {
                self.agent
                    .set_tool(&call.id, ToolStatus::Failed, Some(e.clone()));
                self.agent
                    .results
                    .push(convo::tool_result_block(&call.id, &e, true));
                continue;
            }
            // Secret-bearing files and commands always ask; plain edits ask unless auto-approved.
            let needs_approval = match tools::risk_of(&self.root, &call) {
                Risk::ReadOnly => false,
                Risk::Edit => !self.agent.auto_edits,
                Risk::Command | Risk::Sensitive => true,
            };
            if needs_approval {
                self.agent.awaiting = Some(call);
                self.show_agent_if_hidden();
                return;
            }
            self.run_tool(call, false, cx);
            return;
        }
        // Round finished: return every result in one message and continue.
        let results = std::mem::take(&mut self.agent.results);
        self.agent
            .messages
            .push(convo::tool_results_message(results));
        if self.agent.steps >= MAX_STEPS {
            self.agent.running = false;
            self.agent.items.push(Item::Notice(format!(
                "Stopped after {MAX_STEPS} steps. Send a message to continue."
            )));
            self.finish_run();
            return;
        }
        self.start_turn(cx);
    }

    fn show_agent_if_hidden(&mut self) {
        if !(self.sidebar_visible && self.sidebar == SidebarKind::Agent) {
            self.sidebar = SidebarKind::Agent;
            self.sidebar_visible = true;
            self.sidebar_w = self.sidebar_w.max(420.0);
        }
        self.say("The agent is waiting for your approval");
    }

    /// Start a tool call on a background thread. `approved` is true when the user said yes.
    fn run_tool(&mut self, call: ToolCall, approved: bool, _cx: &mut Context<Self>) {
        self.agent.inflight = true;
        self.agent.set_tool(&call.id, ToolStatus::Running, None);
        if let Some(path) = tools::target_path(&self.root, &call) {
            self.agent.current.record(path);
        }
        let (root, gen, tx, cancel) = (
            self.root.clone(),
            self.agent.gen,
            self.agent.tx.clone(),
            self.agent.cancel.clone(),
        );
        std::thread::spawn(move || {
            let result = tools::execute(&root, &call, &cancel, approved);
            let _ = tx.send_blocking(AgentMsg::Tool {
                gen,
                id: call.id,
                result,
            });
        });
    }

    fn on_tool_done(&mut self, id: String, result: ToolResult, cx: &mut Context<Self>) {
        self.agent.inflight = false;
        let status = if result.is_error {
            ToolStatus::Failed
        } else {
            ToolStatus::Done
        };
        self.agent
            .set_tool(&id, status, Some(result.content.clone()));
        self.agent.results.push(convo::tool_result_block(
            &id,
            &result.content,
            result.is_error,
        ));
        if !result.changed.is_empty() {
            self.poll_disk(cx); // reload open, unmodified files right away
            if self.sidebar == SidebarKind::Git {
                self.refresh_git(cx);
            }
        }
        self.agent.scroll.scroll_to_bottom();
        self.advance_tools(cx);
    }

    pub fn agent_approve(&mut self, always_edits: bool, cx: &mut Context<Self>) {
        let Some(call) = self.agent.awaiting.take() else {
            return;
        };
        if always_edits {
            self.agent.auto_edits = true;
        }
        self.run_tool(call, true, cx);
        cx.notify();
    }

    pub fn agent_reject(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.agent.awaiting.take() else {
            return;
        };
        let msg =
            "The user rejected this action. Do not retry it unchanged; ask what they want instead.";
        self.agent
            .set_tool(&call.id, ToolStatus::Rejected, Some(msg.into()));
        self.agent
            .results
            .push(convo::tool_result_block(&call.id, msg, true));
        self.advance_tools(cx);
        cx.notify();
    }

    pub fn agent_stop(&mut self, cx: &mut Context<Self>) {
        if !self.agent.running && self.agent.awaiting.is_none() {
            return;
        }
        self.agent.cancel.store(true, Ordering::SeqCst);
        self.agent.gen += 1; // drop anything still in flight
        self.agent.running = false;
        self.agent.inflight = false;
        self.agent.queue.clear();
        self.agent.awaiting = None;
        self.agent.results.clear();
        self.agent.streaming = None;
        for item in &mut self.agent.items {
            if let Item::Tool { status, .. } = item {
                if matches!(status, ToolStatus::Pending | ToolStatus::Running) {
                    *status = ToolStatus::Rejected;
                }
            }
        }
        convo::close_dangling_tool_use(&mut self.agent.messages, "Cancelled by the user");
        self.agent.items.push(Item::Notice("Stopped.".into()));
        self.finish_run();
        cx.notify();
    }

    /// Where this project's conversation and undo checkpoints are saved.
    fn agent_store_dir(&self) -> PathBuf {
        agent::store::project_dir(&keybindings_path().with_file_name("agent"), &self.root)
    }

    /// Write the conversation and checkpoints to disk (failures are not fatal).
    pub fn save_agent(&self) {
        let dir = self.agent_store_dir();
        let value = serde_json::json!({
            "items": self.agent.items,
            "messages": self.agent.messages,
        });
        let _ = agent::store::save_conversation(&dir, &value);
        let _ = agent::store::save_checkpoints(&dir, &self.agent.checkpoints);
    }

    /// Restore this project's saved conversation and checkpoints.
    pub fn load_agent(&mut self) {
        let dir = self.agent_store_dir();
        if let Some(v) = agent::store::load_conversation(&dir) {
            let items: Vec<Item> = serde_json::from_value(v["items"].clone()).unwrap_or_default();
            let messages: Vec<Value> =
                serde_json::from_value(v["messages"].clone()).unwrap_or_default();
            self.agent.items = items;
            self.agent.messages = messages;
            // A run that was interrupted leaves tool calls without results.
            convo::close_dangling_tool_use(
                &mut self.agent.messages,
                "The session ended before this ran",
            );
            for item in &mut self.agent.items {
                if let Item::Tool { status, .. } = item {
                    if matches!(status, ToolStatus::Pending | ToolStatus::Running) {
                        *status = ToolStatus::Rejected;
                    }
                }
            }
        }
        self.agent.checkpoints = agent::store::load_checkpoints(&dir);
    }

    /// Opening another folder: save this project's chat, then load the new one's.
    pub fn agent_switch_project(&mut self, cx: &mut Context<Self>) {
        if self.agent.running {
            self.agent_stop(cx);
        }
        self.save_agent();
    }

    /// End of a run: keep the checkpoint if files changed.
    fn finish_run(&mut self) {
        let cp = std::mem::take(&mut self.agent.current);
        if !cp.is_empty() {
            self.agent.items.push(Item::Notice(format!(
                "Changed {} file(s). \"Agent: Undo Last Run's File Changes\" restores them.",
                cp.files.len()
            )));
            self.agent.checkpoints.push(cp);
        }
        self.agent.scroll.scroll_to_bottom();
        self.save_agent();
    }

    pub fn agent_revert(&mut self, cx: &mut Context<Self>) {
        if self.agent.running {
            self.say("Stop the agent before undoing its changes");
            return;
        }
        let Some(cp) = self.agent.checkpoints.pop() else {
            self.say("Nothing to undo");
            return;
        };
        match cp.revert() {
            Ok(n) => {
                self.agent.items.push(Item::Notice(format!(
                    "Undid {n} file change(s) from \"{}\".",
                    cp.label
                )));
                self.say(format!("Restored {n} file(s)"));
                self.save_agent();
                self.poll_disk(cx);
            }
            Err(e) => {
                self.agent
                    .items
                    .push(Item::Error(format!("Undo failed: {e}")));
                self.agent.checkpoints.push(cp);
            }
        }
        cx.notify();
    }

    pub fn agent_new_chat(&mut self, cx: &mut Context<Self>) {
        if self.agent.running {
            self.agent_stop(cx);
        }
        let (tx, auto) = (self.agent.tx.clone(), self.agent.auto_edits);
        let checkpoints = std::mem::take(&mut self.agent.checkpoints);
        self.agent = AgentState::new(tx);
        self.agent.auto_edits = auto;
        self.agent.checkpoints = checkpoints; // undo still works after clearing the view
        self.save_agent();
        cx.notify();
    }
}
