//! Tree-sitter syntax highlighting: text in, per-line colored spans out.

use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// Highlight categories (index into `NAMES`).
pub const NAMES: &[&str] = &[
    "keyword",
    "function",
    "function.builtin",
    "function.method",
    "type",
    "type.builtin",
    "constructor",
    "string",
    "string.special",
    "escape",
    "number",
    "constant",
    "constant.builtin",
    "comment",
    "operator",
    "property",
    "variable",
    "variable.builtin",
    "variable.parameter",
    "attribute",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "tag",
    "label",
    "embedded",
    "module",
    "boolean",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Json,
    Toml,
}

impl Lang {
    pub fn from_path(path: &Path) -> Option<Lang> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "rs" => Some(Lang::Rust),
            "py" | "pyw" => Some(Lang::Python),
            "js" | "mjs" | "cjs" | "jsx" => Some(Lang::JavaScript),
            "ts" | "tsx" => Some(Lang::TypeScript),
            "json" => Some(Lang::Json),
            "toml" => Some(Lang::Toml),
            _ => None,
        }
    }
}

/// A highlighted span within one line; columns are in chars.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub cols: Range<usize>,
    pub kind: usize,
}

fn build(lang: Lang) -> Option<HighlightConfiguration> {
    let (language, name, query): (tree_sitter::Language, &str, String) = match lang {
        Lang::Rust => (
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            tree_sitter_rust::HIGHLIGHTS_QUERY.to_string(),
        ),
        Lang::Python => (
            tree_sitter_python::LANGUAGE.into(),
            "python",
            tree_sitter_python::HIGHLIGHTS_QUERY.to_string(),
        ),
        Lang::JavaScript => (
            tree_sitter_javascript::LANGUAGE.into(),
            "javascript",
            tree_sitter_javascript::HIGHLIGHT_QUERY.to_string(),
        ),
        Lang::TypeScript => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "typescript",
            // The TS query only adds to the JS one.
            format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            ),
        ),
        Lang::Json => (
            tree_sitter_json::LANGUAGE.into(),
            "json",
            tree_sitter_json::HIGHLIGHTS_QUERY.to_string(),
        ),
        Lang::Toml => (
            tree_sitter_toml_ng::LANGUAGE.into(),
            "toml",
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY.to_string(),
        ),
    };
    let mut cfg = HighlightConfiguration::new(language, name, &query, "", "").ok()?;
    cfg.configure(NAMES);
    Some(cfg)
}

fn config(lang: Lang) -> Option<&'static HighlightConfiguration> {
    static CACHE: [OnceLock<Option<HighlightConfiguration>>; 6] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];
    let idx = lang as usize;
    CACHE[idx].get_or_init(|| build(lang)).as_ref()
}

/// Highlight `text`; returns one `Vec<Span>` per line (split on '\n').
/// Returns empty spans per line if the grammar fails to load or parse.
pub fn highlight(lang: Lang, text: &str) -> Vec<Vec<Span>> {
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut lines: Vec<Vec<Span>> = vec![Vec::new(); line_starts.len()];

    let Some(cfg) = config(lang) else {
        return lines;
    };
    let mut hl = Highlighter::new();
    let Ok(events) = hl.highlight(cfg, text.as_bytes(), None, None, |_| None) else {
        return lines;
    };

    let mut stack: Vec<usize> = Vec::new();
    for ev in events {
        let Ok(ev) = ev else { return lines };
        match ev {
            HighlightEvent::HighlightStart(h) => stack.push(h.0),
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => {
                let Some(&kind) = stack.last() else { continue };
                // Split the byte range across lines.
                let mut s = start;
                while s < end {
                    let li = line_starts.partition_point(|&ls| ls <= s) - 1;
                    let line_start = line_starts[li];
                    let line_end = line_starts.get(li + 1).copied().unwrap_or(text.len());
                    let e = end.min(line_end);
                    let a = text[line_start..s].chars().count();
                    let b = a + text[s..e].trim_end_matches('\n').chars().count();
                    if b > a {
                        lines[li].push(Span { cols: a..b, kind });
                    }
                    s = e;
                }
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_name(s: &Span) -> &'static str {
        NAMES[s.kind]
    }

    #[test]
    fn rust_keywords_and_strings() {
        let lines = highlight(Lang::Rust, "fn main() {\n    let s = \"hi\";\n}\n");
        assert_eq!(lines.len(), 4);
        assert!(lines[0]
            .iter()
            .any(|s| kind_name(s) == "keyword" && s.cols == (0..2)));
        assert!(lines[1].iter().any(|s| kind_name(s) == "string"));
    }

    #[test]
    fn python_and_comments() {
        let lines = highlight(Lang::Python, "def f():\n    # note\n    return 1\n");
        assert!(lines[0].iter().any(|s| kind_name(s) == "keyword"));
        assert!(lines[1].iter().any(|s| kind_name(s) == "comment"));
    }

    #[test]
    fn multiline_span_is_split_per_line() {
        let lines = highlight(Lang::Rust, "/* a\nb */ fn x() {}");
        assert!(lines[0].iter().any(|s| kind_name(s) == "comment"));
        assert!(lines[1].iter().any(|s| kind_name(s) == "comment"));
    }

    #[test]
    fn unicode_columns_are_chars() {
        let lines = highlight(Lang::Rust, "let é = \"ü\";");
        let st = lines[0].iter().find(|s| kind_name(s) == "string").unwrap();
        assert_eq!(st.cols, 8..11);
    }

    #[test]
    fn all_languages_load() {
        for l in [
            Lang::Rust,
            Lang::Python,
            Lang::JavaScript,
            Lang::TypeScript,
            Lang::Json,
            Lang::Toml,
        ] {
            assert!(config(l).is_some(), "{l:?} failed to build");
        }
    }

    #[test]
    fn detects_language_from_path() {
        assert_eq!(Lang::from_path(Path::new("a/b.rs")), Some(Lang::Rust));
        assert_eq!(Lang::from_path(Path::new("x.TSX")), Some(Lang::TypeScript));
        assert_eq!(Lang::from_path(Path::new("README")), None);
    }
}
