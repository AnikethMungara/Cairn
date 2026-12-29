//! The tools the agent can call. Everything is confined to the workspace folder.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Larger files can only be read by line range (they are streamed, never loaded whole).
const MAX_READ_BYTES: u64 = 1024 * 1024;
const DEFAULT_READ_LINES: usize = 2000;
/// Most lines one `read_file` call returns.
const MAX_RANGE_LINES: usize = 2000;
/// Longer lines (minified code) are cut with a marker.
const MAX_LINE_CHARS: usize = 2000;
const MAX_LIST_ENTRIES: usize = 400;
const MAX_OUTPUT_BYTES: usize = 20_000;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
];

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
    /// Raw text when the model's streamed input was not valid JSON.
    pub invalid_input: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Risk {
    ReadOnly,
    /// Changes files inside the workspace (undoable through checkpoints).
    Edit,
    /// Runs a program (not undoable).
    Command,
    /// Touches a file that probably holds secrets (`.env`, keys, credentials). Reading it
    /// would send its contents to the API, so this always needs approval.
    Sensitive,
}

#[derive(Debug, Clone, Default)]
pub struct ToolResult {
    pub content: String,
    pub is_error: bool,
    /// Files this call changed.
    pub changed: Vec<PathBuf>,
}

impl ToolResult {
    fn ok(content: impl Into<String>) -> Self {
        ToolResult {
            content: content.into(),
            ..Default::default()
        }
    }
    fn err(content: impl Into<String>) -> Self {
        ToolResult {
            content: content.into(),
            is_error: true,
            changed: Vec::new(),
        }
    }
}

/// True for files that commonly hold secrets: `.env` files, private keys, credential stores.
/// Templates such as `.env.example` are not sensitive.
pub fn is_sensitive_path(path: &str) -> bool {
    let lower = path.to_lowercase().replace('\\', "/");
    let parts: Vec<&str> = lower
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let Some(name) = parts.last().copied() else {
        return false;
    };
    if parts
        .iter()
        .any(|p| matches!(*p, ".ssh" | ".aws" | ".gnupg" | ".kube" | ".azure"))
    {
        return true;
    }
    if name == ".env" || name.ends_with(".env") {
        return true;
    }
    if let Some(suffix) = name.strip_prefix(".env.") {
        return !matches!(
            suffix,
            "example" | "sample" | "template" | "dist" | "defaults" | "schema"
        );
    }
    if name.ends_with(".pub") {
        return false; // public keys are fine
    }
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if matches!(
        ext,
        "pem"
            | "key"
            | "pfx"
            | "p12"
            | "ppk"
            | "jks"
            | "keystore"
            | "kdbx"
            | "tfvars"
            | "gpg"
            | "pgp"
    ) {
        return true;
    }
    if name.starts_with("id_rsa")
        || name.starts_with("id_dsa")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("terraform.tfstate")
    {
        return true;
    }
    if matches!(
        name,
        ".npmrc"
            | ".pypirc"
            | ".netrc"
            | "_netrc"
            | ".git-credentials"
            | ".htpasswd"
            | ".dockercfg"
            | "credentials"
            | "credentials.json"
            | "token.json"
            | "tokens.json"
    ) {
        return true;
    }
    [
        "secret",
        "credential",
        "service-account",
        "service_account",
        "firebase-adminsdk",
        "private_key",
        "private-key",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// How risky one tool call is, which decides whether the user must approve it.
pub fn risk_of(root: &Path, call: &ToolCall) -> Risk {
    let path = call.input["path"].as_str().unwrap_or("");
    let sensitive = || {
        // Check the path as written and as it resolves (`./.env`, `src/../.env`, symlinks).
        is_sensitive_path(path)
            || resolve(root, path)
                .map(|p| is_sensitive_path(&rel_display(root, &p)))
                .unwrap_or(false)
    };
    match call.name.as_str() {
        "run_command" => Risk::Command,
        "read_file" if sensitive() => Risk::Sensitive,
        "write_file" | "edit_file" if sensitive() => Risk::Sensitive,
        "write_file" | "edit_file" => Risk::Edit,
        _ => Risk::ReadOnly,
    }
}

/// Tool schemas for the request. Streaming client tools set `eager_input_streaming`.
pub fn definitions() -> Value {
    json!([
        {
            "name": "list_files",
            "description": "List files and folders under a workspace directory (respects .gitignore; skips build and dependency folders).",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Directory relative to the workspace root. Default: the root."},
                    "depth": {"type": "integer", "description": "How many levels to descend (1-6). Default 3."}
                }
            }
        },
        {
            "name": "read_file",
            "description": "Read a text file. Returns numbered lines. Use start_line/end_line (1-based, inclusive) for large files.",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "start_line": {"type": "integer"},
                    "end_line": {"type": "integer"}
                },
                "required": ["path"]
            }
        },
        {
            "name": "search",
            "description": "Search all text files in the workspace for a string or regular expression. Returns up to 100 matches as path:line: text.",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "regex": {"type": "boolean", "description": "Treat query as a regular expression. Default false."},
                    "case_sensitive": {"type": "boolean", "description": "Default false."}
                },
                "required": ["query"]
            }
        },
        {
            "name": "write_file",
            "description": "Create a file or completely overwrite it. Prefer edit_file for changing part of an existing file. The user must approve each write unless they enabled auto-approval.",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "content": {"type": "string", "description": "The complete new file contents."}
                },
                "required": ["path", "content"]
            }
        },
        {
            "name": "edit_file",
            "description": "Replace exact text in an existing file. old_text must match the file exactly (including whitespace) and must be unique unless replace_all is true. Read the file first.",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "old_text": {"type": "string"},
                    "new_text": {"type": "string"},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence. Default false."}
                },
                "required": ["path", "old_text", "new_text"]
            }
        },
        {
            "name": "run_command",
            "description": "Run a shell command in the workspace root (Windows: cmd.exe /C) and return its combined output and exit code. Use it to build, run tests, or use git. The user approves each command. Default timeout 60s (max 300s).",
            "eager_input_streaming": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "timeout_secs": {"type": "integer"}
                },
                "required": ["command"]
            }
        }
    ])
}

