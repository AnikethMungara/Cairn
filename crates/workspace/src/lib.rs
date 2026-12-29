//! Project-level services: file listing, fuzzy matching, search and replace.

use std::fs;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use regex::{NoExpand, Regex, RegexBuilder};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
];
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub regex: bool,
    pub whole_word: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub path: PathBuf,
    /// 0-based line.
    pub line: usize,
    /// Char columns within the line.
    pub start_col: usize,
    pub end_col: usize,
    pub line_text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplaceSummary {
    pub files: usize,
    pub replacements: usize,
}

fn walker(root: &Path) -> ignore::Walk {
    WalkBuilder::new(root)
        .filter_entry(|e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()))
        })
        .build()
}

/// All files under `root` (respecting .gitignore), as paths relative to `root`.
pub fn list_files(root: &Path, limit: usize) -> Vec<PathBuf> {
    walker(root)
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .take(limit)
        .map(|e| {
            e.path()
                .strip_prefix(root)
                .unwrap_or(e.path())
                .to_path_buf()
        })
        .collect()
}

/// Subsequence fuzzy score; higher is better, `None` if `query` doesn't match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let cand: Vec<char> = candidate.chars().collect();
    let name_start = cand
        .iter()
        .rposition(|&c| c == '/' || c == '\\')
        .map_or(0, |i| i + 1);
    let mut score = 0i32;
    let mut ci = 0usize;
    let mut prev: Option<usize> = None;
    for q in query.chars().filter(|c| !c.is_whitespace()) {
        let q = q.to_ascii_lowercase();
        let found = (ci..cand.len()).find(|&i| cand[i].to_ascii_lowercase() == q)?;
        score += 1;
        if prev == Some(found.wrapping_sub(1)) {
            score += 5; // consecutive
        }
        let boundary = found == 0
            || matches!(cand[found - 1], '/' | '\\' | '_' | '-' | '.' | ' ')
            || (cand[found].is_uppercase() && cand[found - 1].is_lowercase());
        if boundary {
            score += 4;
        }
        if found >= name_start {
            score += 2; // prefer matches in the file name
        }
        prev = Some(found);
        ci = found + 1;
    }
    score -= (cand.len() as i32) / 16; // mild preference for short candidates
    Some(score)
}

/// Fuzzy-filter and rank `items`, best first.
pub fn fuzzy_filter<'a>(query: &str, items: &'a [String], limit: usize) -> Vec<&'a String> {
    if query.trim().is_empty() {
        return items.iter().take(limit).collect(); // no query: keep the given order
    }
    let mut scored: Vec<(i32, &String)> = items
        .iter()
        .filter_map(|s| fuzzy_score(query, s).map(|sc| (sc, s)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.len().cmp(&b.1.len())));
    scored.into_iter().take(limit).map(|(_, s)| s).collect()
}

fn build_regex(query: &str, opts: &SearchOptions) -> Result<Regex, String> {
    if query.is_empty() {
        return Err("empty query".into());
    }
    let mut pat = if opts.regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    if opts.whole_word {
        pat = format!(r"\b(?:{pat})\b");
    }
    RegexBuilder::new(&pat)
        .case_insensitive(!opts.case_sensitive)
        .build()
        .map_err(|e| e.to_string())
}

fn read_text(path: &Path) -> Option<String> {
    if fs::metadata(path).ok()?.len() > MAX_FILE_BYTES {
        return None;
    }
    String::from_utf8(fs::read(path).ok()?).ok()
}

fn char_col(line: &str, byte: usize) -> usize {
    line[..byte].chars().count()
}

/// Search every text file under `root`. Stops after `limit` matches.
pub fn search(
    root: &Path,
    query: &str,
    opts: &SearchOptions,
    limit: usize,
) -> Result<Vec<Match>, String> {
    let re = build_regex(query, opts)?;
    let mut out = Vec::new();
    'files: for entry in walker(root).flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Some(text) = read_text(entry.path()) else {
            continue;
        };
        for (li, line) in text.lines().enumerate() {
            for m in re.find_iter(line) {
                if m.start() == m.end() {
                    continue;
                }
                out.push(Match {
                    path: entry.path().to_path_buf(),
                    line: li,
                    start_col: char_col(line, m.start()),
                    end_col: char_col(line, m.end()),
                    line_text: line.to_string(),
                });
                if out.len() >= limit {
                    break 'files;
                }
            }
        }
    }
    Ok(out)
}

