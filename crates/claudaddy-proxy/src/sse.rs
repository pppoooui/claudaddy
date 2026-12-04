use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use claudaddy_core::TranslationMode;
use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::engine::TranslationEngine;

mod text_fence;
pub use text_fence::{TextFenceStreamMachine, TextSegment};

/// Incremental line-oriented byte-to-frame SSE decoder per WHATWG EventSource spec.
/// Handles `\r\n`, `\n`, `\r`, mixed line endings (`\n\r\n`, `\r\n\n`, `\r\r`), and arbitrary
/// chunk/UTF-8 boundaries cleanly.
#[derive(Debug, Default)]
pub struct SseFrameDecoder {
    line_buf: Vec<u8>,
    frame_lines: Vec<String>,
    pending_cr: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSseFrame {
    pub event: Option<String>,
    pub data: Option<String>,
    pub raw: String,
}

impl SseFrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<RawSseFrame> {
        let mut frames = Vec::new();
        for &b in chunk {
            if self.pending_cr {
                self.pending_cr = false;
                if b == b'\n' {
                    // Complete `\r\n` sequence already dispatched on `\r`.
                    continue;
                }
            }
            match b {
                b'\r' => {
                    self.pending_cr = true;
                    if let Some(frame) = self.complete_line() {
                        frames.push(frame);
                    }
                }
                b'\n' => {
                    if let Some(frame) = self.complete_line() {
                        frames.push(frame);
                    }
                }
                _ => self.line_buf.push(b),
            }
        }
        frames
    }

    pub fn finish(&mut self) -> Option<RawSseFrame> {
        self.pending_cr = false;
        if !self.line_buf.is_empty() {
            let line = String::from_utf8_lossy(&self.line_buf).into_owned();
            self.line_buf.clear();
            self.frame_lines.push(line);
        }
        self.dispatch_frame()
    }

    fn complete_line(&mut self) -> Option<RawSseFrame> {
        if self.line_buf.is_empty() {
            return self.dispatch_frame();
        }
        let line = String::from_utf8_lossy(&self.line_buf).into_owned();
        self.line_buf.clear();
        self.frame_lines.push(line);
        None
    }

    fn dispatch_frame(&mut self) -> Option<RawSseFrame> {
        if self.frame_lines.is_empty() {
            return None;
        }
        let lines = std::mem::take(&mut self.frame_lines);
        let mut raw = lines.join("\n");
        raw.push_str("\n\n");
        Some(parse_raw_sse_lines(&lines, raw))
    }
}

fn parse_raw_sse_lines(lines: &[String], raw: String) -> RawSseFrame {
    let mut event: Option<String> = None;
    let mut data_lines: Vec<String> = Vec::new();

    for line in lines {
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
    fn sse_decoder_handles_arbitrary_byte_splits_crlf_and_mixed_line_endings() {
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

        // Mixed `\n\r\n`, `\r\n\n`, and bare `\r\r`: both byte-by-byte and whole-chunk!
        let mixed = "data: one\n\r\ndata: two\r\n\ndata: three\r\rdata: four\r\n";
        for step in [1usize, mixed.len()] {
            let mut d = SseFrameDecoder::new();
            let mut out = Vec::new();
            for c in mixed.as_bytes().chunks(step) {
                out.extend(d.push(c));
            }
            if let Some(last) = d.finish() {
                out.push(last);
            }
            let datas: Vec<&str> = out.iter().filter_map(|f| f.data.as_deref()).collect();
            assert_eq!(datas, vec!["one", "two", "three", "four"]);
        }
    }
}