/// System prompt for the agent.
pub fn system_prompt(root: &Path) -> String {
    format!(
        "You are the coding agent inside Cairn, a code editor. You work on the project in this folder: {root}\n\
         Platform: Windows. Shell commands run through cmd.exe.\n\n\
         How to work:\n\
         - Explore with list_files, search and read_file before changing anything. Read a file before editing it.\n\
         - Make the smallest change that solves the problem. Prefer edit_file over rewriting a whole file with write_file.\n\
         - Before a batch of writes, say in a sentence or two what you will change and in which files.\n\
         - Run the project's tests or build with run_command after changing code, and fix what you broke.\n\
         - You can only touch files inside the project folder. Never try to read or send secrets. Files that look like they hold secrets (.env, keys, credentials) need the user's explicit approval even to read, and search skips them.\n\
         - The user approves writes and commands; if something is rejected, do not retry it unchanged - ask or choose another way.\n\
         - Keep replies short and concrete. Refer to files as relative paths.",
        root = root.display()
    )
}

/// Resolve `rel` inside `root`, refusing anything that escapes the workspace
/// (`..`, absolute paths elsewhere, symlinks pointing out).
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let root_c = root
        .canonicalize()
        .map_err(|e| format!("workspace folder unavailable: {e}"))?;
    let rel = rel.trim();
    let p = Path::new(if rel.is_empty() { "." } else { rel });
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root_c.join(p)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    let mut anc = out.clone();
    while !anc.exists() {
        if !anc.pop() {
            return Err(format!("{rel:?} is not a valid path"));
        }
    }
    let anc_c = anc.canonicalize().map_err(|e| e.to_string())?;
    if !anc_c.starts_with(&root_c) {
        return Err(format!("{rel:?} is outside the workspace folder"));
    }
    let suffix = out.strip_prefix(&anc).unwrap_or(Path::new(""));
    if suffix.as_os_str().is_empty() {
        return Ok(anc_c); // `join("")` would add a trailing separator
    }
    Ok(anc_c.join(suffix))
}

fn rel_display(root: &Path, p: &Path) -> String {
    let root_c = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let rel = p
        .strip_prefix(&root_c)
        .or_else(|_| p.strip_prefix(root))
        .map(Path::to_path_buf)
        .or_else(|_| {
            // `p` may be spelled differently from `root` (long/short names, \?\ prefix).
            p.canonicalize()
                .ok()
                .and_then(|pc| pc.strip_prefix(&root_c).map(Path::to_path_buf).ok())
                .ok_or(())
        })
        .unwrap_or_else(|_| p.to_path_buf());
    rel.to_string_lossy().replace('\\', "/")
}

fn in_git_dir(root: &Path, p: &Path) -> bool {
    let root_c = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    p.strip_prefix(&root_c)
        .ok()
        .and_then(|r| r.components().next())
        .is_some_and(|c| c.as_os_str() == ".git")
}

/// The file a write/edit call would touch (for checkpoint snapshots).
pub fn target_path(root: &Path, call: &ToolCall) -> Option<PathBuf> {
    if !matches!(call.name.as_str(), "write_file" | "edit_file") {
        return None;
    }
    resolve(root, call.input["path"].as_str()?).ok()
}

/// One-line description for the approval prompt and transcript.
pub fn describe(call: &ToolCall) -> String {
    let s = |k: &str| call.input[k].as_str().unwrap_or("").to_string();
    match call.name.as_str() {
        "write_file" => format!(
            "write_file {} ({} bytes)",
            s("path"),
            call.input["content"].as_str().map_or(0, str::len)
        ),
        "edit_file" => format!("edit_file {}", s("path")),
        "run_command" => format!("run_command: {}", s("command")),
        "read_file" => format!("read_file {}", s("path")),
        "list_files" => format!("list_files {}", {
            let p = s("path");
            if p.is_empty() {
                ".".to_string()
            } else {
                p
            }
        }),
        "search" => format!("search {:?}", s("query")),
        other => other.to_string(),
    }
}

