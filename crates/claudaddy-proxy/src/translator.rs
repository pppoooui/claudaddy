use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use claudaddy_core::{TranslationConfig, TranslationDirection};
use claudaddy_gateway::{GatewayError, build_direct_translator_client};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tracing::debug;

use crate::error::{ProxyError, ProxyResult};

#[derive(Debug, Clone)]
pub struct TranslationRequest {
    pub text: String,
    pub direction: TranslationDirection,
    pub target_lang: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TranslationUsage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

#[derive(Debug, Clone)]
pub struct TranslationOutput {
    pub text: String,
    pub usage: TranslationUsage,
}

/// Rough token estimate used only when an OpenAI-compatible provider omits `usage`
/// or when estimating tokens saved by a local SQLite cache hit.
pub fn estimate_text_tokens(text: &str) -> u64 {
    let mut cjk = 0u64;
    let mut other = 0u64;
    for ch in text.chars() {
        let c = ch as u32;
        if (0x4E00..=0x9FFF).contains(&c)
            || (0x3040..=0x30FF).contains(&c)
            || (0xAC00..=0xD7AF).contains(&c)
        {
            cjk += 1;
        } else if !ch.is_whitespace() {
            other += 1;
        }
    }
    let est = cjk + other.div_ceil(4);
    if est == 0 && !text.trim().is_empty() {
        1
    } else {
        est
    }
}

#[async_trait]
pub trait Translator: Send + Sync {
    async fn translate(&self, req: &TranslationRequest) -> ProxyResult<String>;

    async fn translate_with_usage(&self, req: &TranslationRequest) -> ProxyResult<TranslationOutput> {
        let text = self.translate(req).await?;
        let prompt_tokens = estimate_text_tokens(&req.text);
        let completion_tokens = estimate_text_tokens(&text);
        Ok(TranslationOutput {
            text,
            usage: TranslationUsage {
                prompt_tokens,
                completion_tokens,
                total_tokens: prompt_tokens.saturating_add(completion_tokens),
            },
        })
    }

    fn cache_namespace(&self) -> String;
}

/// OpenAI-compatible translation provider (DeepSeek by default).
///
/// Explicitly uses a host-direct HTTP client (`.no_proxy()`) so translation requests
/// NEVER route through or consume bandwidth on the Profile's static residential IP.
pub struct OpenAiCompatibleTranslator {
    client: reqwest::Client,
    config: TranslationConfig,
    limiter: Arc<Semaphore>,
}

impl OpenAiCompatibleTranslator {
    pub fn new(config: TranslationConfig) -> ProxyResult<Self> {
        let timeout = Duration::from_millis(config.timeout_ms.max(1000));
        let client = build_direct_translator_client(timeout)?;
        let permits = config.max_concurrency.max(1);
        Ok(Self {
            client,
            config,
            limiter: Arc::new(Semaphore::new(permits)),
        })
    }

    pub fn routed(
        config: TranslationConfig,
        route: &claudaddy_core::StaticProxyConfig,
    ) -> ProxyResult<Self> {
        let client = claudaddy_gateway::build_upstream_http_client(route, Duration::from_secs(10))?;
        let limiter = Arc::new(Semaphore::new(config.max_concurrency.max(1)));
        Ok(Self {
            client,
            config,
            limiter,
        })
    }

    fn endpoint_url(&self) -> String {
        let base = self.config.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    fn system_prompt(req: &TranslationRequest) -> String {
        match req.direction {
            TranslationDirection::UserToEnglish => format!(concat!(
                "You are a precise technical translator for a software engineering CLI (Claude Code).\n",
                "Translate the user's message into clear, concise, idiomatic {lang} for an AI coding assistant.\n",
                "STRICT RULES:\n",
                "1. Preserve EVERY placeholder token like [[CD_0]], [[CD_1]], ... EXACTLY as written (same brackets, spelling, and index). NEVER translate, alter, reorder, or drop them.\n",
                "2. Preserve Markdown formatting, line breaks, indentation, and list prefixes.\n",
                "3. Keep technical terms, symbol names, libraries, APIs, and commands accurate.\n",
                "4. Output ONLY the translated text with zero explanation, preamble, or surrounding quotes."
            ), lang = req.target_lang),
            TranslationDirection::EnglishToTarget => format!(
                concat!(
                    "You are a precise technical translator for a software engineering CLI (Claude Code).\n",
                    "Translate the assistant's technical explanation (whether written in English, Japanese, Korean, or another language) into natural, idiomatic {lang}.\n",
                    "STRICT RULES:\n",
                    "1. Preserve EVERY placeholder token like [[CD_0]], [[CD_1]], ... EXACTLY as written (same brackets, spelling, and index). NEVER translate, alter, reorder, or drop them.\n",
                    "2. Preserve Markdown formatting, headings, list markers, emphasis, line breaks, and indentation.\n",
                    "3. Keep technical identifiers, API names, git terms, and error codes natural for developers.\n",
                    "4. UI labels and task-list item text must stay short, natural, and on a single line; never add explanations or numbering.\n",
                    "5. Output ONLY the translated text with zero explanation, preamble, or surrounding quotes."
                ),
                lang = req.target_lang
            ),
        }
    }
}

#[derive(Debug, Serialize)]
struct ChatCompletionReq<'a> {
    model: &'a str,
    temperature: f32,
    stream: bool,
    messages: [ChatMessage<'a>; 2],
}

#[derive(Debug, Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResp {
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: Option<TranslationUsage>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatRespMessage,
}

#[derive(Debug, Deserialize)]
struct ChatRespMessage {
    content: Option<String>,
}

#[async_trait]
impl Translator for OpenAiCompatibleTranslator {
    async fn translate(&self, req: &TranslationRequest) -> ProxyResult<String> {
        Ok(self.translate_with_usage(req).await?.text)
    }

