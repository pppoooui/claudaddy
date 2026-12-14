use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use claudaddy_core::{ProfileCache, TranslationDirection, TranslationMode};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::protect::MaskedText;
use crate::translator::{TranslationRequest, Translator, estimate_text_tokens};

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EngineMetricsSnapshot {
    pub requests_total: u64,
    pub messages_requests: u64,
    pub streaming_responses: u64,
    pub api_key_requests: u64,
    pub oauth_requests: u64,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub translator_calls: u64,
    pub translator_fallbacks: u64,
    pub roundtrip_restores: u64,
    #[serde(default)]
    pub translator_prompt_tokens: u64,
    #[serde(default)]
    pub translator_completion_tokens: u64,
    #[serde(default)]
    pub translator_total_tokens: u64,
    #[serde(default)]
    pub translator_total_latency_ms: u64,
    #[serde(default)]
    pub cache_saved_tokens: u64,
    #[serde(default)]
    pub last_cache_hit_at: u64,
}

#[derive(Debug, Default)]
pub struct EngineMetrics {
    pub requests_total: AtomicU64,
    pub messages_requests: AtomicU64,
    pub streaming_responses: AtomicU64,
    pub api_key_requests: AtomicU64,
    pub oauth_requests: AtomicU64,
    pub cache_hits: AtomicU64,
    pub cache_misses: AtomicU64,
    pub translator_calls: AtomicU64,
    pub translator_fallbacks: AtomicU64,
    pub roundtrip_restores: AtomicU64,
    pub translator_prompt_tokens: AtomicU64,
    pub translator_completion_tokens: AtomicU64,
    pub translator_total_tokens: AtomicU64,
    pub translator_total_latency_ms: AtomicU64,
    pub cache_saved_tokens: AtomicU64,
    pub last_cache_hit_at: AtomicU64,
}

impl EngineMetrics {
    pub fn snapshot(&self) -> EngineMetricsSnapshot {
        EngineMetricsSnapshot {
            requests_total: self.requests_total.load(Ordering::Relaxed),
            messages_requests: self.messages_requests.load(Ordering::Relaxed),
            streaming_responses: self.streaming_responses.load(Ordering::Relaxed),
            api_key_requests: self.api_key_requests.load(Ordering::Relaxed),
            oauth_requests: self.oauth_requests.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
            cache_misses: self.cache_misses.load(Ordering::Relaxed),
            translator_calls: self.translator_calls.load(Ordering::Relaxed),
            translator_fallbacks: self.translator_fallbacks.load(Ordering::Relaxed),
            roundtrip_restores: self.roundtrip_restores.load(Ordering::Relaxed),
            translator_prompt_tokens: self.translator_prompt_tokens.load(Ordering::Relaxed),
            translator_completion_tokens: self.translator_completion_tokens.load(Ordering::Relaxed),
            translator_total_tokens: self.translator_total_tokens.load(Ordering::Relaxed),
            translator_total_latency_ms: self.translator_total_latency_ms.load(Ordering::Relaxed),
            cache_saved_tokens: self.cache_saved_tokens.load(Ordering::Relaxed),
            last_cache_hit_at: self.last_cache_hit_at.load(Ordering::Relaxed),
        }
    }
}

/// Coordinates span protection, per-profile SQLite caching, translation provider calls,
/// graceful fallbacks, and lossless assistant round-trip restoration.
#[derive(Clone)]
pub struct TranslationEngine {
    translator: Arc<dyn Translator>,
    cache: ProfileCache,
    upstream_lang: String,
    target_lang: String,
    metrics: Arc<EngineMetrics>,
}

impl TranslationEngine {
    pub fn new(
        translator: Arc<dyn Translator>,
        cache: ProfileCache,
        target_lang: impl Into<String>,
        upstream_lang: String,
    ) -> Self {
        Self {
            translator,
            cache,
            upstream_lang,
            target_lang: target_lang.into(),
            metrics: Arc::new(EngineMetrics::default()),
        }
    }

    pub fn cache(&self) -> &ProfileCache {
        &self.cache
    }

    pub fn target_lang(&self) -> &str {
        &self.target_lang
    }

    pub fn metrics(&self) -> &Arc<EngineMetrics> {
        &self.metrics
    }