/// Check the input against the tool's schema (the API doesn't when input streams eagerly).
pub fn validate(call: &ToolCall) -> Result<(), String> {
    if let Some(raw) = &call.invalid_input {
        return Err(format!(
            "{{\"INVALID_JSON\": {}}}",
            serde_json::to_string(raw).unwrap_or_default()
        ));
    }
    let need = |k: &str| -> Result<(), String> {
        if call.input.get(k).and_then(Value::as_str).is_some() {
            Ok(())
        } else {
            Err(format!("missing or non-string field `{k}`"))
        }
    };
    match call.name.as_str() {
        "list_files" => Ok(()),
        "read_file" => need("path"),
        "search" => need("query"),
        "write_file" => need("path").and_then(|_| need("content")),
        "edit_file" => need("path")
            .and_then(|_| need("old_text"))
            .and_then(|_| need("new_text")),
        "run_command" => need("command"),
        other => Err(format!("unknown tool `{other}`")),
    }
}

/// Run a tool call. `approved` is true only once the user has approved a call that needed it;
/// without it, sensitive files are refused here as a second line of defence.
pub fn execute(root: &Path, call: &ToolCall, cancel: &AtomicBool, approved: bool) -> ToolResult {
    if let Err(e) = validate(call) {
        return ToolResult::err(e);
    }
    if !approved && risk_of(root, call) == Risk::Sensitive {
        return ToolResult::err(format!(
            "{} looks like it holds secrets, so it needs the user's approval first.",
            call.input["path"].as_str().unwrap_or("this file")
        ));
    }
    let i = &call.input;
    let text = |k: &str| i[k].as_str().unwrap_or("");
    match call.name.as_str() {
        "list_files" => list_files(root, text("path"), i["depth"].as_u64().unwrap_or(3)),
        "read_file" => read_file(
            root,
            text("path"),
            i["start_line"].as_u64().map(|n| n as usize),
            i["end_line"].as_u64().map(|n| n as usize),
        ),
        "search" => search(
            root,
            text("query"),
            i["regex"].as_bool().unwrap_or(false),
            i["case_sensitive"].as_bool().unwrap_or(false),
        ),
        "write_file" => write_file(root, text("path"), text("content")),
        "edit_file" => edit_file(
            root,
            text("path"),
            text("old_text"),
            text("new_text"),
            i["replace_all"].as_bool().unwrap_or(false),
        ),
        "run_command" => run_command(
            root,
            text("command"),
            i["timeout_secs"].as_u64().unwrap_or(60).clamp(1, 300),
            cancel,
        ),
        other => ToolResult::err(format!("unknown tool `{other}`")),
    }
}

fn list_files(root: &Path, path: &str, depth: u64) -> ToolResult {
    let dir = match resolve(root, path) {
        Ok(d) => d,
        Err(e) => return ToolResult::err(e),
    };
    if !dir.is_dir() {
        return ToolResult::err(format!("{path:?} is not a directory"));
    }
    let depth = depth.clamp(1, 6) as usize;
    let mut entries: Vec<String> = Vec::new();
    let mut total = 0usize;
    let walker = ignore::WalkBuilder::new(&dir)
        .max_depth(Some(depth))
        .filter_entry(|e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
        })
        .sort_by_file_path(|a, b| a.cmp(b))
        .build();
    for e in walker.flatten() {
        if e.path() == dir {
            continue;
        }
        total += 1;
        if entries.len() < MAX_LIST_ENTRIES {
            let mut s = rel_display(root, e.path());
            if e.file_type().is_some_and(|t| t.is_dir()) {
                s.push('/');
            }
            entries.push(s);
        }
    }
    if entries.is_empty() {
        return ToolResult::ok("(empty)");
    }
    let mut out = entries.join("\n");
    if total > entries.len() {
        out.push_str(&format!(
            "\n... and {} more (narrow the path or lower depth)",
            total - entries.len()
        ));
    }
    ToolResult::ok(out)
}

