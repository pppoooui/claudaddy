use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use claudaddy_core::TranslationMode;
use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::engine::TranslationEngine;

/// Output segment emitted by the deterministic Markdown code-fence + sentence streaming state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextSegment {
    /// Emitted immediately with zero translation delay (fenced code blocks & closing fences).
    Passthrough(String),
    /// Natural-language prose unit ready for translation and rendering.
    Prose(String),
}

#[derive(Debug, Clone)]
enum FenceState {
    Prose {
        prose_buf: String,
        at_line_start: bool,
        pending_prefix: String,
    },
    FenceOpeningLine {
        fence_char: char,
        fence_len: usize,
        line_buf: String,
    },
    InFence {
        fence_char: char,
        fence_len: usize,
        at_line_start: bool,
        /// Small prefix buffer at line start to recognize closing fences split across tiny deltas.
        close_candidate: String,
        line_cannot_be_close: bool,
    },
}

const SOFT_PROSE_FLUSH_BYTES: usize = 280;
const MIN_SENTENCE_FLUSH_CHARS: usize = 12;

/// Deterministic streaming state machine for a single Anthropic `text` content block.
///
/// Guarantees:
/// 1. Markdown fenced code blocks (```` ``` ```` and `~~~`, 3+ chars per CommonMark) are emitted
///    as `TextSegment::Passthrough` with **zero buffering latency** even when fence delimiters
///    are split across 1-character SSE deltas.
/// 2. Natural-language prose is flushed on newlines and safe sentence/clause boundaries without
///    splitting inside inline code (`` `...` ``), Markdown links, abbreviations, or list markers.
#[derive(Debug, Clone)]
pub struct TextFenceStreamMachine {
    state: FenceState,
}

impl Default for TextFenceStreamMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextFenceStreamMachine {
    pub fn new() -> Self {
        Self {
            state: FenceState::Prose {
                prose_buf: String::new(),
                at_line_start: true,
                pending_prefix: String::new(),
            },
        }
    }

    pub fn feed(&mut self, delta: &str) -> Vec<TextSegment> {
        let mut out = Vec::new();
        for ch in delta.chars() {
            self.push_char(ch, &mut out);
        }
        // Inside an active fence, flush any confirmed non-closing code bytes immediately
        // (already emitted char-by-char into `Passthrough`; coalesce consecutive Passthroughs).
        coalesce_segments(out)
    }

    pub fn finish(&mut self) -> Vec<TextSegment> {
        let mut out = Vec::new();
        let prev = std::mem::replace(
            &mut self.state,
            FenceState::Prose {
                prose_buf: String::new(),
                at_line_start: true,
                pending_prefix: String::new(),
            },
        );

        match prev {
            FenceState::Prose {
                mut prose_buf,
                pending_prefix,
                ..
            } => {
                prose_buf.push_str(&pending_prefix);
                if !prose_buf.is_empty() {
                    out.push(TextSegment::Prose(prose_buf));
                }
            }
            FenceState::FenceOpeningLine { line_buf, .. } => {
                if !line_buf.is_empty() {
                    out.push(TextSegment::Passthrough(line_buf));
                }
            }
            FenceState::InFence {
                close_candidate, ..
            } => {
                if !close_candidate.is_empty() {
                    out.push(TextSegment::Passthrough(close_candidate));
                }
            }
        }

        coalesce_segments(out)
    }

