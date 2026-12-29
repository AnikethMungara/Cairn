//! Editor commands and the keymap that binds key chords to them.

use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

pub mod settings;

macro_rules! commands {
    ($( $variant:ident, $id:literal, $title:literal, [$($key:literal),*]; )*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Command { $($variant),* }

        impl Command {
            pub const ALL: &'static [Command] = &[$(Command::$variant),*];

            /// Stable snake_case id used in keybinding files.
            pub fn id(self) -> &'static str {
                match self { $(Command::$variant => $id),* }
            }

            /// Human-readable title shown in the command palette.
            pub fn title(self) -> &'static str {
                match self { $(Command::$variant => $title),* }
            }

            pub fn from_id(id: &str) -> Option<Command> {
                match id { $($id => Some(Command::$variant),)* _ => None }
            }

            fn default_keys(self) -> &'static [&'static str] {
                match self { $(Command::$variant => &[$($key),*]),* }
            }
        }
    };
}

commands! {
    Save,            "save",              "File: Save",                    ["ctrl-s"];
    CloseTab,        "close_tab",         "View: Close Tab",               ["ctrl-w"];
    NextTab,         "next_tab",          "View: Next Tab",                ["ctrl-tab", "ctrl-pagedown"];
    PrevTab,         "prev_tab",          "View: Previous Tab",            ["ctrl-shift-tab", "ctrl-pageup"];
    SplitRight,      "split_right",       "View: Split Right",             ["ctrl-\\"];
    SplitDown,       "split_down",        "View: Split Down",              ["ctrl-alt-\\"];
    CloseSplit,      "close_split",       "View: Close Split",             ["ctrl-shift-\\"];
    FocusNextPane,   "focus_next_pane",   "View: Focus Next Pane",         ["ctrl-2"];
    ToggleSidebar,   "toggle_sidebar",    "View: Toggle Sidebar",          ["ctrl-b"];
    ShowExplorer,    "show_explorer",     "View: Show Explorer",           ["ctrl-shift-e"];
    ShowSearch,      "show_search",       "Search: Find in Project",       ["ctrl-shift-f"];
    CommandPalette,  "command_palette",   "View: Command Palette",         ["ctrl-shift-p", "f1"];
    QuickOpen,       "quick_open",        "File: Go to File...",           ["ctrl-p"];
    Undo,            "undo",              "Edit: Undo",                    ["ctrl-z"];
    Redo,            "redo",              "Edit: Redo",                    ["ctrl-y", "ctrl-shift-z"];
    SelectAll,       "select_all",        "Edit: Select All",              ["ctrl-a"];
    Copy,            "copy",              "Edit: Copy",                    ["ctrl-c"];
    Cut,             "cut",               "Edit: Cut",                     ["ctrl-x"];
    Paste,           "paste",             "Edit: Paste",                   ["ctrl-v"];
    Find,            "find",              "Edit: Find in File",            ["ctrl-f"];
    FindNext,        "find_next",         "Edit: Find Next",               ["f3", "ctrl-g"];
    FindPrev,        "find_prev",         "Edit: Find Previous",           ["shift-f3"];
    MoveTabLeft,     "move_tab_left",     "View: Move Tab Left",           ["ctrl-shift-pageup"];
    MoveTabRight,    "move_tab_right",    "View: Move Tab Right",          ["ctrl-shift-pagedown"];
    Replace,         "replace",           "Edit: Replace in File",         ["ctrl-h"];
    NewFile,         "new_file",          "File: New Untitled File",       ["ctrl-n"];
    SaveAs,          "save_as",           "File: Save As...",              ["ctrl-shift-s"];
    OpenFolder,      "open_folder",       "File: Open Folder...",          ["ctrl-shift-o"];
    ReloadFromDisk,  "reload_from_disk",  "File: Reload from Disk",        [];
    ExplorerNewFile, "explorer_new_file", "Explorer: New File...",         [];
    ExplorerNewFolder, "explorer_new_folder", "Explorer: New Folder...",   [];
    ExplorerRename,  "explorer_rename",   "Explorer: Rename...",           ["f2"];
    ExplorerDelete,  "explorer_delete",   "Explorer: Delete (Recycle Bin)", [];
    OpenSettings,    "open_settings",     "Preferences: Open Settings",    [];
    ToggleTerminal,  "toggle_terminal",   "Terminal: Toggle Terminal",     ["ctrl-`"];
    NewTerminal,     "new_terminal",      "Terminal: New Terminal",        [];
    CloseTerminal,   "close_terminal",    "Terminal: Kill Terminal",       [];
    ShowGit,         "show_git",          "Git: Show Source Control",      ["ctrl-shift-g"];
    GitRefresh,      "git_refresh",       "Git: Refresh",                  [];
    GitCommit,       "git_commit",        "Git: Commit",                   [];
    GitStageAll,     "git_stage_all",     "Git: Stage All Changes",        [];
    GitUnstageAll,   "git_unstage_all",   "Git: Unstage All Changes",      [];
    GitPush,         "git_push",          "Git: Push",                     [];
    GitPull,         "git_pull",          "Git: Pull (fast-forward only)", [];
    GitCheckout,     "git_checkout",      "Git: Checkout Branch...",       [];
    GitNewBranch,    "git_new_branch",    "Git: Create Branch...",         [];
    ToggleWordWrap,  "toggle_word_wrap",  "View: Toggle Word Wrap",        ["alt-shift-w"];
    ShowAgent,       "agent_open",        "Agent: Open Chat",              ["ctrl-shift-a"];
    AgentSetKey,     "agent_set_key",     "Agent: Set API Key...",         [];
    AgentClearKey,   "agent_clear_key",   "Agent: Remove Stored API Key",  [];
    AgentNewChat,    "agent_new_chat",    "Agent: New Chat",               [];
    AgentStop,       "agent_stop",        "Agent: Stop",                   [];
    AgentRevert,     "agent_revert",      "Agent: Undo Last Run's File Changes", [];
    OpenKeybindings, "open_keybindings",  "Preferences: Open Keybindings", [];
    ReloadKeybindings, "reload_keybindings", "Preferences: Reload Keybindings", [];
}

