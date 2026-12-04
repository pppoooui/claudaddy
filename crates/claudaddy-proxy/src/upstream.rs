use claudaddy_core::TranslationMode;
use serde_json::Value;

use crate::engine::TranslationEngine;

/// Transform an Anthropic `POST /v1/messages` JSON request body before forwarding upstream:
/// - Translates `role == "user"` natural-language `text` blocks (`zh -> en`), skipping
///   `system`, `tools`, `tool_result`, `image`, `document`, and pure-English messages.
/// - Restores `role == "assistant"` `text` blocks from the per-profile round-trip map back to
///   Claude's original English verbatim (preserving Anthropic KV prompt caching & model clarity
///   with zero extra translation calls). Never touches `thinking` or `tool_use` blocks.
pub async fn transform_messages_request(
    body_bytes: &[u8],
    mode: TranslationMode,
    engine: &TranslationEngine,
) -> crate::error::ProxyResult<Vec<u8>> {
    let mut json: Value = match serde_json::from_slice(body_bytes) {
        Ok(v) => v,
        Err(e) => {
            if mode == TranslationMode::Off {
                // Keep raw byte passthrough working when debugging non-JSON bodies with translation Off.
                return Ok(body_bytes.to_vec());
            }
            return Err(e.into());
        }
    };

    let Some(messages) = json.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(body_bytes.to_vec());
    };

    let mut modified = false;

    for msg in messages.iter_mut() {
        let Some(role) = msg.get("role").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };

        match role.as_str() {
            "user" if mode != TranslationMode::Off => {
                if let Some(content) = msg.get_mut("content")
                    && transform_user_content(content, engine).await?
                {
                    modified = true;
                }
            }
            "assistant" => {
                // Even when translation is switched Off mid-session, restore cached original
                // assistant turns from local SQLite (zero external API calls) so bilingual/zh
                // history never leaks back to upstream Claude.
                if let Some(content) = msg.get_mut("content")
                    && restore_assistant_content(content, engine)
                {
                    modified = true;
                }
            }
            _ => {}
        }
    }

    if !modified {
        return Ok(body_bytes.to_vec());
    }

    Ok(serde_json::to_vec(&json)?)
}

async fn transform_user_content(
    content: &mut Value,
    engine: &TranslationEngine,
) -> crate::error::ProxyResult<bool> {
    Ok(match content {
        Value::String(s) => {
            let translated = engine.translate_user_to_english(s).await?;
            if translated != *s {
                *s = translated;
                return Ok(true);
            }
            false
        }
        Value::Array(blocks) => {
            let mut changed = false;
            for block in blocks.iter_mut() {
                let is_text = block.get("type").and_then(Value::as_str) == Some("text");
                if !is_text {
                    // Never touch `tool_result`, `image`, `document`, etc.
                    continue;
                }
                if let Some(Value::String(text)) = block.get_mut("text") {
                    let translated = engine.translate_user_to_english(text).await?;
                    if translated != *text {
                        *text = translated;
                        changed = true;
                    }
                }
            }
            changed
        }
        _ => false,
    })
}

fn restore_assistant_content(content: &mut Value, engine: &TranslationEngine) -> bool {
    match content {
        Value::String(s) => {
            if let Some(orig) = engine.restore_assistant_roundtrip(s)
                && orig != *s
            {
                *s = orig;
                return true;
            }
            false
        }
        Value::Array(blocks) => {
            let mut changed = false;
            for block in blocks.iter_mut() {
                let is_text = block.get("type").and_then(Value::as_str) == Some("text");
                if !is_text {
                    // Never touch `thinking`, `redacted_thinking`, `tool_use`, `signature`, etc.
                    continue;
                }
                if let Some(Value::String(text)) = block.get_mut("text")
                    && let Some(orig) = engine.restore_assistant_roundtrip(text)
                    && orig != *text
                {
                    *text = orig;
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}
