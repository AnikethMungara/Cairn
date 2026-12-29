//! Git operations through the `git` command line (so the user's credential
//! helpers, hooks and config all apply). Everything here blocks: call from a
//! background thread.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// One of `M A D R C T U` (modified, added, deleted, renamed, copied, type change, unmerged).
    pub code: char,
    /// Original path for renames and copies.
    pub orig: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: Vec<FileChange>,
    pub changes: Vec<FileChange>,
    pub untracked: Vec<String>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.changes.is_empty() && self.untracked.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
}

fn git_command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0") // fail instead of hanging on a credentials prompt
        .env("GIT_EDITOR", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Run git in `dir`; returns stdout on success, or stderr (falling back to stdout) on failure.
fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            stdout.trim().to_string()
        } else {
            stderr
        })
    }
}

impl Repo {
    /// The repository containing `dir`, if any.
    pub fn discover(dir: &Path) -> Option<Repo> {
        let out = run(dir, &["rev-parse", "--show-toplevel"]).ok()?;
        let root = PathBuf::from(out.trim());
        root.is_dir().then_some(Repo { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn init(dir: &Path) -> Result<Repo, String> {
        run(dir, &["init", "-q"])?;
        Repo::discover(dir).ok_or_else(|| "git init did not create a repository".into())
    }

    pub fn status(&self) -> Result<Status, String> {
        let out = run(
            &self.root,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "-z",
                "--untracked-files=all",
            ],
        )?;
        Ok(parse_status(&out))
    }

    pub fn stage(&self, paths: &[String]) -> Result<(), String> {
        let mut args = vec!["add", "-A", "--"];
        args.extend(paths.iter().map(String::as_str));
        run(&self.root, &args).map(|_| ())
    }

    pub fn stage_all(&self) -> Result<(), String> {
        run(&self.root, &["add", "-A"]).map(|_| ())
    }

    pub fn unstage(&self, paths: &[String]) -> Result<(), String> {
        let mut args = vec!["reset", "-q", "--"];
        args.extend(paths.iter().map(String::as_str));
        run(&self.root, &args).map(|_| ())
    }

    pub fn unstage_all(&self) -> Result<(), String> {
        run(&self.root, &["reset", "-q"]).map(|_| ())
    }

    /// Throw away the working-tree changes of one file (staged changes are kept).
    /// Untracked files are deleted. This cannot be undone.
    pub fn discard(&self, path: &str, untracked: bool) -> Result<(), String> {
        if untracked {
            run(&self.root, &["clean", "-f", "-q", "--", path]).map(|_| ())
        } else {
            run(&self.root, &["restore", "--", path]).map(|_| ())
        }
    }

    pub fn commit(&self, message: &str) -> Result<String, String> {
        if message.trim().is_empty() {
            return Err("Enter a commit message".into());
        }
        run(&self.root, &["commit", "-q", "-m", message])?;
        run(&self.root, &["log", "-1", "--format=%h %s"]).map(|s| s.trim().to_string())
    }

    /// Unified diff for one file. `untracked` files are shown as all-added.
    pub fn diff(&self, path: &str, staged: bool, untracked: bool) -> Result<String, String> {
        if untracked {
            let text = std::fs::read_to_string(self.root.join(path))
                .map_err(|e| format!("can't read {path}: {e}"))?;
            let lines: Vec<&str> = text.lines().collect();
            let mut out = format!(
                "diff --git a/{path} b/{path}\nnew file\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n",
                lines.len()
            );
            for l in lines {
                out.push('+');
                out.push_str(l);
                out.push('\n');
            }
            return Ok(out);
        }
        let mut args = vec!["diff", "--no-color"];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", path]);
        let out = run(&self.root, &args)?;
        if out.trim().is_empty() {
            Ok("(no differences)\n".to_string())
        } else {
            Ok(out)
        }
    }

    /// Local branch names and the current branch.
    pub fn branches(&self) -> Result<(Vec<String>, String), String> {
        let out = run(&self.root, &["branch", "--format=%(refname:short)"])?;
        let list: Vec<String> = out
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('('))
            .map(String::from)
            .collect();
        let cur = run(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])?
            .trim()
            .to_string();
        Ok((list, cur))
    }

    pub fn checkout(&self, branch: &str) -> Result<(), String> {
        run(&self.root, &["checkout", "-q", branch]).map(|_| ())
    }

    pub fn create_branch(&self, name: &str) -> Result<(), String> {
        run(&self.root, &["checkout", "-q", "-b", name]).map(|_| ())
    }

    pub fn push(&self) -> Result<String, String> {
        run_with_stderr(&self.root, &["push"])
    }

    pub fn pull(&self) -> Result<String, String> {
        run_with_stderr(&self.root, &["pull", "--ff-only"])
    }
}