    fn record_usage(&self, usage: &crate::translator::TranslationUsage, elapsed_ms: u64) {
        let total = if usage.total_tokens > 0 {
            usage.total_tokens
        } else {
            usage
                .prompt_tokens
                .saturating_add(usage.completion_tokens)
        };
        self.metrics
            .translator_prompt_tokens
            .fetch_add(usage.prompt_tokens, Ordering::Relaxed);
        self.metrics
            .translator_completion_tokens
            .fetch_add(usage.completion_tokens, Ordering::Relaxed);
        self.metrics
            .translator_total_tokens
            .fetch_add(total, Ordering::Relaxed);
        self.metrics
            .translator_total_latency_ms
            .fetch_add(elapsed_ms, Ordering::Relaxed);
        let _ = self
            .cache
            .record_token_usage(usage.prompt_tokens, usage.completion_tokens, total);
    }

    /// Upstream: translate user natural language into `upstream_lang` while protecting code,
    /// Claude Code XML tags, paths, URLs, `@file`, commands, and flags.
    pub async fn translate_user_to_english(&self, raw: &str) -> crate::error::ProxyResult<String> {
        if raw.trim().is_empty() {
            return Ok(raw.to_string());
        }
        let masked = MaskedText::mask(raw);
        if !masked.needs_user_to_upstream(&self.upstream_lang) {
            return Ok(raw.to_string());
        }

        let ns = self.translator.cache_namespace();
        if let Ok(Some(cached_masked)) = self.cache.get_translation(
            TranslationDirection::UserToEnglish,
            &self.upstream_lang,
            &ns,
            &masked.masked,
        ) && !cached_masked.trim().is_empty()
            && let Ok(restored) = masked.restore(&cached_masked)
        {
            let saved = estimate_text_tokens(&masked.masked)
                .saturating_add(estimate_text_tokens(&cached_masked));
            self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
            self.metrics
                .cache_saved_tokens
                .fetch_add(saved, Ordering::Relaxed);
            self.metrics
                .last_cache_hit_at
                .store(now_unix_secs(), Ordering::Relaxed);
            let _ = self.cache.record_cache_saved_tokens(saved);
            return Ok(restored);
        }

        self.metrics.cache_misses.fetch_add(1, Ordering::Relaxed);
        self.metrics
            .translator_calls
            .fetch_add(1, Ordering::Relaxed);

        let req = TranslationRequest {
            text: masked.masked.clone(),
            direction: TranslationDirection::UserToEnglish,
            target_lang: self.upstream_lang.clone(),
        };

        let started = Instant::now();
        let output = self.translator.translate_with_usage(&req).await?;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        self.record_usage(&output.usage, elapsed_ms);
        let translated = output.text;
        if translated.trim().is_empty() {
            return Err(crate::error::ProxyError::TranslatorInvalidResponse(
                "empty translation".into(),
            ));
        }
        let restored = masked.restore(&translated)?;
        let _ = self.cache.put_translation(
            TranslationDirection::UserToEnglish,
            &self.upstream_lang,
            &ns,
            &masked.masked,
            &translated,
        );
        Ok(restored)
    }