    fn push_char(&mut self, ch: char, out: &mut Vec<TextSegment>) {
        match &mut self.state {
            FenceState::Prose {
                prose_buf,
                at_line_start,
                pending_prefix,
            } => {
                if *at_line_start {
                    let prefix_spaces = pending_prefix.chars().take_while(|&c| c == ' ').count();
                    let after_spaces = &pending_prefix[prefix_spaces..];

                    if after_spaces.is_empty() && ch == ' ' && prefix_spaces < 3 {
                        pending_prefix.push(ch);
                        return;
                    }

                    if (ch == '`' || ch == '~')
                        && (after_spaces.is_empty() || after_spaces.chars().all(|c| c == ch))
                    {
                        pending_prefix.push(ch);
                        let fence_len = pending_prefix.len() - prefix_spaces;
                        if fence_len >= 3 {
                            // Flush any buffered prose before entering opening fence line check.
                            if !prose_buf.is_empty() {
                                out.push(TextSegment::Prose(std::mem::take(prose_buf)));
                            }
                            let line_buf = std::mem::take(pending_prefix);
                            self.state = FenceState::FenceOpeningLine {
                                fence_char: ch,
                                fence_len,
                                line_buf,
                            };
                        }
                        return;
                    }

                    // Not a fence opener: flush pending_prefix into prose_buf and continue.
                    if !pending_prefix.is_empty() {
                        prose_buf.push_str(pending_prefix);
                        pending_prefix.clear();
                    }
                    *at_line_start = false;
                }

                prose_buf.push(ch);
                if ch == '\n' {
                    *at_line_start = true;
                    out.push(TextSegment::Prose(std::mem::take(prose_buf)));
                } else if should_flush_prose_mid_line(prose_buf) {
                    out.push(TextSegment::Prose(std::mem::take(prose_buf)));
                }
            }

            FenceState::FenceOpeningLine {
                fence_char,
                fence_len,
                line_buf,
            } => {
                let fc = *fence_char;
                let mut fl = *fence_len;
                // Allow additional opening fence chars right after the first 3 (e.g. ````).
                let trimmed_start = line_buf.trim_start_matches(' ');
                if ch == fc && trimmed_start.chars().all(|c| c == fc) {
                    fl += 1;
                    *fence_len = fl;
                }
                line_buf.push(ch);

                if ch == '\n' {
                    // CommonMark check: backtick fence info string cannot contain another backtick.
                    let after_lead = line_buf.trim_start_matches(' ');
                    let info_part = &after_lead[fl..];
                    let invalid_backtick_fence = fc == '`' && info_part.contains('`');
                    let completed_line = std::mem::take(line_buf);

                    if invalid_backtick_fence {
                        // Treat as ordinary prose line (e.g. ```inline``` on one line).
                        out.push(TextSegment::Prose(completed_line));
                        self.state = FenceState::Prose {
                            prose_buf: String::new(),
                            at_line_start: true,
                            pending_prefix: String::new(),
                        };
                    } else {
                        // Real fenced code block started! Emit opening fence immediately.
                        out.push(TextSegment::Passthrough(completed_line));
                        self.state = FenceState::InFence {
                            fence_char: fc,
                            fence_len: fl,
                            at_line_start: true,
                            close_candidate: String::new(),
                            line_cannot_be_close: false,
                        };
                    }
                }
            }

            FenceState::InFence {
                fence_char,
                fence_len,
                at_line_start,
                close_candidate,
                line_cannot_be_close,
            } => {
                let fc = *fence_char;
                let fl = *fence_len;

                if *line_cannot_be_close {
                    out.push(TextSegment::Passthrough(ch.to_string()));
                    if ch == '\n' {
                        *at_line_start = true;
                        *line_cannot_be_close = false;
                    }
                    return;
                }

                // We are at the beginning of a line inside a fence, checking if it's a closing fence.
                if ch == '\n' {
                    close_candidate.push('\n');
                    let is_closing = is_valid_closing_fence(close_candidate, fc, fl);
                    let emitted = std::mem::take(close_candidate);
                    out.push(TextSegment::Passthrough(emitted));
                    if is_closing {
                        self.state = FenceState::Prose {
                            prose_buf: String::new(),
                            at_line_start: true,
                            pending_prefix: String::new(),
                        };
                    } else {
                        *at_line_start = true;
                        *line_cannot_be_close = false;
                    }
                    return;
                }

                // Can `close_candidate + ch` still become a valid closing fence?
                let mut test = close_candidate.clone();
                test.push(ch);
                if can_still_be_closing_fence(&test, fc) {
                    *close_candidate = test;
                    *at_line_start = false;
                } else {
                    // Definitely NOT a closing fence -> emit immediately at zero latency!
                    let mut flush = std::mem::take(close_candidate);
                    flush.push(ch);
                    out.push(TextSegment::Passthrough(flush));
                    *at_line_start = false;
                    *line_cannot_be_close = true;
                }
            }
        }
    }
}

fn can_still_be_closing_fence(prefix: &str, fence_char: char) -> bool {
    let mut chars = prefix.chars().peekable();
    let mut spaces = 0usize;
    while let Some(&c) = chars.peek() {
        if c == ' ' && spaces < 3 {
            spaces += 1;
            chars.next();
        } else {
            break;
        }
    }
    let mut fence_count = 0usize;
    while let Some(&c) = chars.peek() {
        if c == fence_char {
            fence_count += 1;
            chars.next();
        } else {
            break;
        }
    }
    // Either still accumulating leading spaces (fence_count == 0 and no other chars),
    // or accumulating fence chars, or trailing spaces/tabs/\r after fence chars.
    if fence_count == 0 {
        return chars.peek().is_none();
    }
    chars.all(|c| c == ' ' || c == '\t' || c == '\r')
}