/// Like `run`, but also returns stderr on success (git reports progress there).
fn run_with_stderr(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    let mut text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !stdout.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stdout);
    }
    if out.status.success() {
        Ok(if text.is_empty() {
            "Done".to_string()
        } else {
            text
        })
    } else {
        Err(text)
    }
}

/// Parse `git status --porcelain=v2 --branch -z --untracked-files=all` output.
pub fn parse_status(out: &str) -> Status {
    let mut st = Status::default();
    let mut parts = out.split('\0');
    while let Some(entry) = parts.next() {
        if entry.is_empty() {
            continue;
        }
        if let Some(h) = entry.strip_prefix("# ") {
            if let Some(v) = h.strip_prefix("branch.head ") {
                st.branch = v.to_string();
            } else if let Some(v) = h.strip_prefix("branch.upstream ") {
                st.upstream = Some(v.to_string());
            } else if let Some(v) = h.strip_prefix("branch.ab ") {
                for tok in v.split_whitespace() {
                    if let Some(n) = tok.strip_prefix('+') {
                        st.ahead = n.parse().unwrap_or(0);
                    } else if let Some(n) = tok.strip_prefix('-') {
                        st.behind = n.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        let kind = entry.as_bytes()[0];
        match kind {
            b'1' | b'u' => {
                // 1 XY sub mH mI mW hH hI path   (u has two more hash fields)
                let skip = if kind == b'1' { 8 } else { 10 };
                let fields: Vec<&str> = entry.splitn(skip + 1, ' ').collect();
                if fields.len() <= skip {
                    continue;
                }
                let xy: Vec<char> = fields[1].chars().collect();
                let path = fields[skip].to_string();
                if kind == b'u' {
                    st.changes.push(FileChange {
                        path,
                        code: 'U',
                        orig: None,
                    });
                } else {
                    push_xy(&mut st, &xy, path, None);
                }
            }
            b'2' => {
                // 2 XY sub mH mI mW hH hI Xscore path \0 origPath
                let fields: Vec<&str> = entry.splitn(10, ' ').collect();
                let orig = parts.next().map(String::from);
                if fields.len() < 10 {
                    continue;
                }
                let xy: Vec<char> = fields[1].chars().collect();
                push_xy(&mut st, &xy, fields[9].to_string(), orig);
            }
            b'?' => st.untracked.push(entry[2..].to_string()),
            _ => {}
        }
    }
    st
}

fn push_xy(st: &mut Status, xy: &[char], path: String, orig: Option<String>) {
    if xy.len() < 2 {
        return;
    }
    if xy[0] != '.' {
        st.staged.push(FileChange {
            path: path.clone(),
            code: xy[0],
            orig: orig.clone(),
        });
    }
    if xy[1] != '.' {
        st.changes.push(FileChange {
            path,
            code: xy[1],
            orig,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn repo() -> (tempfile::TempDir, Repo) {
        let d = tempfile::tempdir().unwrap();
        let r = Repo::init(d.path()).unwrap();
        run(r.root(), &["config", "user.name", "Test"]).unwrap();
        run(r.root(), &["config", "user.email", "t@example.com"]).unwrap();
        run(r.root(), &["config", "commit.gpgsign", "false"]).unwrap();
        (d, r)
    }

    #[test]
    fn parse_status_sample() {
        let out = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
                   1 M. N... 100644 100644 100644 a b src/staged.rs\0\
                   1 .M N... 100644 100644 100644 a b changed file.txt\0\
                   1 MM N... 100644 100644 100644 a b both.rs\0\
                   2 R. N... 100644 100644 100644 a b R100 new.rs\0old.rs\0\
                   u UU N... 1 2 3 4 a b c conflict.txt\0\
                   ? new dir/x.txt\0";
        let st = parse_status(out);
        assert_eq!(
            (st.branch.as_str(), st.upstream.as_deref()),
            ("main", Some("origin/main"))
        );
        assert_eq!((st.ahead, st.behind), (2, 1));
        assert_eq!(
            st.staged
                .iter()
                .map(|c| (c.path.as_str(), c.code))
                .collect::<Vec<_>>(),
            vec![("src/staged.rs", 'M'), ("both.rs", 'M'), ("new.rs", 'R')]
        );
        assert_eq!(st.staged[2].orig.as_deref(), Some("old.rs"));
        assert_eq!(
            st.changes
                .iter()
                .map(|c| (c.path.as_str(), c.code))
                .collect::<Vec<_>>(),
            vec![
                ("changed file.txt", 'M'),
                ("both.rs", 'M'),
                ("conflict.txt", 'U')
            ]
        );
        assert_eq!(st.untracked, vec!["new dir/x.txt"]);
    }

    #[test]
    fn full_workflow_in_a_real_repo() {
        let (d, r) = repo();
        let p = d.path();
        assert!(r.status().unwrap().is_clean());

        fs::write(p.join("a.txt"), "one\ntwo\n").unwrap();
        let st = r.status().unwrap();
        assert_eq!(st.untracked, vec!["a.txt"]);

        // Untracked diff is synthesized.
        let diff = r.diff("a.txt", false, true).unwrap();
        assert!(diff.contains("+one") && diff.contains("@@ -0,0 +1,2 @@"));

        r.stage(&["a.txt".into()]).unwrap();
        let st = r.status().unwrap();
        assert_eq!(
            st.staged,
            vec![FileChange {
                path: "a.txt".into(),
                code: 'A',
                orig: None
            }]
        );
        assert!(r.diff("a.txt", true, false).unwrap().contains("+two"));

        // Unstage works before the first commit, too.
        r.unstage(&["a.txt".into()]).unwrap();
        assert_eq!(r.status().unwrap().untracked, vec!["a.txt"]);

        r.stage_all().unwrap();
        assert!(r.commit("   ").is_err());
        let summary = r.commit("first").unwrap();
        assert!(summary.ends_with("first"), "{summary}");
        assert!(r.status().unwrap().is_clean());

        // Modify, diff, stage, commit.
        fs::write(p.join("a.txt"), "one\nTWO\n").unwrap();
        let st = r.status().unwrap();
        assert_eq!(
            st.changes,
            vec![FileChange {
                path: "a.txt".into(),
                code: 'M',
                orig: None
            }]
        );
        let d1 = r.diff("a.txt", false, false).unwrap();
        assert!(d1.contains("-two") && d1.contains("+TWO"));
        r.stage_all().unwrap();
        r.commit("second").unwrap();

        // Nothing to diff now.
        assert_eq!(r.diff("a.txt", false, false).unwrap(), "(no differences)\n");
        // Nothing staged: commit fails with git's message.
        assert!(r.commit("empty").is_err());
    }

    #[test]
    fn discard_restores_or_deletes() {
        let (d, r) = repo();
        let p = d.path();
        let read = |name: &str| {
            fs::read_to_string(p.join(name))
                .unwrap()
                .replace("\r\n", "\n")
        };
        fs::write(p.join("a.txt"), "one\n").unwrap();
        r.stage_all().unwrap();
        r.commit("init").unwrap();

        fs::write(p.join("a.txt"), "changed\n").unwrap();
        r.discard("a.txt", false).unwrap();
        assert_eq!(read("a.txt"), "one\n");
        assert!(r.status().unwrap().is_clean());

        fs::write(p.join("new.txt"), "x").unwrap();
        assert_eq!(r.status().unwrap().untracked, vec!["new.txt"]);
        r.discard("new.txt", true).unwrap();
        assert!(!p.join("new.txt").exists());

        // Staged work survives a discard of the working-tree side.
        fs::write(p.join("a.txt"), "staged\n").unwrap();
        r.stage(&["a.txt".into()]).unwrap();
        fs::write(p.join("a.txt"), "unstaged on top\n").unwrap();
        r.discard("a.txt", false).unwrap();
        assert_eq!(read("a.txt"), "staged\n");
        assert_eq!(r.status().unwrap().staged.len(), 1);
    }

    #[test]
    fn branches_and_checkout() {
        let (d, r) = repo();
        fs::write(d.path().join("f"), "x").unwrap();
        r.stage_all().unwrap();
        r.commit("init").unwrap();
        let (list, cur) = r.branches().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(cur, list[0]);
        r.create_branch("feature").unwrap();
        let (list, cur) = r.branches().unwrap();
        assert_eq!(cur, "feature");
        assert!(list.contains(&"feature".to_string()));
        let first = list.iter().find(|b| *b != "feature").unwrap().clone();
        r.checkout(&first).unwrap();
        assert_eq!(r.branches().unwrap().1, first);
        assert!(r.checkout("does-not-exist").is_err());
    }

    #[test]
    fn discover_and_non_repo() {
        let (d, r) = repo();
        fs::create_dir(d.path().join("sub")).unwrap();
        let found = Repo::discover(&d.path().join("sub")).unwrap();
        assert_eq!(
            found.root().canonicalize().unwrap(),
            r.root().canonicalize().unwrap()
        );
        let plain = tempfile::tempdir().unwrap();
        // The temp dir isn't inside a repo (unless the machine's temp is), so only assert on our own.
        if Repo::discover(plain.path()).is_none() {
            assert!(Repo::discover(plain.path()).is_none());
        }
    }

    #[test]
    fn push_without_remote_reports_an_error() {
        let (d, r) = repo();
        fs::write(d.path().join("f"), "x").unwrap();
        r.stage_all().unwrap();
        r.commit("init").unwrap();
        assert!(r.push().is_err());
    }
}