    /// Downstream: translate a prose segment (guaranteed outside fenced code blocks)
    /// into `target_lang`, preserving leading/trailing whitespace and Markdown list/heading prefixes.
    pub async fn translate_prose_to_target(&self, raw: &str) -> String {
        if raw.trim().is_empty() {
            return raw.to_string();
        }

        let (lead_ws, md_prefix, core, trail_ws) = split_markdown_line_framing(raw);
        if core.trim().is_empty() {
            return raw.to_string();
        }

        let masked = MaskedText::mask_prose(core);
        if !masked.needs_english_to_target(&self.target_lang) {
            return raw.to_string();
        }

        let ns = self.translator.cache_namespace();
        if let Ok(Some(cached_masked)) = self.cache.get_translation(
            TranslationDirection::EnglishToTarget,
            &self.target_lang,
            &ns,
            &masked.masked,
        ) && !cached_masked.trim().is_empty()
            && let Ok(restored) = masked.restore(&cached_masked)
        {
            let saved = estimate_text_tokens(&masked.masked)
                .saturating_add(estimate_text_tokens(&cached_masked));
            self.metrics.cache_hits.fetch_add(1, Ordering::Relaxed);
            self.metrics
                .cache_saved_tokens
                .fetch_add(saved, Ordering::Relaxed);
            self.metrics
                .last_cache_hit_at
                .store(now_unix_secs(), Ordering::Relaxed);
            let _ = self.cache.record_cache_saved_tokens(saved);
            return format!("{lead_ws}{md_prefix}{restored}{trail_ws}");
        }

        self.metrics.cache_misses.fetch_add(1, Ordering::Relaxed);
        self.metrics
            .translator_calls
            .fetch_add(1, Ordering::Relaxed);

        let req = TranslationRequest {
            text: masked.masked.clone(),
            direction: TranslationDirection::EnglishToTarget,
            target_lang: self.target_lang.clone(),
        };

        let started = Instant::now();
        match self.translator.translate_with_usage(&req).await {
            Ok(output) => {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                self.record_usage(&output.usage, elapsed_ms);
                let translated_masked = output.text;
                let cleaned = translated_masked.trim();
                if cleaned.is_empty() {
                    warn!("downstream translator returned empty text; falling back to original");
                    self.metrics
                        .translator_fallbacks
                        .fetch_add(1, Ordering::Relaxed);
                    return raw.to_string();
                }
                match masked.restore(cleaned) {
                    Ok(restored) if !restored.trim().is_empty() => {
                        let _ = self.cache.put_translation(
                            TranslationDirection::EnglishToTarget,
                            &self.target_lang,
                            &ns,
                            &masked.masked,
                            cleaned,
                        );
                        format!("{lead_ws}{md_prefix}{restored}{trail_ws}")
                    }
                    Ok(_) => {
                        warn!("downstream restored translation was empty; falling back to original");
                        self.metrics
                            .translator_fallbacks
                            .fetch_add(1, Ordering::Relaxed);
                        raw.to_string()
                    }
                    Err(e) => {
                        warn!(error = %e, "downstream placeholder integrity failed; falling back to original");
                        self.metrics
                            .translator_fallbacks
                            .fetch_add(1, Ordering::Relaxed);
                        raw.to_string()
                    }
                }
            }
            Err(e) => {
                warn!(error = %e, "downstream translation failed; falling back to original");
                self.metrics
                    .translator_fallbacks
                    .fetch_add(1, Ordering::Relaxed);
                raw.to_string()
            }
        }
    }

    /// Format a prose segment according to the live `TranslationMode`.
    pub async fn render_prose_for_mode(&self, original: &str, mode: TranslationMode) -> String {
        match mode {
            TranslationMode::Off => original.to_string(),
            TranslationMode::ZhOnly => self.translate_prose_to_target(original).await,
            TranslationMode::Bilingual => {
                let translated = self.translate_prose_to_target(original).await;
                format_bilingual_segment(original, &translated)
            }
        }
    }

    /// Translate short display-only strings (e.g. TodoWrite task labels) into
    /// `target_lang` through the same masked, SQLite-cached downstream pipeline.
    ///
    /// This never touches the upstream request payload or the tool JSON: callers
    /// receive display copies in the same order and keep the originals untouched.
    /// Any per-item failure falls back to that item's original text.
    pub async fn translate_ui_texts(&self, texts: &[String]) -> Vec<String> {
        join_all(texts.iter().map(|text| async move {
            if text.trim().is_empty() {
                text.clone()
            } else {
                self.translate_prose_to_target(text).await
            }
        }))
        .await
    }

    pub fn record_assistant_roundtrip(&self, emitted_text: &str, original_english: &str) {
        if emitted_text.trim() != original_english.trim() {
            let _ = self
                .cache
                .put_assistant_roundtrip(emitted_text, original_english);
        }
    }

    pub fn restore_assistant_roundtrip(&self, emitted_text: &str) -> Option<String> {
        match self.cache.get_assistant_roundtrip(emitted_text) {
            Ok(Some(orig)) => {
                self.metrics
                    .roundtrip_restores
                    .fetch_add(1, Ordering::Relaxed);
                Some(orig)
            }
            _ => None,
        }
    }
}

/// Format original English prose together with its target translation for terminal Markdown TUI.
pub fn format_bilingual_segment(original: &str, translated: &str) -> String {
    if original.trim().is_empty() || translated.trim().is_empty() {
        return original.to_string();
    }
    if original.trim() == translated.trim() {
        return original.to_string();
    }

    let orig_no_nl = original.trim_end_matches(&['\r', '\n'][..]);
    let trail_nl = &original[orig_no_nl.len()..];
    let indent: String = orig_no_nl
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let trans_clean = translated.trim();
    let quoted_lines: Vec<String> = trans_clean
        .lines()
        .map(|line| {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.is_empty() {
                format!("{indent}>")
            } else {
                format!("{indent}> {trimmed}")
            }
        })
        .collect();
    let quoted = quoted_lines.join("\n");

    if trail_nl.is_empty() {
        format!("{orig_no_nl}\n{quoted}\n")
    } else {
        format!("{orig_no_nl}\n{quoted}{trail_nl}")
    }
}

