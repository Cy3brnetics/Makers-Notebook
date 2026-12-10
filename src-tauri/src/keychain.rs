//! OS keychain (Secret Service on Linux, Keychain on macOS, Credential
//! Manager on Windows) for secrets the user chooses to remember: the key
//! vault passphrase (unlock without typing it), CalDAV passwords and
//! remote MCP servers' bearer tokens.
//! Nothing is stored unless the user ticks "Remember in the OS keychain".

const SERVICE: &str = "makers-notebook";

fn entry(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, name).map_err(|e| e.to_string())
}

pub fn get(name: &str) -> Option<String> {
    entry(name).ok()?.get_password().ok()
}

pub fn set(name: &str, secret: &str) -> Result<(), String> {
    entry(name)?.set_password(secret).map_err(|e| format!("OS keychain: {e}"))
}

pub fn delete(name: &str) -> Result<(), String> {
    match entry(name)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("OS keychain: {e}")),
    }
}

/// Names the UI may store. Anything else is refused so the keychain cannot
/// be used as a general key-value store from the webview.
fn allowed(name: &str) -> bool {
    name == "keyvault" || name == "response-vault" || name.starts_with("caldav:https://") || name.starts_with("caldav:http://") || name.starts_with("mcp:https://") || name.starts_with("mcp:http://")
}

#[tauri::command]
pub fn keychain_has(name: String) -> bool {
    allowed(&name) && get(&name).is_some()
}

#[tauri::command]
pub fn keychain_set(name: String, secret: Option<String>) -> Result<(), String> {
    if !allowed(&name) {
        return Err(format!("'{name}' cannot be stored in the keychain"));
    }
    match secret.filter(|s| !s.is_empty()) {
        Some(s) => set(&name, &s),
        None => delete(&name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_names() {
        assert!(allowed("keyvault") && allowed("caldav:https://dav.example/cal/"));
        assert!(!allowed("anything") && !allowed("caldav:ftp://x"));
        assert!(keychain_set("random".into(), Some("x".into())).is_err());
    }

    /// Round trip through the real OS keychain (needs a Secret Service on Linux).
    #[test]
    #[ignore = "touches the user's OS keychain"]
    fn round_trip() {
        let n = "caldav:https://mn-test.invalid/";
        set(n, "s3cret").unwrap();
        assert_eq!(get(n).as_deref(), Some("s3cret"));
        delete(n).unwrap();
        assert_eq!(get(n), None);
    }
}