fn is_valid_closing_fence(line: &str, fence_char: char, min_len: usize) -> bool {
    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
    let lead_spaces = trimmed.chars().take_while(|&c| c == ' ').count();
    if lead_spaces > 3 {
        return false;
    }
    let after = &trimmed[lead_spaces..];
    let count = after.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && after[count..].chars().all(|c| c == ' ' || c == '\t')
}

fn should_flush_prose_mid_line(buf: &str) -> bool {
    if buf.chars().count() < MIN_SENTENCE_FLUSH_CHARS {
        return false;
    }
    // Never split while inside an unclosed inline code span or Markdown link.
    if has_unclosed_inline_syntax(buf) {
        return false;
    }

    // Immediate CJK sentence terminators.
    if buf.ends_with('。') || buf.ends_with('！') || buf.ends_with('？') {
        return true;
    }

    // English sentence boundary: `. `, `! `, `? `
    if buf.ends_with(". ") || buf.ends_with("! ") || buf.ends_with("? ") {
        if buf.ends_with(". ") && is_non_sentence_period(buf) {
            return false;
        }
        return true;
    }

    // Soft flush for very long run-on sentences at clause punctuation.
    buf.len() >= SOFT_PROSE_FLUSH_BYTES
        && (buf.ends_with(", ")
            || buf.ends_with("; ")
            || buf.ends_with(": ")
            || buf.ends_with('，')
            || buf.ends_with('；'))
}

fn has_unclosed_inline_syntax(buf: &str) -> bool {
    let backticks = buf.bytes().filter(|&b| b == b'`').count();
    if backticks % 2 == 1 {
        return true;
    }
    let open_brackets = buf.bytes().filter(|&b| b == b'[').count();
    let close_brackets = buf.bytes().filter(|&b| b == b']').count();
    open_brackets > close_brackets
}

fn is_non_sentence_period(buf: &str) -> bool {
    let without_space = buf.trim_end_matches(' ');
    let lower = without_space.to_ascii_lowercase();
    for abbr in [
        "e.g.", "i.e.", "etc.", "vs.", "dr.", "mr.", "mrs.", "ms.", "st.", "fig.", "no.", "v.",
    ] {
        if lower.ends_with(abbr) {
            return true;
        }
    }
    // Numbered list marker at start of buffer, e.g. "1. " or "  2. "
    let trimmed = without_space.trim_start();
    if let Some(num_part) = trimmed.strip_suffix('.')
        && !num_part.is_empty()
        && num_part.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    false
}

fn coalesce_segments(segs: Vec<TextSegment>) -> Vec<TextSegment> {
    let mut merged: Vec<TextSegment> = Vec::with_capacity(segs.len());
    for seg in segs {
        match (merged.last_mut(), seg) {
            (Some(TextSegment::Passthrough(prev)), TextSegment::Passthrough(next)) => {
                prev.push_str(&next);
            }
            (_, s) => merged.push(s),
        }
    }
    merged
}

/// Incremental byte-to-frame SSE decoder safe across arbitrary chunk & UTF-8 boundaries.
#[derive(Debug, Default)]
pub struct SseFrameDecoder {
    buf: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSseFrame {
    pub event: Option<String>,
    pub data: Option<String>,
    pub raw: String,
}

impl SseFrameDecoder {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<RawSseFrame> {
        self.buf.extend_from_slice(chunk);
        let mut frames = Vec::new();
        while let Some((end_idx, delim_len)) = find_frame_delimiter(&self.buf) {
            let frame_bytes: Vec<u8> = self.buf.drain(..end_idx + delim_len).collect();
            let raw = String::from_utf8_lossy(&frame_bytes).into_owned();
            frames.push(parse_raw_sse_frame(raw));
        }
        frames
    }

