//! User settings (`settings.toml`).

use serde::Deserialize;

pub const DEFAULT_FONT_FAMILY: &str = "Consolas";
pub const DEFAULT_AGENT_MODEL: &str = "claude-opus-5-5";
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Editor font size in px (8..=40). The editor assumes a monospace font.
    pub font_size: f32,
    pub font_family: String,
    /// Spaces per indent level (1..=8).
    pub tab_size: usize,
    /// Insert spaces (true) or a tab character (false) for the Tab key.
    pub insert_spaces: bool,
    /// Program for new terminals (default: PowerShell).
    pub terminal_shell: Option<String>,
    /// Soft-wrap long lines at the pane width.
    pub word_wrap: bool,
    /// Claude model for the agent.
    pub agent_model: String,
    /// `low` | `medium` | `high` | `xhigh` | `max`.
    pub agent_effort: String,
    /// API endpoint override (for proxies and tests).
    pub agent_base_url: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font_size: 14.0,
            font_family: DEFAULT_FONT_FAMILY.to_string(),
            tab_size: 4,
            insert_spaces: true,
            terminal_shell: None,
            word_wrap: false,
            agent_model: DEFAULT_AGENT_MODEL.to_string(),
            agent_effort: "high".to_string(),
            agent_base_url: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct SettingsFile {
    font_size: Option<f32>,
    font_family: Option<String>,
    tab_size: Option<usize>,
    insert_spaces: Option<bool>,
    terminal_shell: Option<String>,
    word_wrap: Option<bool>,
    agent_model: Option<String>,
    agent_effort: Option<String>,
    agent_base_url: Option<String>,
}

impl Settings {
    /// Parse a TOML settings file. Missing keys keep their defaults; values
    /// outside the allowed range are clamped and reported as warnings.
    pub fn from_toml(src: &str) -> Result<(Settings, Vec<String>), String> {
        let f: SettingsFile = toml::from_str(src).map_err(|e| e.to_string())?;
        let mut s = Settings::default();
        let mut warnings = Vec::new();
        if let Some(v) = f.font_size {
            if (8.0..=40.0).contains(&v) {
                s.font_size = v;
            } else {
                warnings.push(format!(
                    "font_size {v} out of range 8..40 (using {})",
                    s.font_size
                ));
            }
        }
        if let Some(v) = f.tab_size {
            if (1..=8).contains(&v) {
                s.tab_size = v;
            } else {
                warnings.push(format!(
                    "tab_size {v} out of range 1..8 (using {})",
                    s.tab_size
                ));
            }
        }
        if let Some(v) = f.font_family.filter(|v| !v.trim().is_empty()) {
            s.font_family = v;
        }
        if let Some(v) = f.insert_spaces {
            s.insert_spaces = v;
        }
        s.terminal_shell = f.terminal_shell.filter(|v| !v.trim().is_empty());
        if let Some(m) = f.agent_model.filter(|m| !m.trim().is_empty()) {
            s.agent_model = m.trim().to_string();
        }
        if let Some(e) = f.agent_effort {
            if EFFORTS.contains(&e.as_str()) {
                s.agent_effort = e;
            } else {
                warnings.push(format!("agent_effort {e:?} must be one of {EFFORTS:?}"));
            }
        }
        s.word_wrap = f.word_wrap.unwrap_or(false);
        s.agent_base_url = f.agent_base_url.filter(|v| !v.trim().is_empty());
        Ok((s, warnings))
    }

    /// The text one Tab key press inserts.
    pub fn indent_unit(&self) -> String {
        if self.insert_spaces {
            " ".repeat(self.tab_size)
        } else {
            "\t".to_string()
        }
    }

    /// Line height in px for the configured font size.
    pub fn line_height(&self) -> f32 {
        (self.font_size * 1.43).round()
    }
}

pub const TEMPLATE: &str = "\
# Cairn settings. Delete a line to restore its default.
font_size = 14
font_family = \"Consolas\"   # the editor assumes a monospace font
tab_size = 4
insert_spaces = true
word_wrap = false
# terminal_shell = \"pwsh.exe\"   # program new terminals run (default: PowerShell)
# agent_model = \"claude-opus-5-5\"
# agent_effort = \"high\"        # low, medium, high, xhigh or max
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let (s, w) = Settings::from_toml("").unwrap();
        assert_eq!(s, Settings::default());
        assert!(w.is_empty());
        let (s, w) = Settings::from_toml(
            "font_size = 18\ntab_size = 2\ninsert_spaces = false\nfont_family = \"Cascadia Mono\"",
        )
        .unwrap();
        assert_eq!((s.font_size, s.tab_size, s.insert_spaces), (18.0, 2, false));
        assert_eq!(s.font_family, "Cascadia Mono");
        assert!(w.is_empty());
        assert_eq!(s.indent_unit(), "\t");
    }

    #[test]
    fn out_of_range_values_warn_and_keep_defaults() {
        let (s, w) = Settings::from_toml("font_size = 400\ntab_size = 0").unwrap();
        assert_eq!(s.font_size, 14.0);
        assert_eq!(s.tab_size, 4);
        assert_eq!(w.len(), 2);
    }

    #[test]
    fn invalid_toml_is_an_error_and_template_parses() {
        assert!(Settings::from_toml("font_size = [").is_err());
        let (s, w) = Settings::from_toml(TEMPLATE).unwrap();
        assert_eq!(s, Settings::default());
        assert!(w.is_empty());
        assert_eq!(Settings::default().indent_unit(), "    ");
        assert_eq!(Settings::default().line_height(), 20.0);
    }
}
