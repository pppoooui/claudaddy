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

/// Delete a single sensitive credential from OS Keychain / Credential Manager.
pub fn delete_secret(profile_id: &str, field: &str) -> Result<(), String> {
    let account = account_key(profile_id, field);
    let entry = Entry::new(SERVICE_NAME, &account).map_err(|e| e.to_string())?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Retrieve a sensitive credential distinguishing `NoEntry` (`Ok(None)`) from Keychain locked/access errors (`Err`).
pub fn try_get_secret(profile_id: &str, field: &str) -> Result<Option<String>, String> {
    let account = account_key(profile_id, field);
    let entry = Entry::new(SERVICE_NAME, &account).map_err(|e| e.to_string())?;
    match entry.get_password() {
        Ok(secret) if !secret.trim().is_empty() => Ok(Some(secret)),
        Ok(_) => Ok(None),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Retrieve a sensitive per-profile credential from OS Keychain / Credential Manager.
pub fn get_secret(profile_id: &str, field: &str) -> Option<String> {
    match try_get_secret(profile_id, field) {
        Ok(val) => val,
        Err(e) => {
            warn!(profile_id, field, error = %e, "keychain lookup warning");
            None
        }
    }
}

pub fn delete_profile_secrets(profile_id: &str) -> Result<(), String> {
    let mut errors = Vec::new();
    for field in ["translator_api_key", "static_proxy_spec"] {
        if let Err(err) = delete_secret(profile_id, field) {
            warn!(profile_id, field, error = %err, "failed to delete profile secret from keychain");
            errors.push(format!("{field}: {err}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}
