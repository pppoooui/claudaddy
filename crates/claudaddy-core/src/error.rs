use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error(
        "invalid profile id '{0}': must be 1-48 chars of lowercase ascii letters, digits, '-' or '_'"
    )]
    InvalidProfileId(String),

    #[error("profile '{0}' already exists")]
    ProfileAlreadyExists(String),

    #[error("profile '{0}' not found")]
    ProfileNotFound(String),

    #[error("profile '{0}' VM is currently running; stop it before deleting")]
    VmRunning(String),

    #[error("proxy port {0} is already assigned to profile '{1}'")]
    PortConflict(u16, String),

    #[error("invalid translation mode '{0}': expected zh_only, bilingual, or off")]
    InvalidTranslationMode(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("sqlite cache error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub type CoreResult<T> = Result<T, CoreError>;