fn read_file(root: &Path, path: &str, start: Option<usize>, end: Option<usize>) -> ToolResult {
    use std::io::{BufRead, BufReader};
    let p = match resolve(root, path) {
        Ok(p) => p,
        Err(e) => return ToolResult::err(e),
    };
    let meta = match fs::metadata(&p) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return ToolResult::err(format!("{path:?} is a directory; use list_files")),
        Err(_) => return ToolResult::err(format!("{path:?} does not exist")),
    };
    let big = meta.len() > MAX_READ_BYTES;
    if big && start.is_none() && end.is_none() {
        return ToolResult::err(format!(
            "{path:?} is {} KB; read a range with start_line/end_line (up to {MAX_RANGE_LINES} lines per call) or use search",
            meta.len() / 1024
        ));
    }
    let first = start.unwrap_or(1).max(1);
    let mut last = end.unwrap_or(first + DEFAULT_READ_LINES - 1);
    if last < first {
        return ToolResult::err("end_line must not be before start_line");
    }
    let mut capped = false;
    if last - first + 1 > MAX_RANGE_LINES {
        last = first + MAX_RANGE_LINES - 1;
        capped = true;
    }

    // Stream the file line by line, so a range of a huge file never loads the rest.
    let file = match fs::File::open(&p) {
        Ok(f) => f,
        Err(e) => return ToolResult::err(e.to_string()),
    };
    let mut reader = BufReader::new(file);
    {
        let head = match reader.fill_buf() {
            Ok(h) => h,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        if head.iter().take(8192).any(|&b| b == 0) {
            return ToolResult::err(format!("{path:?} looks like a binary file"));
        }
    }
    let mut out = String::new();
    let mut buf = Vec::new();
    let mut line_no = 0usize;
    let mut more = false;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => return ToolResult::err(e.to_string()),
        }
        line_no += 1;
        if line_no < first {
            continue;
        }
        if line_no > last {
            more = true;
            break;
        }
        let text = String::from_utf8_lossy(&buf);
        let text = text.trim_end_matches(['\n', '\r']);
        if text.chars().count() > MAX_LINE_CHARS {
            let cut: String = text.chars().take(MAX_LINE_CHARS).collect();
            out.push_str(&format!("{:>6}\t{cut} ... [line truncated]\n", line_no));
        } else {
            out.push_str(&format!("{:>6}\t{text}\n", line_no));
        }
    }
    if line_no < first && !(line_no == 0 && first == 1) {
        return ToolResult::err(format!("{path:?} has only {line_no} lines"));
    }
    if capped && more {
        out.push_str(&format!(
            "... range limited to {MAX_RANGE_LINES} lines per call; continue with start_line={}\n",
            last + 1
        ));
    } else if more {
        if big {
            out.push_str("... the file continues (use start_line/end_line to read further)\n");
        } else {
            // Small file: say how many lines remain.
            let mut rest = 1usize;
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => rest += 1,
                }
            }
            out.push_str(&format!(
                "... {rest} more lines (use start_line/end_line)\n"
            ));
        }
    }
    if out.is_empty() {
        out.push_str("(empty file)");
    }
    ToolResult::ok(out)
}

fn search(root: &Path, query: &str, regex: bool, case_sensitive: bool) -> ToolResult {
    let opts = workspace::SearchOptions {
        case_sensitive,
        regex,
        whole_word: false,
    };
    // Matches in secret-bearing files are dropped: their text would otherwise reach the API.
    let found = workspace::search(root, query, &opts, 400).map(|all| {
        let total = all.len();
        let kept: Vec<_> = all
            .into_iter()
            .filter(|m| !is_sensitive_path(&rel_display(root, &m.path)))
            .collect();
        (total - kept.len(), kept)
    });
    match found {
        Err(e) => ToolResult::err(e),
        Ok((hidden, m)) if m.is_empty() => ToolResult::ok(if hidden > 0 {
            format!("No matches outside sensitive files ({hidden} hidden; read_file asks the user for those).")
        } else {
            "No matches.".to_string()
        }),
        Ok((hidden, mut m)) => {
            m.truncate(100);
            let n = m.len();
            let mut out: String = m
                .iter()
                .map(|m| {
                    let text: String = m.line_text.trim().chars().take(200).collect();
                    format!("{}:{}: {}", rel_display(root, &m.path), m.line + 1, text)
                })
                .collect::<Vec<_>>()
                .join("\n");
            if n >= 100 {
                out.push_str("\n... (stopped at 100 matches; refine the query)");
            }
            if hidden > 0 {
                out.push_str(&format!(
                    "\n({hidden} match(es) in files that may hold secrets were left out)"
                ));
            }
            ToolResult::ok(out)
        }
    }
}

fn write_file(root: &Path, path: &str, content: &str) -> ToolResult {
    let p = match resolve(root, path) {
        Ok(p) => p,
        Err(e) => return ToolResult::err(e),
    };
    if in_git_dir(root, &p) {
        return ToolResult::err("writing inside .git is not allowed");
    }
    if p.is_dir() {
        return ToolResult::err(format!("{path:?} is a directory"));
    }
    if let Some(parent) = p.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return ToolResult::err(e.to_string());
        }
    }
    match fs::write(&p, content) {
        Ok(()) => ToolResult {
            content: format!(
                "Wrote {} bytes ({} lines) to {}",
                content.len(),
                content.lines().count(),
                rel_display(root, &p)
            ),
            is_error: false,
            changed: vec![p],
        },
        Err(e) => ToolResult::err(format!("could not write {path:?}: {e}")),
    }
}