/// A match inside a single text: 0-based line and char columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextMatch {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
}

/// Find all matches of `query` in `text` (line-based, like `search`).
pub fn find_in_text(
    text: &str,
    query: &str,
    opts: &SearchOptions,
    limit: usize,
) -> Result<Vec<TextMatch>, String> {
    let re = build_regex(query, opts)?;
    let mut out = Vec::new();
    for (li, line) in text.lines().enumerate() {
        for m in re.find_iter(line) {
            if m.start() == m.end() {
                continue;
            }
            out.push(TextMatch {
                line: li,
                start_col: char_col(line, m.start()),
                end_col: char_col(line, m.end()),
            });
            if out.len() >= limit {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

/// The replacement text for the single match of `query` that starts at char
/// column `start_col` of `line` (expands `$1`-style captures in regex mode).
pub fn expand_replacement(
    line: &str,
    query: &str,
    replacement: &str,
    opts: &SearchOptions,
    start_col: usize,
) -> Result<String, String> {
    let re = build_regex(query, opts)?;
    for caps in re.captures_iter(line) {
        let m = caps.get(0).expect("group 0");
        if char_col(line, m.start()) == start_col {
            if opts.regex {
                let mut out = String::new();
                caps.expand(replacement, &mut out);
                return Ok(out);
            }
            return Ok(replacement.to_string());
        }
    }
    Err("no match at that position".into())
}

/// Replace `query` with `replacement` in one text, line by line (same semantics
/// as `search`). Returns the new text and the number of replacements.
pub fn replace_text(
    text: &str,
    query: &str,
    replacement: &str,
    opts: &SearchOptions,
) -> Result<(String, usize), String> {
    let re = build_regex(query, opts)?;
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    for chunk in text.split_inclusive('\n') {
        let body = chunk.trim_end_matches(['\n', '\r']);
        let eol = &chunk[body.len()..];
        let n = re.find_iter(body).filter(|m| m.start() != m.end()).count();
        if n == 0 {
            out.push_str(chunk);
            continue;
        }
        count += n;
        let replaced = if opts.regex {
            re.replace_all(body, replacement)
        } else {
            re.replace_all(body, NoExpand(replacement))
        };
        out.push_str(&replaced);
        out.push_str(eol);
    }
    Ok((out, count))
}

/// Replace in every text file under `root`, writing changed files back.
pub fn replace_in_files(
    root: &Path,
    query: &str,
    replacement: &str,
    opts: &SearchOptions,
) -> Result<(ReplaceSummary, Vec<PathBuf>), String> {
    build_regex(query, opts)?; // validate up front
    let mut summary = ReplaceSummary::default();
    let mut changed = Vec::new();
    for entry in walker(root).flatten() {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let Some(text) = read_text(entry.path()) else {
            continue;
        };
        let (new, n) = replace_text(&text, query, replacement, opts)?;
        if n > 0 && new != text {
            fs::write(entry.path(), new).map_err(|e| format!("{}: {e}", entry.path().display()))?;
            summary.files += 1;
            summary.replacements += n;
            changed.push(entry.path().to_path_buf());
        }
    }
    Ok((summary, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("a.rs"),
            "fn main() {\n    let Foo = 1;\n    foo(Foo);\n}\n",
        )
        .unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        fs::write(d.path().join("sub/b.txt"), "foo bar\r\nfoobar\r\n").unwrap();
        fs::create_dir(d.path().join("target")).unwrap();
        fs::write(d.path().join("target/skip.txt"), "foo").unwrap();
        fs::write(
            d.path().join("bin.dat"),
            [0xff, 0xfe, 0x00, b'f', b'o', b'o'],
        )
        .unwrap();
        d
    }

    #[test]
    fn search_case_insensitive_skips_target_and_binary() {
        let d = project();
        let m = search(d.path(), "foo", &SearchOptions::default(), 100).unwrap();
        assert_eq!(m.len(), 5); // Foo, foo, Foo in a.rs; foo, foo(bar) in b.txt
        assert!(m
            .iter()
            .all(|m| !m.path.to_string_lossy().contains("target")));
    }

    #[test]
    fn search_options() {
        let d = project();
        let cs = SearchOptions {
            case_sensitive: true,
            ..Default::default()
        };
        assert_eq!(search(d.path(), "Foo", &cs, 100).unwrap().len(), 2);
        let ww = SearchOptions {
            whole_word: true,
            ..Default::default()
        };
        assert_eq!(search(d.path(), "foo", &ww, 100).unwrap().len(), 4);
        let re = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert_eq!(search(d.path(), r"foo\w+", &re, 100).unwrap().len(), 1);
        assert!(search(d.path(), "(", &re, 100).is_err());
        assert!(search(d.path(), "", &re, 100).is_err());
    }

    #[test]
    fn match_columns_are_chars() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("u.txt"), "héllo wörld\n").unwrap();
        let m = search(d.path(), "wörld", &SearchOptions::default(), 10).unwrap();
        assert_eq!((m[0].line, m[0].start_col, m[0].end_col), (0, 6, 11));
    }

    #[test]
    fn find_in_text_matches() {
        let o = SearchOptions::default();
        let m = find_in_text(
            "foo bar
xFoo foo
",
            "foo",
            &o,
            10,
        )
        .unwrap();
        let got: Vec<_> = m.iter().map(|m| (m.line, m.start_col, m.end_col)).collect();
        assert_eq!(got, vec![(0, 0, 3), (1, 1, 4), (1, 5, 8)]);
        assert_eq!(find_in_text("aaa", "a", &o, 2).unwrap().len(), 2);
        assert!(find_in_text("x", "", &o, 2).is_err());
        let w = SearchOptions {
            whole_word: true,
            ..o
        };
        assert_eq!(find_in_text("foo xfoo foo", "foo", &w, 9).unwrap().len(), 2);
    }

    #[test]
    fn expand_replacement_cases() {
        let re = SearchOptions {
            regex: true,
            ..Default::default()
        };
        assert_eq!(
            expand_replacement("a=1 b=2", r"(\w)=(\d)", "$2:$1", &re, 4).unwrap(),
            "2:b"
        );
        let lit = SearchOptions::default();
        assert_eq!(
            expand_replacement("x foo", "foo", "$1", &lit, 2).unwrap(),
            "$1"
        );
        assert!(expand_replacement("x foo", "foo", "y", &lit, 0).is_err());
    }

    #[test]
    fn limit_is_respected() {
        let d = project();
        assert_eq!(
            search(d.path(), "foo", &SearchOptions::default(), 2)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn replace_preserves_line_endings() {
        let (t, n) = replace_text(
            "foo bar\r\nfoobar\r\n",
            "foo",
            "X",
            &SearchOptions::default(),
        )
        .unwrap();
        assert_eq!(t, "X bar\r\nXbar\r\n");
        assert_eq!(n, 2);
    }

    #[test]
    fn replace_regex_captures_and_literal_dollar() {
        let re = SearchOptions {
            regex: true,
            ..Default::default()
        };
        let (t, _) = replace_text("a=1 b=2", r"(\w)=(\d)", "$2=$1", &re).unwrap();
        assert_eq!(t, "1=a 2=b");
        let (t, _) = replace_text("cost", "cost", "$5", &SearchOptions::default()).unwrap();
        assert_eq!(t, "$5");
    }

    #[test]
    fn replace_in_files_writes_and_skips_ignored() {
        let d = project();
        let (s, changed) =
            replace_in_files(d.path(), "foo", "bar", &SearchOptions::default()).unwrap();
        assert_eq!((s.files, s.replacements), (2, 5));
        assert_eq!(changed.len(), 2);
        assert_eq!(
            fs::read_to_string(d.path().join("target/skip.txt")).unwrap(),
            "foo"
        );
        assert!(fs::read_to_string(d.path().join("a.rs"))
            .unwrap()
            .contains("bar(bar)"));
    }

    #[test]
    fn list_files_relative_and_filtered() {
        let d = project();
        let f = list_files(d.path(), 100);
        assert!(f.contains(&PathBuf::from("a.rs")));
        assert!(f.iter().all(|p| !p.starts_with("target")));
    }

    #[test]
    fn fuzzy_ranking() {
        assert!(fuzzy_score("zz", "abc").is_none());
        let a = fuzzy_score("main", "crates/app/src/main.rs").unwrap();
        let b = fuzzy_score("main", "crates/app/src/maintenance_notes.rs").unwrap();
        assert!(a > b);
        let items: Vec<String> = ["src/lib.rs", "src/main.rs", "README.md"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(fuzzy_filter("mrs", &items, 5)[0], "src/main.rs");
        let all = fuzzy_filter("", &items, 5);
        assert_eq!(all, items.iter().collect::<Vec<_>>()); // order preserved
    }
}