/// A key plus modifiers. `ctrl` also covers the platform (Cmd/Win) key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl Chord {
    pub fn new(ctrl: bool, shift: bool, alt: bool, key: &str) -> Chord {
        Chord {
            ctrl,
            shift,
            alt,
            key: key.to_lowercase(),
        }
    }

    /// Parse e.g. "ctrl-shift-p", "ctrl-\\", "alt-f4", "ctrl--".
    pub fn parse(s: &str) -> Result<Chord, String> {
        let mut rest = s.trim();
        let (mut ctrl, mut shift, mut alt) = (false, false, false);
        loop {
            let lower = rest.to_lowercase();
            let Some((head, tail)) = lower.split_once('-') else {
                break;
            };
            if tail.is_empty() {
                break; // the key itself is "-"
            }
            match head {
                "ctrl" | "control" | "cmd" | "super" | "win" => ctrl = true,
                "shift" => shift = true,
                "alt" | "option" => alt = true,
                _ => break,
            }
            rest = &rest[head.len() + 1..];
        }
        if rest.is_empty() {
            return Err(format!("no key in binding {s:?}"));
        }
        Ok(Chord::new(ctrl, shift, alt, rest))
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            write!(f, "Ctrl+")?;
        }
        if self.shift {
            write!(f, "Shift+")?;
        }
        if self.alt {
            write!(f, "Alt+")?;
        }
        let mut cs = self.key.chars();
        match (cs.next(), self.key.chars().count()) {
            (Some(c), 1) => write!(f, "{}", c.to_uppercase()),
            (Some(c), _) => write!(f, "{}{}", c.to_uppercase(), cs.as_str()),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct KeymapFile {
    #[serde(default)]
    keybindings: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: HashMap<Chord, Command>,
}

impl Keymap {
    pub fn defaults() -> Keymap {
        let mut bindings = HashMap::new();
        for &c in Command::ALL {
            for k in c.default_keys() {
                bindings.insert(Chord::parse(k).expect("valid default binding"), c);
            }
        }
        Keymap { bindings }
    }

    /// Defaults overlaid with a TOML file:
    ///
    /// ```toml
    /// [keybindings]
    /// "ctrl-k" = "command_palette"
    /// "ctrl-p" = "none"          # unbind
    /// ```
    ///
    /// Returns the keymap plus a warning per bad entry (bad entries are skipped).
    pub fn from_toml(src: &str) -> Result<(Keymap, Vec<String>), String> {
        let file: KeymapFile = toml::from_str(src).map_err(|e| e.to_string())?;
        let mut km = Keymap::defaults();
        let mut warnings = Vec::new();
        for (key, cmd) in file.keybindings {
            let chord = match Chord::parse(&key) {
                Ok(c) => c,
                Err(e) => {
                    warnings.push(e);
                    continue;
                }
            };
            if cmd == "none" {
                km.bindings.remove(&chord);
            } else if let Some(c) = Command::from_id(&cmd) {
                km.bindings.insert(chord, c);
            } else {
                warnings.push(format!("unknown command {cmd:?} for {key:?}"));
            }
        }
        Ok((km, warnings))
    }

    pub fn lookup(&self, chord: &Chord) -> Option<Command> {
        self.bindings.get(chord).copied()
    }

    /// Display string for a command: its first default key if still bound,
    /// otherwise the shortest current binding.
    pub fn shortcut_for(&self, cmd: Command) -> Option<String> {
        if let Some(first) = cmd
            .default_keys()
            .first()
            .and_then(|k| Chord::parse(k).ok())
        {
            if self.bindings.get(&first) == Some(&cmd) {
                return Some(first.to_string());
            }
        }
        let mut all: Vec<String> = self
            .bindings
            .iter()
            .filter(|(_, &c)| c == cmd)
            .map(|(k, _)| k.to_string())
            .collect();
        all.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
        all.into_iter().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords() {
        assert_eq!(
            Chord::parse("ctrl-shift-p").unwrap(),
            Chord::new(true, true, false, "p")
        );
        assert_eq!(
            Chord::parse("Ctrl-\\").unwrap(),
            Chord::new(true, false, false, "\\")
        );
        assert_eq!(
            Chord::parse("ctrl--").unwrap(),
            Chord::new(true, false, false, "-")
        );
        assert_eq!(
            Chord::parse("f1").unwrap(),
            Chord::new(false, false, false, "f1")
        );
        assert_eq!(Chord::parse("alt-shift-tab").unwrap().key, "tab");
        assert_eq!(Chord::parse("ctrl-").unwrap().key, "ctrl-"); // degenerate input is taken literally
        assert!(Chord::parse("").is_err());
    }

    #[test]
    fn default_bindings_resolve() {
        let km = Keymap::defaults();
        assert_eq!(
            km.lookup(&Chord::parse("ctrl-s").unwrap()),
            Some(Command::Save)
        );
        assert_eq!(
            km.lookup(&Chord::parse("ctrl-shift-z").unwrap()),
            Some(Command::Redo)
        );
        assert_eq!(km.lookup(&Chord::parse("ctrl-q").unwrap()), None);
    }

    #[test]
    fn user_overrides_unbinds_and_warnings() {
        let src = r#"
            [keybindings]
            "ctrl-k" = "command_palette"
            "ctrl-p" = "none"
            "ctrl-9" = "does_not_exist"
        "#;
        let (km, warns) = Keymap::from_toml(src).unwrap();
        assert_eq!(
            km.lookup(&Chord::parse("ctrl-k").unwrap()),
            Some(Command::CommandPalette)
        );
        assert_eq!(km.lookup(&Chord::parse("ctrl-p").unwrap()), None);
        assert_eq!(warns.len(), 1);
        assert!(Keymap::from_toml("not [valid").is_err());
    }

    #[test]
    fn ids_roundtrip_and_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for &c in Command::ALL {
            assert_eq!(Command::from_id(c.id()), Some(c));
            assert!(seen.insert(c.id()));
        }
    }

    #[test]
    fn shortcut_display() {
        let km = Keymap::defaults();
        assert_eq!(km.shortcut_for(Command::Save).as_deref(), Some("Ctrl+S"));
        assert_eq!(
            km.shortcut_for(Command::QuickOpen).as_deref(),
            Some("Ctrl+P")
        );
        assert_eq!(
            km.shortcut_for(Command::CommandPalette).as_deref(),
            Some("Ctrl+Shift+P")
        );
        let (km2, _) = Keymap::from_toml("[keybindings]\n\"ctrl-shift-p\" = \"none\"").unwrap();
        assert_eq!(
            km2.shortcut_for(Command::CommandPalette).as_deref(),
            Some("F1")
        );
    }

    #[test]
    fn no_duplicate_default_chords() {
        let mut seen = std::collections::HashSet::new();
        for &c in Command::ALL {
            for k in c.default_keys() {
                assert!(
                    seen.insert(Chord::parse(k).unwrap()),
                    "duplicate default chord {k}"
                );
            }
        }
    }
}
