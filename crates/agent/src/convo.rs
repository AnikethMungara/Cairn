//! Conversation helpers and checkpoints (undo for the agent's file edits).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::tools::ToolCall;

pub fn user_text(text: &str) -> Value {
    json!({"role": "user", "content": [{"type": "text", "text": text}]})
}

/// The assistant message for a finished turn: content blocks unchanged.
pub fn assistant_message(content: &[Value]) -> Value {
    json!({"role": "assistant", "content": content})
}

pub fn tool_result_block(id: &str, content: &str, is_error: bool) -> Value {
    if is_error {
        json!({"type": "tool_result", "tool_use_id": id, "content": content, "is_error": true})
    } else {
        json!({"type": "tool_result", "tool_use_id": id, "content": content})
    }
}

/// All results of one round, returned together in a single user message.
pub fn tool_results_message(results: Vec<Value>) -> Value {
    json!({"role": "user", "content": results})
}

/// The `tool_use` blocks of a turn as calls.
pub fn tool_calls(content: &[Value], invalid: &HashMap<String, String>) -> Vec<ToolCall> {
    content
        .iter()
        .filter(|b| b["type"] == "tool_use")
        .map(|b| {
            let id = b["id"].as_str().unwrap_or("").to_string();
            ToolCall {
                name: b["name"].as_str().unwrap_or("").to_string(),
                input: b["input"].clone(),
                invalid_input: invalid.get(&id).cloned(),
                id,
            }
        })
        .collect()
}

/// Concatenated text of a turn (for the transcript).
pub fn turn_text(content: &[Value]) -> String {
    content
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("")
}

/// If the history ends with an assistant message that has `tool_use` blocks but no
/// results (the run was cancelled), add error results so the history stays valid.
pub fn close_dangling_tool_use(messages: &mut Vec<Value>, reason: &str) {
    let Some(last) = messages.last() else { return };
    if last["role"] != "assistant" {
        return;
    }
    let ids: Vec<String> = last["content"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|b| b["type"] == "tool_use")
                .filter_map(|b| b["id"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return;
    }
    let results = ids
        .iter()
        .map(|id| tool_result_block(id, reason, true))
        .collect();
    messages.push(tool_results_message(results));
}

/// Original contents of the files an agent run changed, so the run can be undone.
#[derive(Debug, Clone, Default)]
pub struct Checkpoint {
    pub label: String,
    /// `None` = the file did not exist before.
    pub files: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl Checkpoint {
    pub fn new(label: impl Into<String>) -> Self {
        Checkpoint {
            label: label.into(),
            files: Vec::new(),
        }
    }

    /// Remember a file's current state before it is changed (first call per path wins).
    pub fn record(&mut self, path: PathBuf) {
        if self.files.iter().any(|(p, _)| *p == path) {
            return;
        }
        let original = fs::read(&path).ok();
        self.files.push((path, original));
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Put every file back. Returns how many were restored or removed.
    pub fn revert(&self) -> Result<usize, String> {
        let mut n = 0;
        for (path, original) in self.files.iter().rev() {
            match original {
                Some(bytes) => {
                    if let Some(parent) = path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
                }
                None => {
                    if path.exists() {
                        fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
                    }
                }
            }
            n += 1;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_restores_edits_and_removes_created_files() {
        let d = tempfile::tempdir().unwrap();
        let existing = d.path().join("a.txt");
        let created = d.path().join("sub/new.txt");
        fs::write(&existing, "original").unwrap();

        let mut cp = Checkpoint::new("turn 1");
        assert!(cp.is_empty());
        cp.record(existing.clone());
        fs::write(&existing, "changed once").unwrap();
        cp.record(existing.clone()); // second record must not overwrite the original
        fs::write(&existing, "changed twice").unwrap();
        cp.record(created.clone());
        fs::create_dir_all(created.parent().unwrap()).unwrap();
        fs::write(&created, "agent made this").unwrap();

        assert_eq!(cp.revert().unwrap(), 2);
        assert_eq!(fs::read_to_string(&existing).unwrap(), "original");
        assert!(!created.exists());
        // Reverting twice is harmless.
        assert_eq!(cp.revert().unwrap(), 2);
        assert_eq!(fs::read_to_string(&existing).unwrap(), "original");
    }

    #[test]
    fn tool_calls_and_results_shapes() {
        let content = vec![
            json!({"type": "thinking", "thinking": "", "signature": "sig"}),
            json!({"type": "text", "text": "Let me look."}),
            json!({"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "a"}}),
            json!({"type": "tool_use", "id": "toolu_2", "name": "search", "input": {}}),
        ];
        let mut invalid = HashMap::new();
        invalid.insert("toolu_2".to_string(), "{\"query\": \"x".to_string());
        let calls = tool_calls(&content, &invalid);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].input["path"], "a");
        assert!(calls[0].invalid_input.is_none());
        assert_eq!(calls[1].invalid_input.as_deref(), Some("{\"query\": \"x"));
        assert_eq!(turn_text(&content), "Let me look.");

        let ok = tool_result_block("toolu_1", "fine", false);
        assert!(ok.get("is_error").is_none());
        let bad = tool_result_block("toolu_2", "boom", true);
        assert_eq!(bad["is_error"], true);
        let msg = tool_results_message(vec![ok, bad]);
        assert_eq!(msg["role"], "user");
        assert_eq!(msg["content"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn cancelled_tool_use_gets_error_results() {
        let mut msgs = vec![
            user_text("go"),
            assistant_message(&[
                json!({"type": "tool_use", "id": "a", "name": "run_command", "input": {}}),
                json!({"type": "tool_use", "id": "b", "name": "search", "input": {}}),
            ]),
        ];
        close_dangling_tool_use(&mut msgs, "Cancelled by the user");
        assert_eq!(msgs.len(), 3);
        let results = msgs[2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r["is_error"] == true));
        // No-op when the history already ends with a user message or has no tool use.
        let before = msgs.len();
        close_dangling_tool_use(&mut msgs, "x");
        assert_eq!(msgs.len(), before);
        let mut plain = vec![
            user_text("hi"),
            assistant_message(&[json!({"type": "text", "text": "yo"})]),
        ];
        close_dangling_tool_use(&mut plain, "x");
        assert_eq!(plain.len(), 2);
    }
}
