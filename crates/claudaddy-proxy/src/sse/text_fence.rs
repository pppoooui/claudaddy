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
        open_indent: usize,
        line_buf: String,
    },
    InFence {
        fence_char: char,
        fence_len: usize,
        open_indent: usize,
        at_line_start: bool,
        /// Small prefix buffer at line start to recognize closing fences split across tiny deltas.
        close_candidate: String,
        line_cannot_be_close: bool,
    },
}

const SOFT_PROSE_FLUSH_BYTES: usize = 280;
const MIN_SENTENCE_FLUSH_CHARS: usize = 12;
const MAX_FENCE_LEAD_INDENT_CHARS: usize = 32;

/// Deterministic streaming state machine for a single Anthropic `text` content block.
///
/// Guarantees:
/// 1. Markdown fenced code blocks (```` ``` ```` and `~~~`, 3+ chars per CommonMark, including
///    list-indented code fences) are emitted as `TextSegment::Passthrough` with **zero buffering
///    latency** even when fence delimiters are split across 1-character SSE deltas.
/// 2. Natural-language prose is flushed on newlines and (when enabled) safe sentence/clause
///    boundaries without splitting inside inline code (`` `...` ``), Markdown links, abbreviations,
///    or list markers.
#[derive(Debug, Clone)]
pub struct TextFenceStreamMachine {
    state: FenceState,
    allow_mid_line_flush: bool,
}

impl Default for TextFenceStreamMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl TextFenceStreamMachine {
    pub fn new() -> Self {
        Self::with_mid_line_flush(true)
    }

    /// Create a fence state machine controlling whether prose may flush mid-line on sentence
    /// boundaries (`true` for ZhOnly low latency, `false` for Bilingual to keep Markdown
    /// blockquotes aligned to full line boundaries).
    pub fn with_mid_line_flush(allow_mid_line_flush: bool) -> Self {
        Self {
            state: FenceState::Prose {
                prose_buf: String::new(),
                at_line_start: true,
                pending_prefix: String::new(),
            },
            allow_mid_line_flush,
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
        let allow_mid_line_flush = self.allow_mid_line_flush;
        match &mut self.state {
            FenceState::Prose {
                prose_buf,
                at_line_start,
                pending_prefix,
            } => {
                if *at_line_start {
                    let (lead_bytes, indent_width) = leading_ws_indent(pending_prefix);
                    let after_spaces = &pending_prefix[lead_bytes..];

                    if after_spaces.is_empty()
                        && (ch == ' ' || ch == '\t')
                        && lead_bytes < MAX_FENCE_LEAD_INDENT_CHARS
                    {
                        pending_prefix.push(ch);
                        return;
                    }

                    if (ch == '`' || ch == '~')
                        && (after_spaces.is_empty() || after_spaces.chars().all(|c| c == ch))
                    {
                        pending_prefix.push(ch);
                        let fence_len = pending_prefix.len() - lead_bytes;
                        if fence_len >= 3 {
                            // Flush any buffered prose before entering opening fence line check.
                            if !prose_buf.is_empty() {
                                out.push(TextSegment::Prose(std::mem::take(prose_buf)));
                            }
                            let line_buf = std::mem::take(pending_prefix);
                            self.state = FenceState::FenceOpeningLine {
                                fence_char: ch,
                                fence_len,
                                open_indent: indent_width,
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
                } else if allow_mid_line_flush && should_flush_prose_mid_line(prose_buf) {
                    out.push(TextSegment::Prose(std::mem::take(prose_buf)));
                }
            }

            FenceState::FenceOpeningLine {
                fence_char,
                fence_len,
                open_indent,
                line_buf,
            } => {
                let fc = *fence_char;
                let mut fl = *fence_len;
                let oi = *open_indent;
                // Allow additional opening fence chars right after the first 3 (e.g. ````).
                let trimmed_start = line_buf.trim_start_matches([' ', '\t']);
                if ch == fc && trimmed_start.chars().all(|c| c == fc) {
                    fl += 1;
                    *fence_len = fl;
                }
                line_buf.push(ch);

                if ch == '\n' {
                    // CommonMark check: backtick fence info string cannot contain another backtick.
                    let after_lead = line_buf.trim_start_matches([' ', '\t']);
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
                            open_indent: oi,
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
                open_indent,
                at_line_start,
                close_candidate,
                line_cannot_be_close,
            } => {
                let fc = *fence_char;
                let fl = *fence_len;
                let max_close_indent = open_indent.saturating_add(3);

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
                    let is_closing = is_valid_closing_fence(close_candidate, fc, fl, max_close_indent);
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
                if can_still_be_closing_fence(&test, fc, max_close_indent) {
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

fn leading_ws_indent(s: &str) -> (usize, usize) {
    let mut byte_len = 0usize;
    let mut width = 0usize;
    for b in s.bytes() {
        match b {
            b' ' => {
                byte_len += 1;
                width += 1;
            }
            b'\t' => {
                byte_len += 1;
                width += 4;
            }
            _ => break,
        }
    }
    (byte_len, width)
}

fn can_still_be_closing_fence(prefix: &str, fence_char: char, max_indent: usize) -> bool {
    let (lead_bytes, indent_width) = leading_ws_indent(prefix);
    if indent_width > max_indent {
        return false;
    }
    let mut chars = prefix[lead_bytes..].chars().peekable();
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

fn is_valid_closing_fence(line: &str, fence_char: char, min_len: usize, max_indent: usize) -> bool {
    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
    let (lead_bytes, indent_width) = leading_ws_indent(trimmed);
    if indent_width > max_indent {
        return false;
    }
    let after = &trimmed[lead_bytes..];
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