    pub fn finish(&mut self) -> Option<RawSseFrame> {
        if self.buf.is_empty() {
            return None;
        }
        let frame_bytes = std::mem::take(&mut self.buf);
        let raw = String::from_utf8_lossy(&frame_bytes).into_owned();
        if raw.trim().is_empty() {
            None
        } else {
            Some(parse_raw_sse_frame(raw))
        }
    }
}

fn find_frame_delimiter(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0usize;
    while i + 1 < buf.len() {
        if buf[i] == b'\n' && buf[i + 1] == b'\n' {
            return Some((i, 2));
        }
        if i + 3 < buf.len()
            && buf[i] == b'\r'
            && buf[i + 1] == b'\n'
            && buf[i + 2] == b'\r'
            && buf[i + 3] == b'\n'
        {
            return Some((i, 4));
        }
        i += 1;
    }
    None
}

fn parse_raw_sse_frame(raw: String) -> RawSseFrame {
    let mut event: Option<String> = None;
    let mut data_lines: Vec<String> = Vec::new();

    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(ev) = line.strip_prefix("event:") {
            event = Some(ev.trim().to_string());
        } else if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.strip_prefix(' ').unwrap_or(d).to_string());
        }
    }

    let data = if data_lines.is_empty() {
        None
    } else {
        Some(data_lines.join("\n"))
    };

    RawSseFrame { event, data, raw }
}

pub fn format_sse_event(event: &str, data_json: &Value) -> Bytes {
    let payload = serde_json::to_string(data_json).unwrap_or_else(|_| "{}".to_string());
    Bytes::from(format!("event: {event}\ndata: {payload}\n\n"))
}

struct ActiveTextBlock {
    machine: TextFenceStreamMachine,
    original_full: String,
    emitted_full: String,
}

enum BlockTracker {
    Text(ActiveTextBlock),
    Passthrough,
}

/// Transform a non-streaming Anthropic Messages API JSON response body in place,
/// preserving `tool_use`, `thinking`, and Markdown fenced code blocks untouched.
pub async fn transform_non_streaming_response(
    body_bytes: &[u8],
    mode: TranslationMode,
    engine: &TranslationEngine,
) -> Vec<u8> {
    if mode == TranslationMode::Off {
        return body_bytes.to_vec();
    }
    let mut json: Value = match serde_json::from_slice(body_bytes) {
        Ok(v) => v,
        Err(_) => return body_bytes.to_vec(),
    };

    let Some(content) = json.get_mut("content").and_then(Value::as_array_mut) else {
        return body_bytes.to_vec();
    };

    let mut modified = false;
    for block in content.iter_mut() {
        if block.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        if let Some(Value::String(orig)) = block.get_mut("text") {
            let mut machine = TextFenceStreamMachine::new();
            let mut segs = machine.feed(orig);
            segs.extend(machine.finish());

            let mut out = String::with_capacity(orig.len() + 32);
            for seg in segs {
                match seg {
                    TextSegment::Passthrough(s) => out.push_str(&s),
                    TextSegment::Prose(s) => {
                        let rendered = engine.render_prose_for_mode(&s, mode).await;
                        out.push_str(&rendered);
                    }
                }
            }
            if out != *orig {
                engine.record_assistant_roundtrip(&out, orig);
                *orig = out;
                modified = true;
            }
        }
    }

    if !modified {
        return body_bytes.to_vec();
    }

    serde_json::to_vec(&json).unwrap_or_else(|_| body_bytes.to_vec())
}

pub type ProxyByteStream =
    Pin<Box<dyn Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static>>;

/// Wrap an upstream Anthropic SSE byte stream into a bidirectional translated SSE byte stream:
/// - `tool_use` (`input_json_delta`), `thinking` (`thinking_delta` / `signature_delta`), and
///   fenced code blocks inside `text` blocks are emitted immediately at zero translation delay.
/// - Natural language prose inside `text` blocks is translated sentence-by-sentence/line-by-line
///   according to `mode` (`zh_only` / `bilingual` / `off`).
/// - Completed `text` blocks are recorded in the profile's round-trip store for lossless Turn 2+ restore.
pub fn spawn_translating_sse_stream<S, E>(
    upstream: S,
    mode: TranslationMode,
    engine: Arc<TranslationEngine>,
) -> ProxyByteStream
where
    S: Stream<Item = Result<Bytes, E>> + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);

    tokio::spawn(async move {
        let mut upstream = Box::pin(upstream);
        let mut decoder = SseFrameDecoder::new();
        let mut blocks: HashMap<usize, BlockTracker> = HashMap::new();

        while let Some(chunk_res) = upstream.next().await {
            let chunk = match chunk_res {
                Ok(b) => b,
                Err(e) => {
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    return;
                }
            };

            if mode == TranslationMode::Off {
                if tx.send(Ok(chunk)).await.is_err() {
                    return;
                }
                continue;
            }

            let frames = decoder.push(&chunk);
            for frame in frames {
                if !process_sse_frame(frame, mode, &engine, &mut blocks, &tx).await {
                    return;
                }
            }
        }

        if mode != TranslationMode::Off {
            if let Some(frame) = decoder.finish() {
                let _ = process_sse_frame(frame, mode, &engine, &mut blocks, &tx).await;
            }
            // Defensive flush for any unclosed text blocks on abrupt stream EOF.
            flush_all_open_blocks(&mut blocks, mode, &engine, &tx).await;
        }
    });

    Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx))
}

