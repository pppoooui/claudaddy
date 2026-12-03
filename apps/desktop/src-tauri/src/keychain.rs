use keyring::Entry;
use tracing::warn;

const SERVICE_NAME: &str = "com.claudaddy.desktop";

fn account_key(profile_id: &str, field: &str) -> String {
    format!("profile:{profile_id}:{field}")
}

/// Store a sensitive per-profile credential in macOS Keychain / Windows Credential Manager.
pub fn set_secret(profile_id: &str, field: &str, value: &str) -> Result<String, String> {
    let account = account_key(profile_id, field);
    let entry = Entry::new(SERVICE_NAME, &account).map_err(|e| e.to_string())?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => (),
            Err(e) => return Err(e.to_string()),
        }
    } else {
        entry.set_password(trimmed).map_err(|e| e.to_string())?;
    }
    Ok(account)
}

/// Retrieve a sensitive per-profile credential from OS Keychain / Credential Manager.
pub fn get_secret(profile_id: &str, field: &str) -> Option<String> {
    let account = account_key(profile_id, field);
    match Entry::new(SERVICE_NAME, &account) {
        Ok(entry) => match entry.get_password() {
            Ok(secret) if !secret.trim().is_empty() => Some(secret),
            Ok(_) => None,
            Err(keyring::Error::NoEntry) => None,
            Err(e) => {
                warn!(account = %account, error = %e, "keychain lookup warning");
                None
            }
        },
        Err(e) => {
            warn!(account = %account, error = %e, "keychain entry error");
            None
        }
    }
}

pub fn delete_profile_secrets(profile_id: &str) {
    for field in ["translator_api_key", "static_proxy_spec"] {
        if let Ok(entry) = Entry::new(SERVICE_NAME, &account_key(profile_id, field)) {
            let _ = entry.delete_credential();
        }
    }
}