fn edit_file(root: &Path, path: &str, old: &str, new: &str, all: bool) -> ToolResult {
    let p = match resolve(root, path) {
        Ok(p) => p,
        Err(e) => return ToolResult::err(e),
    };
    if in_git_dir(root, &p) {
        return ToolResult::err("editing inside .git is not allowed");
    }
    if old.is_empty() {
        return ToolResult::err("old_text must not be empty (use write_file to create a file)");
    }
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(_) => return ToolResult::err(format!("{path:?} does not exist or is not UTF-8 text")),
    };
    // Files may use CRLF while the model writes LF; match either.
    let (text_norm, crlf) = if text.contains("\r\n") && !old.contains("\r\n") {
        (text.replace("\r\n", "\n"), true)
    } else {
        (text.clone(), false)
    };
    let count = text_norm.matches(old).count();
    if count == 0 {
        return ToolResult::err(
            "old_text was not found. It must match the file exactly, including indentation; read the file again and copy the text.",
        );
    }
    if count > 1 && !all {
        return ToolResult::err(format!(
            "old_text matches {count} places. Include more surrounding lines to make it unique, or set replace_all."
        ));
    }
    let replaced = if all {
        text_norm.replace(old, new)
    } else {
        text_norm.replacen(old, new, 1)
    };
    let out = if crlf {
        replaced.replace('\n', "\r\n")
    } else {
        replaced
    };
    match fs::write(&p, out) {
        Ok(()) => ToolResult {
            content: format!(
                "Replaced {count} occurrence(s) in {}",
                rel_display(root, &p)
            ),
            is_error: false,
            changed: vec![p],
        },
        Err(e) => ToolResult::err(format!("could not write {path:?}: {e}")),
    }
}

fn truncate_output(mut s: String) -> String {
    if s.len() > MAX_OUTPUT_BYTES {
        let head: String = s.chars().take(MAX_OUTPUT_BYTES / 2).collect();
        let tail: String = {
            let v: Vec<char> = s.chars().collect();
            v[v.len().saturating_sub(MAX_OUTPUT_BYTES / 2)..]
                .iter()
                .collect()
        };
        s = format!("{head}\n... [output truncated] ...\n{tail}");
    }
    s
}

#[cfg(windows)]
fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(windows))]
fn kill_tree(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
}

fn run_command(root: &Path, command: &str, timeout_secs: u64, cancel: &AtomicBool) -> ToolResult {
    let mut cmd;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd = Command::new("cmd");
        cmd.arg("/C").raw_arg(command).creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
    }
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ToolResult::err(format!("could not start the command: {e}")),
    };
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut readers = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let b = buf.clone();
        readers.push(std::thread::spawn(move || pump(&mut out, &b)));
    }
    if let Some(mut err) = child.stderr.take() {
        let b = buf.clone();
        readers.push(std::thread::spawn(move || pump(&mut err, &b)));
    }
    let start = Instant::now();
    let mut note = String::new();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(e) => return ToolResult::err(e.to_string()),
        }
        if cancel.load(Ordering::SeqCst) {
            kill_tree(child.id());
            let _ = child.wait();
            note = "\n[cancelled by the user]".into();
            break None;
        }
        if start.elapsed() > Duration::from_secs(timeout_secs) {
            kill_tree(child.id());
            let _ = child.wait();
            note = format!("\n[timed out after {timeout_secs}s and was killed]");
            break None;
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    for r in readers {
        let _ = r.join();
    }
    let output = String::from_utf8_lossy(&buf.lock().unwrap()).to_string();
    let output = truncate_output(output.replace("\r\n", "\n"));
    match status {
        Some(s) => {
            let code = s.code().unwrap_or(-1);
            let body = if output.trim().is_empty() {
                "(no output)".to_string()
            } else {
                output
            };
            ToolResult {
                content: format!("{body}\n[exit code {code}]"),
                is_error: code != 0,
                changed: Vec::new(),
            }
        }
        None => ToolResult::err(format!("{output}{note}")),
    }
}