async fn process_sse_frame(
    frame: RawSseFrame,
    mode: TranslationMode,
    engine: &TranslationEngine,
    blocks: &mut HashMap<usize, BlockTracker>,
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> bool {
    let Some(data_str) = &frame.data else {
        return tx.send(Ok(Bytes::from(frame.raw))).await.is_ok();
    };

    let Ok(val) = serde_json::from_str::<Value>(data_str) else {
        return tx.send(Ok(Bytes::from(frame.raw))).await.is_ok();
    };

    let event_type = val
        .get("type")
        .and_then(Value::as_str)
        .or(frame.event.as_deref())
        .unwrap_or("");

    match event_type {
        "content_block_start" => {
            let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let block_type = val
                .get("content_block")
                .and_then(|cb| cb.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");

            let initial_text = val
                .get("content_block")
                .and_then(|cb| cb.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();

            if block_type == "text" {
                let mut active = ActiveTextBlock {
                    machine: TextFenceStreamMachine::new(),
                    original_full: String::new(),
                    emitted_full: String::new(),
                };
                if !initial_text.is_empty() {
                    // Emit clean empty start event and feed initial text through the machine.
                    let mut start_val = val.clone();
                    if let Some(cb) = start_val
                        .get_mut("content_block")
                        .and_then(Value::as_object_mut)
                    {
                        cb.insert("text".to_string(), Value::String(String::new()));
                    }
                    if tx
                        .send(Ok(format_sse_event("content_block_start", &start_val)))
                        .await
                        .is_err()
                    {
                        return false;
                    }
                    active.original_full.push_str(&initial_text);
                    let segs = active.machine.feed(&initial_text);
                    if !emit_segments(idx, segs, mode, engine, &mut active.emitted_full, tx).await {
                        return false;
                    }
                    blocks.insert(idx, BlockTracker::Text(active));
                    return true;
                }
                blocks.insert(idx, BlockTracker::Text(active));
            } else {
                // tool_use, server_tool_use, mcp_tool_use, thinking, redacted_thinking -> passthrough!
                blocks.insert(idx, BlockTracker::Passthrough);
            }

            tx.send(Ok(Bytes::from(frame.raw))).await.is_ok()
        }

        "content_block_delta" => {
            let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let delta_type = val
                .get("delta")
                .and_then(|d| d.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");

            if delta_type != "text_delta" {
                // input_json_delta, thinking_delta, signature_delta, citations_delta -> zero-latency passthrough!
                return tx.send(Ok(Bytes::from(frame.raw))).await.is_ok();
            }

            let Some(BlockTracker::Text(active)) = blocks.get_mut(&idx) else {
                return tx.send(Ok(Bytes::from(frame.raw))).await.is_ok();
            };

            let delta_text = val
                .get("delta")
                .and_then(|d| d.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("");

            if delta_text.is_empty() {
                return true;
            }

            active.original_full.push_str(delta_text);
            let segs = active.machine.feed(delta_text);
            emit_segments(idx, segs, mode, engine, &mut active.emitted_full, tx).await
        }

        "content_block_stop" => {
            let idx = val.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some(BlockTracker::Text(mut active)) = blocks.remove(&idx) {
                let segs = active.machine.finish();
                if !emit_segments(idx, segs, mode, engine, &mut active.emitted_full, tx).await {
                    return false;
                }
                engine.record_assistant_roundtrip(&active.emitted_full, &active.original_full);
            }
            tx.send(Ok(Bytes::from(frame.raw))).await.is_ok()
        }

        "message_stop" => {
            if !flush_all_open_blocks(blocks, mode, engine, tx).await {
                return false;
            }
            tx.send(Ok(Bytes::from(frame.raw))).await.is_ok()
        }

        _ => tx.send(Ok(Bytes::from(frame.raw))).await.is_ok(),
    }
}

async fn flush_all_open_blocks(
    blocks: &mut HashMap<usize, BlockTracker>,
    mode: TranslationMode,
    engine: &TranslationEngine,
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> bool {
    let mut keys: Vec<usize> = blocks.keys().copied().collect();
    keys.sort_unstable();
    for idx in keys {
        if let Some(BlockTracker::Text(mut active)) = blocks.remove(&idx) {
            let segs = active.machine.finish();
            if !emit_segments(idx, segs, mode, engine, &mut active.emitted_full, tx).await {
                return false;
            }
            engine.record_assistant_roundtrip(&active.emitted_full, &active.original_full);
        }
    }
    true
}

async fn emit_segments(
    block_index: usize,
    segs: Vec<TextSegment>,
    mode: TranslationMode,
    engine: &TranslationEngine,
    emitted_full: &mut String,
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> bool {
    for seg in segs {
        let out_text = match seg {
            TextSegment::Passthrough(s) => s,
            TextSegment::Prose(s) => engine.render_prose_for_mode(&s, mode).await,
        };
        if out_text.is_empty() {
            continue;
        }
        emitted_full.push_str(&out_text);
        let delta_event = json!({
            "type": "content_block_delta",
            "index": block_index,
            "delta": {
                "type": "text_delta",
                "text": out_text
            }
        });
        if tx
            .send(Ok(format_sse_event("content_block_delta", &delta_event)))
            .await
            .is_err()
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_machine_streams_code_blocks_even_when_split_char_by_char() {
        let input = concat!(
            "Here is the fix:\n",
            "```rust\n",
            "fn add(a: i32, b: i32) -> i32 {\n",
            "    a + b\n",
            "}\n",
            "```\n",
            "All tests pass now.\n"
        );

        let mut sm = TextFenceStreamMachine::new();
        let mut all = Vec::new();
        // Feed 1 character at a time (worst-case SSE fragmentation!)
        for ch in input.chars() {
            let s = ch.to_string();
            all.extend(sm.feed(&s));
        }
        all.extend(sm.finish());

        let prose: String = all
            .iter()
            .filter_map(|s| match s {
                TextSegment::Prose(p) => Some(p.as_str()),
                _ => None,
            })
            .collect();
        let passthrough: String = all
            .iter()
            .filter_map(|s| match s {
                TextSegment::Passthrough(p) => Some(p.as_str()),
                _ => None,
            })
            .collect();

        assert_eq!(prose, "Here is the fix:\nAll tests pass now.\n");
        assert_eq!(
            passthrough,
            "```rust\nfn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n```\n"
        );
    }

    #[test]
    fn fence_machine_emits_code_immediately_before_closing_fence_arrives() {
        let mut sm = TextFenceStreamMachine::new();
        let s1 = sm.feed("```python\n");
        assert_eq!(s1, vec![TextSegment::Passthrough("```python\n".into())]);

        // Inside fence: body arrives and MUST be emitted immediately, not buffered until closing ```!
        let s2 = sm.feed("print('hello world')\n");
        assert_eq!(
            s2,
            vec![TextSegment::Passthrough("print('hello world')\n".into())]
        );

        let s3 = sm.feed("```\n");
        assert_eq!(s3, vec![TextSegment::Passthrough("```\n".into())]);
    }

    #[test]
    fn fence_machine_does_not_split_abbreviations_or_inline_code() {
        let mut sm = TextFenceStreamMachine::new();
        let s1 = sm.feed("Use e.g. `foo. bar()` for parsing. Next sentence.\n");
        let mut all = s1;
        all.extend(sm.finish());
        assert_eq!(
            all,
            vec![
                TextSegment::Prose("Use e.g. `foo. bar()` for parsing. ".into()),
                TextSegment::Prose("Next sentence.\n".into()),
            ]
        );
    }

    #[test]
    fn sse_decoder_handles_arbitrary_byte_splits_and_crlf() {
        let raw = "event: ping\r\ndata: {\"type\":\"ping\"}\r\n\r\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let mut dec = SseFrameDecoder::new();
        let mut frames = Vec::new();
        for chunk in raw.as_bytes().chunks(3) {
            frames.extend(dec.push(chunk));
        }
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].event.as_deref(), Some("ping"));
        assert_eq!(frames[0].data.as_deref(), Some("{\"type\":\"ping\"}"));
        assert_eq!(frames[1].event.as_deref(), Some("message_stop"));
    }
}
