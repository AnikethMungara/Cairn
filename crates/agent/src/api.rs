//! Streaming client for the Claude Messages API (raw HTTP; there is no Rust SDK).

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{json, Value};

pub const API_VERSION: &str = "2026-10-21";
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

#[derive(Clone, Debug)]
pub struct ApiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// `low` | `medium` | `high` | `xhigh` | `max`.
    pub effort: String,
    pub max_tokens: u32,
    pub system: String,
}

impl ApiConfig {
    /// Models whose safety classifiers can decline a request; for these we opt into
    /// the server-side fallback so a decline is re-run instead of simply stopping.
    pub fn wants_fallbacks(&self) -> bool {
        ["claude-fable-5", "claude-opus-5", "claude-sonnet-5-5"]
            .iter()
            .any(|p| self.model.starts_with(p))
    }
}

/// Progress reported while a turn streams in.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Text(String),
    /// A tool call started (its input is still streaming).
    ToolStart(String),
}

/// One finished assistant turn.
#[derive(Debug, Clone, Default)]
pub struct Turn {
    /// Content blocks exactly as the API sent them (thinking blocks included): they
    /// must be sent back unchanged on the next request.
    pub content: Vec<Value>,
    pub stop_reason: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Tool-call ids whose streamed input was not valid JSON, with the raw text.
    pub invalid_inputs: HashMap<String, String>,
}

/// Builds a `Turn` from the stream's JSON events.
#[derive(Default)]
pub struct Accumulator {
    blocks: Vec<Value>,
    partial: HashMap<usize, String>,
    turn: Turn,
    done: bool,
}

impl Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    fn block_mut(&mut self, index: usize) -> &mut Value {
        if self.blocks.len() <= index {
            self.blocks.resize(index + 1, Value::Null);
        }
        &mut self.blocks[index]
    }

    /// Process one SSE `data:` payload.
    pub fn feed(&mut self, data: &str) -> Result<Vec<Event>, String> {
        let v: Value = serde_json::from_str(data).map_err(|e| format!("bad stream event: {e}"))?;
        let mut events = Vec::new();
        match v["type"].as_str().unwrap_or("") {
            "message_start" => {
                self.turn.model = v["message"]["model"].as_str().unwrap_or("").to_string();
                self.turn.input_tokens =
                    v["message"]["usage"]["input_tokens"].as_u64().unwrap_or(0);
            }
            "content_block_start" => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                let mut block = v["content_block"].clone();
                match block["type"].as_str().unwrap_or("") {
                    "tool_use" | "server_tool_use" => {
                        block["input"] = json!({});
                        self.partial.insert(idx, String::new());
                        events.push(Event::ToolStart(
                            block["name"].as_str().unwrap_or("").to_string(),
                        ));
                    }
                    "text" => {
                        if let Some(t) = block["text"].as_str().filter(|t| !t.is_empty()) {
                            events.push(Event::Text(t.to_string()));
                        }
                    }
                    _ => {}
                }
                *self.block_mut(idx) = block;
            }
            "content_block_delta" => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                let delta = &v["delta"];
                match delta["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        let t = delta["text"].as_str().unwrap_or("");
                        let b = self.block_mut(idx);
                        let cur = b["text"].as_str().unwrap_or("").to_string();
                        b["text"] = Value::String(cur + t);
                        events.push(Event::Text(t.to_string()));
                    }
                    "input_json_delta" => {
                        self.partial
                            .entry(idx)
                            .or_default()
                            .push_str(delta["partial_json"].as_str().unwrap_or(""));
                    }
                    "thinking_delta" => {
                        let t = delta["thinking"].as_str().unwrap_or("");
                        let b = self.block_mut(idx);
                        let cur = b["thinking"].as_str().unwrap_or("").to_string();
                        b["thinking"] = Value::String(cur + t);
                    }
                    "signature_delta" => {
                        let s = delta["signature"].as_str().unwrap_or("");
                        let b = self.block_mut(idx);
                        let cur = b["signature"].as_str().unwrap_or("").to_string();
                        b["signature"] = Value::String(cur + s);
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                if let Some(raw) = self.partial.remove(&idx) {
                    let id = self.block_mut(idx)["id"].as_str().unwrap_or("").to_string();
                    let parsed = if raw.trim().is_empty() {
                        Some(json!({}))
                    } else {
                        serde_json::from_str::<Value>(&raw)
                            .ok()
                            .filter(Value::is_object)
                    };
                    match parsed {
                        Some(input) => self.block_mut(idx)["input"] = input,
                        None => {
                            // Keep the API-valid `{}` in the history; remember the raw text.
                            self.turn.invalid_inputs.insert(id, raw);
                        }
                    }
                }
            }
            "message_delta" => {
                if let Some(s) = v["delta"]["stop_reason"].as_str() {
                    self.turn.stop_reason = s.to_string();
                }
                if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                    self.turn.output_tokens = n;
                }
            }
            "message_stop" => self.done = true,
            "error" => {
                let msg = v["error"]["message"].as_str().unwrap_or("unknown error");
                let kind = v["error"]["type"].as_str().unwrap_or("error");
                return Err(format!("{kind}: {msg}"));
            }
            _ => {} // ping and anything newer
        }
        Ok(events)
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn finish(mut self) -> Turn {
        self.turn.content = self.blocks.into_iter().filter(|b| !b.is_null()).collect();
        self.turn
    }
}