/// Splits a prose chunk into `(leading_ws, markdown_prefix, core_text, trailing_ws)`
/// so Markdown headings (`## `), bullet lists (`- `, `* `), numbered lists (`1. `),
/// blockquotes (`> `), indentation, and trailing newlines survive translation cleanly.
fn split_markdown_line_framing(s: &str) -> (&str, &str, &str, &str) {
    let lead_len = s
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .count();
    let lead_ws = &s[..lead_len];
    let rest = &s[lead_len..];

    let trimmed_end = rest.trim_end_matches(&[' ', '\t', '\r', '\n'][..]);
    let trail_ws = &rest[trimmed_end.len()..];

    // Only extract single-line markdown framing prefix if `trimmed_end` does not contain internal newlines
    // (or applies to the start of the line).
    let md_prefix_len = detect_markdown_prefix_len(trimmed_end);
    let md_prefix = &trimmed_end[..md_prefix_len];
    let core = &trimmed_end[md_prefix_len..];

    (lead_ws, md_prefix, core, trail_ws)
}

fn detect_markdown_prefix_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    // Headings: `### `
    let hashes = bytes.iter().take_while(|&&b| b == b'#').count();
    if (1..=6).contains(&hashes) && bytes.get(hashes) == Some(&b' ') {
        return hashes + 1;
    }
    // Task list: `- [ ] ` / `- [x] `
    for pat in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
        if s.starts_with(pat) {
            return pat.len();
        }
    }
    // Bullet / quote: `- `, `* `, `+ `, `> `
    if bytes.len() >= 2 && matches!(bytes[0], b'-' | b'*' | b'+' | b'>') && bytes[1] == b' ' {
        return 2;
    }
    // Numbered list: `12. ` or `12) `
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if (1..=4).contains(&digits)
        && bytes.len() > digits + 1
        && matches!(bytes[digits], b'.' | b')')
        && bytes[digits + 1] == b' '
    {
        return digits + 2;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_markdown_list_and_heading_framing() {
        assert_eq!(
            split_markdown_line_framing("  - Hello world.\n"),
            ("  ", "- ", "Hello world.", "\n")
        );
        assert_eq!(
            split_markdown_line_framing("### Summary\n"),
            ("", "### ", "Summary", "\n")
        );
        assert_eq!(
            split_markdown_line_framing("12. Check `Cargo.toml`.\n"),
            ("", "12. ", "Check `Cargo.toml`.", "\n")
        );
    }

    #[test]
    fn formats_bilingual_cleanly() {
        let out = format_bilingual_segment("  I fixed the bug.\n", "  我修复了这个错误。\n");
        assert_eq!(out, "  I fixed the bug.\n  > 我修复了这个错误。\n");

        let multi = format_bilingual_segment("  Line one.\n", "第一行\n第二行");
        assert_eq!(multi, "  Line one.\n  > 第一行\n  > 第二行\n");
    }

    struct EmptyMockTranslator(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl Translator for EmptyMockTranslator {
        async fn translate(
            &self,
            _req: &TranslationRequest,
        ) -> crate::error::ProxyResult<String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok("   ".to_string())
        }

        fn cache_namespace(&self) -> String {
            "empty-mock".to_string()
        }
    }

    #[tokio::test]
    async fn empty_downstream_translation_falls_back_to_original_and_is_not_cached() {
        let mock = Arc::new(EmptyMockTranslator(std::sync::atomic::AtomicUsize::new(0)));
        let cache = ProfileCache::open_in_memory("empty-test").unwrap();
        let engine = TranslationEngine::new(mock.clone(), cache, "zh-CN", "English".into());

        let first = engine
            .render_prose_for_mode("I fixed the bug.\n", TranslationMode::ZhOnly)
            .await;
        let second = engine
            .render_prose_for_mode("I fixed the bug.\n", TranslationMode::Bilingual)
            .await;

        assert_eq!(first, "I fixed the bug.\n");
        assert_eq!(second, "I fixed the bug.\n");
        assert_eq!(mock.0.load(Ordering::SeqCst), 2, "empty translation must not be cached");
        assert_eq!(engine.metrics().snapshot().translator_fallbacks, 2);
    }
}