fn pump(src: &mut impl Read, dst: &Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0u8; 4096];
    while let Ok(n) = src.read(&mut chunk) {
        if n == 0 {
            break;
        }
        dst.lock().unwrap().extend_from_slice(&chunk[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, input: Value) -> ToolCall {
        ToolCall {
            id: "t1".into(),
            name: name.into(),
            input,
            invalid_input: None,
        }
    }

    fn ws() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("src")).unwrap();
        fs::write(
            d.path().join("src/main.rs"),
            "fn main() {\n    println!(\"hi\");\n}\n",
        )
        .unwrap();
        fs::write(d.path().join("notes.txt"), "alpha\nbeta\nalpha\n").unwrap();
        d
    }

    fn run(d: &tempfile::TempDir, c: ToolCall) -> ToolResult {
        execute(d.path(), &c, &AtomicBool::new(false), false)
    }

    #[test]
    fn sandbox_rejects_escapes() {
        let d = ws();
        assert!(resolve(d.path(), "src/main.rs").is_ok());
        assert!(resolve(d.path(), "new/dir/file.txt").is_ok());
        assert!(resolve(d.path(), "../outside.txt").is_err());
        assert!(resolve(d.path(), "src/../../outside.txt").is_err());
        let other = tempfile::tempdir().unwrap();
        assert!(resolve(d.path(), other.path().to_str().unwrap()).is_err());
        // Absolute path *inside* the workspace is fine.
        let inside = d.path().join("notes.txt");
        assert!(resolve(d.path(), inside.to_str().unwrap()).is_ok());
    }

    #[test]
    fn read_and_list_and_search() {
        let d = ws();
        let r = run(&d, call("read_file", json!({"path": "src/main.rs"})));
        assert!(
            !r.is_error && r.content.contains("     1\tfn main() {"),
            "{}",
            r.content
        );
        let r = run(
            &d,
            call(
                "read_file",
                json!({"path": "notes.txt", "start_line": 2, "end_line": 2}),
            ),
        );
        assert!(
            r.content.trim_start().starts_with("2\tbeta"),
            "{}",
            r.content
        );
        assert!(!r.content.contains("alpha"));
        assert!(run(&d, call("read_file", json!({"path": "missing.txt"}))).is_error);
        assert!(run(&d, call("read_file", json!({"path": "../x"}))).is_error);

        let r = run(&d, call("list_files", json!({})));
        assert!(
            r.content.contains("src/")
                && r.content.contains("src/main.rs")
                && r.content.contains("notes.txt")
        );

        let r = run(&d, call("search", json!({"query": "alpha"})));
        assert!(
            r.content.contains("notes.txt:1: alpha") && r.content.contains("notes.txt:3: alpha")
        );
        assert_eq!(
            run(&d, call("search", json!({"query": "zzz"}))).content,
            "No matches."
        );
        assert!(run(&d, call("search", json!({"query": "(", "regex": true}))).is_error);
    }

    #[test]
    fn write_and_edit() {
        let d = ws();
        let r = run(
            &d,
            call(
                "write_file",
                json!({"path": "a/b/new.txt", "content": "one\ntwo\n"}),
            ),
        );
        assert!(!r.is_error && r.changed.len() == 1, "{}", r.content);
        assert_eq!(
            fs::read_to_string(d.path().join("a/b/new.txt")).unwrap(),
            "one\ntwo\n"
        );

        // Unique edit works.
        let r = run(
            &d,
            call(
                "edit_file",
                json!({"path": "src/main.rs", "old_text": "\"hi\"", "new_text": "\"hello\""}),
            ),
        );
        assert!(!r.is_error, "{}", r.content);
        assert!(fs::read_to_string(d.path().join("src/main.rs"))
            .unwrap()
            .contains("\"hello\""));
        // Ambiguous edit is refused, replace_all allows it.
        let r = run(
            &d,
            call(
                "edit_file",
                json!({"path": "notes.txt", "old_text": "alpha", "new_text": "A"}),
            ),
        );
        assert!(r.is_error && r.content.contains("2 places"));
        let r = run(
            &d,
            call(
                "edit_file",
                json!({"path": "notes.txt", "old_text": "alpha", "new_text": "A", "replace_all": true}),
            ),
        );
        assert!(!r.is_error);
        assert_eq!(
            fs::read_to_string(d.path().join("notes.txt")).unwrap(),
            "A\nbeta\nA\n"
        );
        // Missing text, missing file, escape, .git.
        assert!(
            run(
                &d,
                call(
                    "edit_file",
                    json!({"path": "notes.txt", "old_text": "nope", "new_text": "x"})
                )
            )
            .is_error
        );
        assert!(
            run(
                &d,
                call(
                    "edit_file",
                    json!({"path": "nope.txt", "old_text": "a", "new_text": "x"})
                )
            )
            .is_error
        );
        assert!(
            run(
                &d,
                call("write_file", json!({"path": "../evil.txt", "content": "x"}))
            )
            .is_error
        );
        fs::create_dir(d.path().join(".git")).unwrap();
        assert!(
            run(
                &d,
                call("write_file", json!({"path": ".git/config", "content": "x"}))
            )
            .is_error
        );
    }

    #[test]
    fn edit_matches_crlf_files() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("w.txt"), "a\r\nb\r\nc\r\n").unwrap();
        let r = run(
            &d,
            call(
                "edit_file",
                json!({"path": "w.txt", "old_text": "a\nb", "new_text": "X\nY"}),
            ),
        );
        assert!(!r.is_error, "{}", r.content);
        assert_eq!(
            fs::read_to_string(d.path().join("w.txt")).unwrap(),
            "X\r\nY\r\nc\r\n"
        );
    }

    #[test]
    fn validation_catches_bad_input() {
        let d = ws();
        assert!(run(&d, call("read_file", json!({}))).is_error);
        assert!(run(&d, call("write_file", json!({"path": "x"}))).is_error);
        assert!(run(&d, call("nope", json!({}))).is_error);
        let mut c = call("read_file", json!({}));
        c.invalid_input = Some("{\"path\": \"src/ma".into());
        let r = run(&d, c);
        assert!(r.is_error && r.content.contains("INVALID_JSON"));
    }

    #[test]
    fn risk_levels() {
        let d = ws();
        let r = |name: &str, input: Value| risk_of(d.path(), &call(name, input));
        assert_eq!(
            r("read_file", json!({"path": "src/main.rs"})),
            Risk::ReadOnly
        );
        assert_eq!(r("search", json!({"query": "x"})), Risk::ReadOnly);
        assert_eq!(r("list_files", json!({})), Risk::ReadOnly);
        assert_eq!(r("edit_file", json!({"path": "src/main.rs"})), Risk::Edit);
        assert_eq!(r("write_file", json!({"path": "new.txt"})), Risk::Edit);
        assert_eq!(r("run_command", json!({"command": "dir"})), Risk::Command);
        // Secret-bearing files need approval to read, and to write even with auto-approved edits.
        assert_eq!(r("read_file", json!({"path": ".env"})), Risk::Sensitive);
        assert_eq!(
            r("read_file", json!({"path": "./config/.ENV"})),
            Risk::Sensitive
        );
        assert_eq!(
            r("read_file", json!({"path": "src/../.env"})),
            Risk::Sensitive
        );
        assert_eq!(
            r("write_file", json!({"path": ".env.local"})),
            Risk::Sensitive
        );
        assert_eq!(
            r("edit_file", json!({"path": "keys/server.pem"})),
            Risk::Sensitive
        );
        assert_eq!(
            r("read_file", json!({"path": ".env.example"})),
            Risk::ReadOnly
        );
    }

    #[test]
    fn sensitive_path_table() {
        for p in [
            ".env",
            ".env.local",
            ".env.production",
            "app/.env",
            "prod.env",
            "C:\\proj\\.env",
            "id_rsa",
            "id_ed25519",
            "deploy.pem",
            "server.key",
            "cert.pfx",
            "store.p12",
            "my.keystore",
            ".npmrc",
            ".pypirc",
            ".netrc",
            ".git-credentials",
            "credentials",
            "credentials.json",
            "client_secret.json",
            "secrets.yaml",
            "terraform.tfstate",
            "prod.tfvars",
            "firebase-adminsdk-abc.json",
            "my-service-account.json",
            ".ssh/config",
            ".aws/config",
            "passwords.kdbx",
        ] {
            assert!(is_sensitive_path(p), "{p} should be sensitive");
        }
        for p in [
            ".env.example",
            ".env.sample",
            ".env.template",
            "src/main.rs",
            "README.md",
            "environment.rs",
            "id_rsa.pub",
            "keyboard.rs",
            "monkey.txt",
            "package.json",
            "Cargo.toml",
            "secret_santa_app/readme.md".trim_start_matches("secret_santa_app/"),
        ] {
            assert!(!is_sensitive_path(p), "{p} should not be sensitive");
        }
    }

    #[test]
    fn sensitive_files_are_refused_without_approval_and_readable_with_it() {
        let d = ws();
        fs::write(d.path().join(".env"), "API_KEY=hunter2\n").unwrap();
        let c = call("read_file", json!({"path": ".env"}));
        let denied = execute(d.path(), &c, &AtomicBool::new(false), false);
        assert!(
            denied.is_error && denied.content.contains("approval"),
            "{}",
            denied.content
        );
        assert!(!denied.content.contains("hunter2"));
        let allowed = execute(d.path(), &c, &AtomicBool::new(false), true);
        assert!(!allowed.is_error && allowed.content.contains("hunter2"));
        // Writing to it is refused the same way.
        let w = call("write_file", json!({"path": ".env", "content": "X=1"}));
        assert!(execute(d.path(), &w, &AtomicBool::new(false), false).is_error);
        assert_eq!(
            fs::read_to_string(d.path().join(".env")).unwrap(),
            "API_KEY=hunter2\n"
        );
    }

    #[test]
    fn search_leaves_out_secret_files() {
        let d = ws();
        fs::write(d.path().join(".env"), "TOKEN=findme-secret\n").unwrap();
        fs::write(d.path().join("keys.pem"), "findme-pem\n").unwrap();
        fs::write(d.path().join("notes.md"), "findme in notes\n").unwrap();
        let r = run(&d, call("search", json!({"query": "findme"})));
        assert!(
            r.content.starts_with("notes.md:1:"),
            "paths are relative: {}",
            r.content
        );
        assert!(
            !r.content.contains("TOKEN")
                && !r.content.contains("findme-pem")
                && !r.content.contains("keys.pem")
        );
        assert!(
            r.content.contains("1 match(es)") && r.content.contains("secrets"),
            "{}",
            r.content
        );
        // Only secret files match: say so instead of "No matches".
        let r = run(&d, call("search", json!({"query": "hunter-only-here-xyz"})));
        assert_eq!(r.content, "No matches.");
        fs::write(d.path().join("secrets.yaml"), "only: zzz-unique\n").unwrap();
        let r = run(&d, call("search", json!({"query": "zzz-unique"})));
        assert!(r.content.contains("hidden"), "{}", r.content);
    }

    #[test]
    fn large_files_can_be_read_by_range() {
        let d = tempfile::tempdir().unwrap();
        let big = d.path().join("big.log");
        // ~2.4 MB: 200,000 numbered lines.
        let mut text = String::new();
        for i in 1..=200_000 {
            text.push_str(&format!("line {i} of the log\n"));
        }
        fs::write(&big, &text).unwrap();
        assert!(fs::metadata(&big).unwrap().len() > MAX_READ_BYTES);
        let run = |input: Value| {
            execute(
                d.path(),
                &call("read_file", input),
                &AtomicBool::new(false),
                false,
            )
        };

        // No range on a big file: a clear message that now tells the truth.
        let r = run(json!({"path": "big.log"}));
        assert!(
            r.is_error && r.content.contains("start_line"),
            "{}",
            r.content
        );

        // A range works, deep into the file.
        let r = run(json!({"path": "big.log", "start_line": 150000, "end_line": 150002}));
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("150000\tline 150000 of the log"));
        assert!(r.content.contains("150002\tline 150002 of the log"));
        assert!(!r.content.contains("150003\t"));
        assert!(r.content.contains("the file continues"));

        // Just a start line reads up to the per-call limit.
        let r = run(json!({"path": "big.log", "start_line": 199990}));
        assert!(
            !r.is_error && r.content.contains("200000\tline 200000"),
            "{}",
            r.content
        );
        assert!(!r.content.contains("continues"));

        // Huge ranges are capped; reversed and out-of-range ones are errors.
        let r = run(json!({"path": "big.log", "start_line": 1, "end_line": 100000}));
        assert!(
            r.content.contains("limited to 2000"),
            "{}",
            &r.content[r.content.len() - 80..]
        );
        assert_eq!(r.content.matches('\t').count(), MAX_RANGE_LINES);
        assert!(run(json!({"path": "big.log", "start_line": 10, "end_line": 5})).is_error);
        let r = run(json!({"path": "big.log", "start_line": 500000}));
        assert!(
            r.is_error && r.content.contains("200000 lines"),
            "{}",
            r.content
        );
    }

    #[test]
    fn small_file_reading_still_works_and_long_lines_are_cut() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("w.txt"),
            format!("short\n{}\nlast\n", "x".repeat(5000)),
        )
        .unwrap();
        fs::write(d.path().join("e.txt"), "").unwrap();
        fs::write(d.path().join("bin.dat"), [b'a', 0, b'b']).unwrap();
        let run = |name: &str| {
            execute(
                d.path(),
                &call("read_file", json!({"path": name})),
                &AtomicBool::new(false),
                false,
            )
        };
        let r = run("w.txt");
        assert!(r.content.contains("[line truncated]") && r.content.contains("     3\tlast"));
        assert!(r.content.len() < 3000);
        assert_eq!(run("e.txt").content, "(empty file)");
        assert!(run("bin.dat").is_error);
    }

    #[test]
    fn every_definition_streams_eagerly_and_validates() {
        for t in definitions().as_array().unwrap() {
            assert_eq!(t["eager_input_streaming"], json!(true));
            let name = t["name"].as_str().unwrap();
            // Each tool is known to `validate` (an unknown tool would say so).
            let e = validate(&call(name, json!({}))).err().unwrap_or_default();
            assert!(!e.contains("unknown tool"), "{name}");
        }
    }

    #[test]
    fn run_command_captures_output_and_exit_code() {
        let d = ws();
        let r = run(
            &d,
            call("run_command", json!({"command": "echo hello-agent"})),
        );
        assert!(
            !r.is_error && r.content.contains("hello-agent") && r.content.contains("[exit code 0]"),
            "{}",
            r.content
        );
        let bad = if cfg!(windows) { "exit /b 3" } else { "exit 3" };
        let r = run(&d, call("run_command", json!({"command": bad})));
        assert!(
            r.is_error && r.content.contains("[exit code 3]"),
            "{}",
            r.content
        );
        // Runs in the workspace root.
        let pwd = if cfg!(windows) { "cd" } else { "pwd" };
        let r = run(&d, call("run_command", json!({"command": pwd})));
        let name = d.path().file_name().unwrap().to_string_lossy().to_string();
        assert!(r.content.contains(&name), "{}", r.content);
    }

    #[test]
    fn run_command_times_out_and_cancels() {
        let d = ws();
        let sleeper = if cfg!(windows) {
            "ping -n 30 127.0.0.1"
        } else {
            "sleep 30"
        };
        let start = Instant::now();
        let r = run(
            &d,
            call(
                "run_command",
                json!({"command": sleeper, "timeout_secs": 1}),
            ),
        );
        assert!(
            r.is_error && r.content.contains("timed out"),
            "{}",
            r.content
        );
        assert!(start.elapsed() < Duration::from_secs(10));

        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            c2.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        let r = execute(
            d.path(),
            &call("run_command", json!({"command": sleeper})),
            &cancel,
            true,
        );
        assert!(
            r.is_error && r.content.contains("cancelled"),
            "{}",
            r.content
        );
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn describe_summaries() {
        assert_eq!(
            describe(&call("run_command", json!({"command": "cargo test"}))),
            "run_command: cargo test"
        );
        assert_eq!(
            describe(&call("edit_file", json!({"path": "a.rs"}))),
            "edit_file a.rs"
        );
        assert!(describe(&call(
            "write_file",
            json!({"path": "a.rs", "content": "xyz"})
        ))
        .contains("3 bytes"));
    }
}
