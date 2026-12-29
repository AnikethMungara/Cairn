//! Saving the agent's conversation and undo checkpoints between sessions.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::convo::Checkpoint;

/// Keep this many undo checkpoints per project.
pub const MAX_CHECKPOINTS: usize = 20;

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// A stable per-project folder under `base`.
pub fn project_dir(base: &Path, root: &Path) -> PathBuf {
    let key = root.to_string_lossy().replace('/', "\\").to_lowercase();
    base.join(format!("{:016x}", fnv1a(&key)))
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)
}

pub fn save_conversation(dir: &Path, value: &Value) -> io::Result<()> {
    write_atomic(&dir.join("conversation.json"), value.to_string().as_bytes())
}

pub fn load_conversation(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&fs::read(dir.join("conversation.json")).ok()?).ok()
}

pub fn save_checkpoints(dir: &Path, checkpoints: &[Checkpoint]) -> io::Result<()> {
    let root = dir.join("checkpoints");
    let _ = fs::remove_dir_all(&root);
    let keep = checkpoints.len().saturating_sub(MAX_CHECKPOINTS);
    for (n, cp) in checkpoints.iter().skip(keep).enumerate() {
        let sub = root.join(format!("{n:04}"));
        fs::create_dir_all(&sub)?;
        let mut files = Vec::new();
        for (i, (path, original)) in cp.files.iter().enumerate() {
            let stored = match original {
                Some(bytes) => {
                    let name = format!("f{i}.bin");
                    fs::write(sub.join(&name), bytes)?;
                    Value::String(name)
                }
                None => Value::Null,
            };
            files.push(json!({"path": path.to_string_lossy(), "original": stored}));
        }
        let manifest = json!({"label": cp.label, "files": files});
        fs::write(sub.join("manifest.json"), manifest.to_string())?;
    }
    Ok(())
}

pub fn load_checkpoints(dir: &Path) -> Vec<Checkpoint> {
    let root = dir.join("checkpoints");
    let Ok(rd) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut subs: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subs.sort();
    let mut out = Vec::new();
    for sub in subs {
        let Some(m) = fs::read(sub.join("manifest.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let mut cp = Checkpoint::new(m["label"].as_str().unwrap_or("").to_string());
        let mut ok = true;
        for f in m["files"].as_array().into_iter().flatten() {
            let Some(path) = f["path"].as_str() else {
                ok = false;
                break;
            };
            let original = match f["original"].as_str() {
                Some(name) => match fs::read(sub.join(name)) {
                    Ok(b) => Some(b),
                    Err(_) => {
                        ok = false;
                        break;
                    }
                },
                None => None,
            };
            cp.files.push((PathBuf::from(path), original));
        }
        if ok {
            out.push(cp);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_dirs_are_stable_and_distinct() {
        let base = Path::new("C:\\data");
        let a = project_dir(base, Path::new("C:\\Projects\\Cairn"));
        assert_eq!(a, project_dir(base, Path::new("c:/projects/cairn"))); // case and slashes ignored
        assert_ne!(a, project_dir(base, Path::new("C:\\Projects\\Other")));
        assert!(a.starts_with(base));
    }

    #[test]
    fn conversation_round_trips() {
        let d = tempfile::tempdir().unwrap();
        assert!(load_conversation(d.path()).is_none());
        let v = json!({"items": [{"User": "hi"}], "messages": [{"role": "user", "content": []}]});
        save_conversation(&d.path().join("proj"), &v).unwrap();
        assert_eq!(load_conversation(&d.path().join("proj")).unwrap(), v);
        // A corrupt file is ignored, not a crash.
        fs::write(d.path().join("proj").join("conversation.json"), "{ nope").unwrap();
        assert!(load_conversation(&d.path().join("proj")).is_none());
    }

    #[test]
    fn checkpoints_round_trip_with_binary_and_missing_originals() {
        let d = tempfile::tempdir().unwrap();
        let mut a = Checkpoint::new("first");
        a.files
            .push((PathBuf::from("C:\\p\\a.txt"), Some(b"hello".to_vec())));
        a.files.push((PathBuf::from("C:\\p\\new.txt"), None));
        let mut b = Checkpoint::new("second");
        b.files
            .push((PathBuf::from("C:\\p\\bin.dat"), Some(vec![0, 255, 1, 2])));
        save_checkpoints(d.path(), &[a.clone(), b.clone()]).unwrap();
        let loaded = load_checkpoints(d.path());
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].label, "first");
        assert_eq!(loaded[0].files, a.files);
        assert_eq!(loaded[1].files, b.files);
        // Saving a shorter list replaces what was there.
        save_checkpoints(d.path(), &[b.clone()]).unwrap();
        assert_eq!(load_checkpoints(d.path()).len(), 1);
        save_checkpoints(d.path(), &[]).unwrap();
        assert!(load_checkpoints(d.path()).is_empty());
    }

    #[test]
    fn only_the_newest_checkpoints_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let cps: Vec<Checkpoint> = (0..MAX_CHECKPOINTS + 5)
            .map(|i| {
                let mut c = Checkpoint::new(format!("cp{i}"));
                c.files.push((PathBuf::from("x"), None));
                c
            })
            .collect();
        save_checkpoints(d.path(), &cps).unwrap();
        let loaded = load_checkpoints(d.path());
        assert_eq!(loaded.len(), MAX_CHECKPOINTS);
        assert_eq!(loaded[0].label, "cp5");
        assert_eq!(
            loaded.last().unwrap().label,
            format!("cp{}", MAX_CHECKPOINTS + 4)
        );
    }

    #[test]
    fn a_damaged_checkpoint_is_skipped() {
        let d = tempfile::tempdir().unwrap();
        let mut a = Checkpoint::new("ok");
        a.files.push((PathBuf::from("f"), Some(b"x".to_vec())));
        let mut b = Checkpoint::new("broken");
        b.files.push((PathBuf::from("g"), Some(b"y".to_vec())));
        save_checkpoints(d.path(), &[a, b]).unwrap();
        fs::remove_file(d.path().join("checkpoints").join("0001").join("f0.bin")).unwrap();
        let loaded = load_checkpoints(d.path());
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].label, "ok");
    }
}