    async fn translate_with_usage(&self, req: &TranslationRequest) -> ProxyResult<TranslationOutput> {
        let api_key = self
            .config
            .effective_api_key()
            .ok_or(ProxyError::TranslatorMissingKey)?;

        let _permit = self
            .limiter
            .acquire()
            .await
            .map_err(|e| ProxyError::TranslatorHttp(e.to_string()))?;

        let sys_prompt = Self::system_prompt(req);
        let trimmed_model = self.config.model.trim();
        let normalized_model = if trimmed_model.to_ascii_lowercase().starts_with("deepseek") {
            trimmed_model.to_ascii_lowercase()
        } else {
            trimmed_model.to_string()
        };
        let payload = ChatCompletionReq {
            model: &normalized_model,
            temperature: 0.1,
            stream: false,
            messages: [
                ChatMessage {
                    role: "system",
                    content: &sys_prompt,
                },
                ChatMessage {
                    role: "user",
                    content: &req.text,
                },
            ],
        };

        let url = self.endpoint_url();
        debug!(
            provider = ?self.config.provider,
            model = %self.config.model,
            direction = req.direction.as_str(),
            chars = req.text.len(),
            "sending host-direct translation request"
        );

        let resp = self
            .client
            .post(&url)
            .timeout(Duration::from_millis(self.config.timeout_ms.max(1000)))
            .bearer_auth(&api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| ProxyError::TranslatorHttp(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(240).collect();
            return Err(ProxyError::TranslatorHttp(format!(
                "HTTP {status}: {snippet}"
            )));
        }

        let parsed: ChatCompletionResp = resp
            .json()
            .await
            .map_err(|e| ProxyError::TranslatorInvalidResponse(e.to_string()))?;

        let content = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .ok_or_else(|| ProxyError::TranslatorInvalidResponse("empty choices".into()))?;

        if !req.text.trim().is_empty() && content.trim().is_empty() {
            return Err(ProxyError::TranslatorInvalidResponse(
                "translator returned empty content for non-empty source".into(),
            ));
        }

        let usage = match parsed.usage {
            Some(mut u) if u.prompt_tokens > 0 || u.completion_tokens > 0 || u.total_tokens > 0 => {
                if u.total_tokens == 0 {
                    u.total_tokens = u.prompt_tokens.saturating_add(u.completion_tokens);
                }
                u
            }
            _ => {
                let prompt_tokens = estimate_text_tokens(&sys_prompt)
                    .saturating_add(estimate_text_tokens(&req.text));
                let completion_tokens = estimate_text_tokens(&content);
                TranslationUsage {
                    prompt_tokens,
                    completion_tokens,
                    total_tokens: prompt_tokens.saturating_add(completion_tokens),
                }
            }
        };

        Ok(TranslationOutput {
            text: content,
            usage,
        })
    }

    fn cache_namespace(&self) -> String {
        self.config.cache_namespace()
    }
}

/// Fail-closed translator installed whenever a profile's egress route is locked or invalid
/// (e.g. `!enabled && kill_switch`, or `enabled && kill_switch` with missing/invalid proxy spec).
/// Guarantees translation calls NEVER fall back to the host network.
pub struct LockedTranslator {
    reason: String,
}

impl LockedTranslator {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

#[async_trait]
impl Translator for LockedTranslator {
    async fn translate(&self, _req: &TranslationRequest) -> ProxyResult<String> {
        Err(ProxyError::Gateway(GatewayError::KillSwitchBlocked(
            self.reason.clone(),
        )))
    }

    fn cache_namespace(&self) -> String {
        "locked".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudaddy_core::StaticProxyConfig;

    #[test]
    fn routed_translator_blocks_default_locked_profile() {
        let locked = StaticProxyConfig::default();
        assert!(!locked.enabled && locked.kill_switch);
        let res = OpenAiCompatibleTranslator::routed(TranslationConfig::default(), &locked);
        assert!(matches!(
            res,
            Err(ProxyError::Gateway(GatewayError::KillSwitchBlocked(_)))
        ));
    }

    #[tokio::test]
    async fn locked_translator_always_fails_closed() {
        let t = LockedTranslator::new("network locked");
        let req = TranslationRequest {
            text: "hello".into(),
            direction: TranslationDirection::EnglishToTarget,
            target_lang: "zh-CN".into(),
        };
        assert!(matches!(
            t.translate(&req).await,
            Err(ProxyError::Gateway(GatewayError::KillSwitchBlocked(_)))
        ));
    }
}
