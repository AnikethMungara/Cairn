//! API key storage: the `ANTHROPIC_API_KEY` environment variable, or the
//! Windows Credential Manager (never a file in the project).

const SERVICE: &str = "Cairn";
const ACCOUNT: &str = "anthropic-api-key";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Env,
    Stored,
    None,
}

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| e.to_string())
}

fn env_key() -> Option<String> {
    std::env::var("ANTHROPIC_API_KEY")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
}

fn stored_key() -> Option<String> {
    entry()
        .ok()?
        .get_password()
        .ok()
        .filter(|k| !k.trim().is_empty())
}

/// The key to use, preferring the environment variable.
pub fn load() -> Option<String> {
    env_key().or_else(stored_key)
}

pub fn source() -> KeySource {
    if env_key().is_some() {
        KeySource::Env
    } else if stored_key().is_some() {
        KeySource::Stored
    } else {
        KeySource::None
    }
}

pub fn save(key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("The key is empty".into());
    }
    entry()?
        .set_password(key)
        .map_err(|e| format!("Could not store the key: {e}"))
}

pub fn delete() -> Result<(), String> {
    entry()?.delete_credential().map_err(|e| e.to_string())
}