/// Pull a readable message out of an API error body.
pub fn error_message(status: u16, body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let detail = parsed
        .as_ref()
        .and_then(|v| v["error"]["message"].as_str())
        .map(String::from)
        .unwrap_or_else(|| body.chars().take(300).collect());
    let hint = match status {
        401 => " (check your API key: run \"Agent: Set API Key\")",
        403 => " (this key may not have access to the model)",
        429 => " (rate limited)",
        529 => " (the API is overloaded)",
        _ => "",
    };
    format!("API error {status}: {detail}{hint}")
}

/// Request body for one model call.
pub fn build_request(cfg: &ApiConfig, messages: &[Value], tools: &Value) -> Value {
    let mut body = json!({
        "model": cfg.model,
        "max_tokens": cfg.max_tokens,
        "stream": true,
        "system": cfg.system,
        "tools": tools,
        "messages": messages,
        "output_config": { "effort": cfg.effort },
        // Automatic prompt caching: the history is re-sent on every tool round.
        "cache_control": { "type": "ephemeral" },
    });
    if cfg.wants_fallbacks() {
        body["fallbacks"] = json!("default");
    }
    body
}

/// Stream one assistant turn. Blocking: call from a background thread.
pub fn stream_message(
    cfg: &ApiConfig,
    messages: &[Value],
    tools: &Value,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(Event),
) -> Result<Turn, String> {
    let body = build_request(cfg, messages, tools).to_string();
    let url = format!("{}/v1/messages", cfg.base_url.trim_end_matches('/'));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(300)))
        .timeout_recv_body(Some(Duration::from_secs(1800)))
        .build()
        .into();

    let mut attempt = 0;
    let response = loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        let mut req = agent
            .post(&url)
            .header("content-type", "application/json")
            .header("x-api-key", &cfg.api_key)
            .header("anthropic-version", API_VERSION);
        if cfg.wants_fallbacks() {
            req = req.header("anthropic-beta", FALLBACK_BETA);
        }
        match req.send(body.as_bytes()) {
            Ok(resp) if resp.status().as_u16() == 200 => break resp,
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let text = resp.body_mut().read_to_string().unwrap_or_default();
                let retryable = matches!(status, 429 | 500 | 502 | 503 | 504 | 529);
                if retryable && attempt < 2 {
                    attempt += 1;
                    std::thread::sleep(Duration::from_secs(2 * attempt as u64));
                    continue;
                }
                return Err(error_message(status, &text));
            }
            Err(e) => {
                if attempt < 2 {
                    attempt += 1;
                    std::thread::sleep(Duration::from_secs(2 * attempt as u64));
                    continue;
                }
                return Err(format!("Can't reach the API: {e}"));
            }
        }
    };

    let mut reader = BufReader::new(response.into_body().into_reader());
    let mut acc = Accumulator::new();
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("Stream interrupted: {e}"))?;
        if n == 0 {
            break;
        }
        if let Some(data) = line.trim_end().strip_prefix("data:") {
            for ev in acc.feed(data.trim_start())? {
                on_event(ev);
            }
            if acc.is_done() {
                break;
            }
        }
    }
    if !acc.is_done() {
        return Err("The response ended before it was complete".into());
    }
    Ok(acc.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn feed_all(acc: &mut Accumulator, events: &[&str]) -> Vec<Event> {
        events.iter().flat_map(|e| acc.feed(e).unwrap()).collect()
    }

    const TOOL_STREAM: &[&str] = &[
        r#"{"type":"message_start","message":{"id":"msg_1","model":"claude-opus-5-5","usage":{"input_tokens":120,"output_tokens":1}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"def"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Let me "}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"look."}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"read_file","input":{}}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":""}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"src/ma"}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"in.rs\"}"}}"#,
        r#"{"type":"content_block_stop","index":2}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}"#,
        r#"{"type":"message_stop"}"#,
    ];

    #[test]
    fn accumulates_text_thinking_and_tool_use() {
        let mut acc = Accumulator::new();
        let events = feed_all(&mut acc, TOOL_STREAM);
        assert_eq!(
            events,
            vec![
                Event::Text("Let me ".into()),
                Event::Text("look.".into()),
                Event::ToolStart("read_file".into())
            ]
        );
        assert!(acc.is_done());
        let t = acc.finish();
        assert_eq!(t.stop_reason, "tool_use");
        assert_eq!((t.input_tokens, t.output_tokens), (120, 42));
        assert_eq!(t.model, "claude-opus-5-5");
        assert_eq!(t.content.len(), 3);
        // The thinking block keeps its (empty) text and the full signature, unchanged.
        assert_eq!(t.content[0]["type"], "thinking");
        assert_eq!(t.content[0]["signature"], "abcdef");
        assert_eq!(t.content[1]["text"], "Let me look.");
        assert_eq!(t.content[2]["input"]["path"], "src/main.rs");
        assert!(t.invalid_inputs.is_empty());
    }

    #[test]
    fn invalid_tool_json_is_reported_not_run() {
        let mut acc = Accumulator::new();
        feed_all(
            &mut acc,
            &[
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_9","name":"write_file","input":{}}}"#,
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\": \"a\", \"content\": \"cut o"}}"#,
                r#"{"type":"content_block_stop","index":0}"#,
                r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":5}}"#,
                r#"{"type":"message_stop"}"#,
            ],
        );
        let t = acc.finish();
        assert_eq!(t.stop_reason, "max_tokens");
        // The history keeps a valid empty object; the raw text is kept aside.
        assert_eq!(t.content[0]["input"], json!({}));
        assert_eq!(
            t.invalid_inputs["toolu_9"],
            "{\"path\": \"a\", \"content\": \"cut o"
        );
    }

    #[test]
    fn empty_tool_input_is_an_empty_object() {
        let mut acc = Accumulator::new();
        feed_all(
            &mut acc,
            &[
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t","name":"list_files","input":{}}}"#,
                r#"{"type":"content_block_stop","index":0}"#,
            ],
        );
        let t = acc.finish();
        assert_eq!(t.content[0]["input"], json!({}));
        assert!(t.invalid_inputs.is_empty());
    }

    #[test]
    fn error_events_and_garbage() {
        let mut acc = Accumulator::new();
        let e = acc
            .feed(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#)
            .unwrap_err();
        assert!(e.contains("overloaded_error") && e.contains("Overloaded"));
        assert!(acc.feed("not json").is_err());
        assert!(acc.feed(r#"{"type":"ping"}"#).unwrap().is_empty());
        assert!(acc
            .feed(r#"{"type":"some_future_event"}"#)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn request_body_shape() {
        let cfg = ApiConfig {
            base_url: DEFAULT_BASE_URL.into(),
            api_key: "k".into(),
            model: "claude-opus-5-5".into(),
            effort: "high".into(),
            max_tokens: 64000,
            system: "sys".into(),
        };
        let tools = crate::tools::definitions();
        let body = build_request(&cfg, &[crate::convo::user_text("hi")], &tools);
        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "claude-opus-5-5");
        assert_eq!(body["output_config"]["effort"], "high");
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        // Never sends the parameters removed on current models.
        for k in ["temperature", "top_p", "top_k"] {
            assert!(body.get(k).is_none());
        }
        assert!(body.get("thinking").is_none());
        assert_eq!(body["tools"].as_array().unwrap().len(), 6);
        // Models without classifier fallbacks don't get the parameter.
        let mut older = cfg.clone();
        older.model = "claude-haiku-4-5".into();
        assert!(build_request(&older, &[], &tools)
            .get("fallbacks")
            .is_none());
    }

    #[test]
    fn error_message_is_readable() {
        let m = error_message(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
        );
        assert!(m.contains("401") && m.contains("invalid x-api-key") && m.contains("Set API Key"));
        assert!(error_message(500, "<html>oops</html>").contains("oops"));
    }

    /// Serve one canned HTTP response and record the request.
    fn serve(
        status: &str,
        body: String,
    ) -> (String, Arc<Mutex<String>>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        let status = status.to_string();
        let h = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            // Read headers, then the body by Content-Length.
            loop {
                let n = sock.read(&mut chunk).unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(pos) = text.find("\r\n\r\n") {
                    let len = text[..pos]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            *seen2.lock().unwrap() = String::from_utf8_lossy(&buf).to_string();
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });
        (format!("http://{addr}"), seen, h)
    }

    fn sse(events: &[&str]) -> String {
        events
            .iter()
            .map(|e| format!("event: x\ndata: {e}\n\n"))
            .collect()
    }

    fn cfg(base: &str) -> ApiConfig {
        ApiConfig {
            base_url: base.into(),
            api_key: "test-key".into(),
            model: "claude-opus-5-5".into(),
            effort: "medium".into(),
            max_tokens: 1000,
            system: "sys".into(),
        }
    }

    #[test]
    fn streams_a_turn_from_a_local_server() {
        let (base, seen, h) = serve("200 OK", sse(TOOL_STREAM));
        let mut got = Vec::new();
        let turn = stream_message(
            &cfg(&base),
            &[crate::convo::user_text("read main")],
            &crate::tools::definitions(),
            &AtomicBool::new(false),
            &mut |e| got.push(e),
        )
        .unwrap();
        h.join().unwrap();
        assert_eq!(turn.stop_reason, "tool_use");
        assert_eq!(turn.content[2]["name"], "read_file");
        assert!(got.contains(&Event::ToolStart("read_file".into())));
        let req = seen.lock().unwrap().to_lowercase();
        assert!(req.starts_with("post /v1/messages"));
        assert!(req.contains("x-api-key: test-key"));
        assert!(req.contains("anthropic-version: 2026-10-21"));
        assert!(req.contains("anthropic-beta: server-side-fallback-2026-07-01"));
        assert!(req.contains("\"eager_input_streaming\":true"));
    }

    #[test]
    fn http_errors_become_messages() {
        let body = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        let (base, _seen, h) = serve("401 Unauthorized", body.into());
        let err = stream_message(
            &cfg(&base),
            &[crate::convo::user_text("hi")],
            &crate::tools::definitions(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();
        h.join().unwrap();
        assert!(
            err.contains("401") && err.contains("invalid x-api-key"),
            "{err}"
        );
    }

    #[test]
    fn incomplete_stream_and_cancel_are_errors() {
        // The server stops before message_stop.
        let partial = sse(&TOOL_STREAM[..6]);
        let (base, _s, h) = serve("200 OK", partial);
        let err = stream_message(
            &cfg(&base),
            &[],
            &json!([]),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap_err();
        h.join().unwrap();
        assert!(err.contains("ended before"), "{err}");

        let (base, _s, h) = serve("200 OK", sse(TOOL_STREAM));
        let cancel = AtomicBool::new(true);
        let err = stream_message(&cfg(&base), &[], &json!([]), &cancel, &mut |_| {}).unwrap_err();
        assert_eq!(err, "Cancelled");
        drop(h); // the server thread is never connected to; let it end with the test
    }
}
