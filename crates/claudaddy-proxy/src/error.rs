use claudaddy_core::CoreError;
use claudaddy_gateway::GatewayError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("core error: {0}")]
    Core(#[from] CoreError),

    #[error("gateway error: {0}")]
    Gateway(#[from] GatewayError),

    #[error("translator API key is not configured")]
    TranslatorMissingKey,

    #[error("translator HTTP error: {0}")]
    TranslatorHttp(String),

    #[error("translator returned unexpected payload: {0}")]
    TranslatorInvalidResponse(String),

    #[error("placeholder integrity check failed: missing indices {0:?}")]
    PlaceholderMismatch(Vec<usize>),

    #[error("upstream request failed: {0}")]
    Upstream(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type ProxyResult<T> = Result<T, ProxyError>;
