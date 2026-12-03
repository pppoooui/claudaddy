use std::sync::LazyLock;

use regex::Regex;

use crate::error::{ProxyError, ProxyResult};

/// Known Claude Code injected XML / system tags that MUST never be translated.
const CLAUDE_PROTECTED_TAGS: &[&str] = &[
    "system-reminder",
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "ide_opened_file",
    "ide_selection",
    "user-prompt-submit-hook",
    "fast_mode_info",
    "task-notification",
    "teammate-message",
    "claude_background_info",
];

static URL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"https?://[^\s<>)\]"'，。；：！？、`]+"#).expect("valid URL regex")
});

static WIN_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[A-Za-z]:\\[^\s<>:"|?*，。；：！？、`]+"#).expect("valid Windows path regex")
});

static AT_FILE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(^|[\s(\[（【，。；：！？、])(@[A-Za-z0-9_.\-/~]+(?::\d+(?:-\d+)?)?)"#)
        .expect("valid @file regex")
});

static SLASH_CMD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^([ \t]*)(/[a-zA-Z][a-zA-Z0-9:_-]*)(?:[ \t]|$)"#)
        .expect("valid slash command regex")
});

static PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:\./|\.\./|~/)[A-Za-z0-9_.+/\-]+|/[A-Za-z0-9_.+\-]+(?:/[A-Za-z0-9_.+\-]+)+/?|[A-Za-z0-9_.\-]+/[A-Za-z0-9_.\-]+(?:/[A-Za-z0-9_.\-]+)+|[A-Za-z0-9_.\-]+/[A-Za-z0-9_.\-]+\.[A-Za-z0-9]{1,8}\b"#,
    )
    .expect("valid path regex")
});

static FILENAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\b[A-Za-z0-9_.\-]+\.(?:rs|ts|tsx|js|jsx|mjs|cjs|py|go|swift|toml|json|yaml|yml|md|sh|zsh|bash|sql|css|scss|html|xml|env|lock|txt|cfg|ini|c|h|cc|cpp|hpp|java|kt|rb|php|vue|svelte|dmg|exe|msi)\b"#,
    )
    .expect("valid filename regex")
});

static CLI_FLAG_OR_ENV_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(^|[\s(\[（【，。；：！？、])(--[A-Za-z0-9][A-Za-z0-9_-]*(?:=[^\s，。；：！？、`]+)?|\$\{[A-Z_][A-Z0-9_]*\}|\$[A-Z_][A-Z0-9_]*)"#,
    )
    .expect("valid cli flag/env regex")
});

static PLACEHOLDER_RESTORE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:\[\s*\[|【\s*【)\s*(?:CD|cd)_(\d+)\s*(?:\]\s*\]|】\s*】)"#)
        .expect("valid placeholder restore regex")
});

static PLACEHOLDER_STRIP_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\[\[CD_\d+\]\]"#).expect("valid strip regex"));

#[derive(Debug, Clone)]
pub struct MaskedText {
    pub masked: String,
    pub spans: Vec<String>,
}

impl MaskedText {
    /// Extract and protect code fences, Claude system XML tags, inline code, URLs,
    /// `@file` references, paths, filenames, slash commands, CLI flags, and env vars.
    pub fn mask(input: &str) -> Self {
        let mut spans = Vec::new();
        let structural = mask_structural(input, &mut spans);
        let masked = mask_inline_tokens(&structural, &mut spans);
        Self { masked, spans }
    }

    /// Extract only inline tokens (used for downstream prose segments already known
    /// to be outside fenced code blocks).
    pub fn mask_prose(input: &str) -> Self {
        let mut spans = Vec::new();
        let structural = mask_inline_code_and_xml(input, &mut spans);
        let masked = mask_inline_tokens(&structural, &mut spans);
        Self { masked, spans }
    }

    /// Plain text with all `[[CD_n]]` placeholders removed, for script detection heuristics.
    pub fn unprotected_text(&self) -> String {
        PLACEHOLDER_STRIP_RE
            .replace_all(&self.masked, " ")
            .into_owned()
    }

    /// Returns true if the unprotected portion contains CJK or other non-Latin natural
    /// language characters that warrant `user -> English` translation.
    pub fn needs_user_to_english(&self) -> bool {
        let plain = self.unprotected_text();
        plain.chars().any(is_non_latin_script_char)
    }

    /// Returns true if the unprotected portion needs translation into `upstream_lang`
    /// (`English`, `Japanese`, `Korean`, etc.).
    pub fn needs_user_to_upstream(&self, upstream_lang: &str) -> bool {
        if upstream_lang.eq_ignore_ascii_case("english") {
            return self.needs_user_to_english();
        }
        let plain = self.unprotected_text();
        let mut ascii_letters = 0usize;
        let mut han_chars = 0usize;
        let mut kana_chars = 0usize;
        let mut hangul_chars = 0usize;
        let mut other_alpha = 0usize;
        for ch in plain.chars() {
            if ch.is_ascii_alphabetic() {
                ascii_letters += 1;
            } else if is_kana_char(ch) {
                kana_chars += 1;
            } else if is_hangul_char(ch) {
                hangul_chars += 1;
            } else if is_han_char(ch) {
                han_chars += 1;
            } else if ch.is_alphabetic() {
                other_alpha += 1;
            }
        }
        if upstream_lang.eq_ignore_ascii_case("japanese") {
            // Pure Japanese text almost always contains kana; Chinese Han-only text or English/Korean needs translation
            if kana_chars > 0 && ascii_letters < 4 && hangul_chars == 0 && other_alpha == 0 {
                return false;
            }
            return han_chars > 0 || ascii_letters >= 2 || hangul_chars > 0 || other_alpha > 0;
        }
        if upstream_lang.eq_ignore_ascii_case("korean") {
            if hangul_chars > 0 && han_chars == 0 && kana_chars == 0 && ascii_letters < 4 {
                return false;
            }
            return han_chars > 0 || kana_chars > 0 || ascii_letters >= 2 || other_alpha > 0;
        }
        plain.chars().any(char::is_alphabetic)
    }

    /// Returns true if the unprotected portion contains prose worth translating
    /// into `target_lang` (handles English, Japanese, Korean, and other source languages
    /// while skipping text already written in `target_lang`).
    pub fn needs_english_to_target(&self, target_lang: &str) -> bool {
        let plain = self.unprotected_text();
        let mut ascii_letters = 0usize;
        let mut han_chars = 0usize;
        let mut kana_chars = 0usize;
        let mut hangul_chars = 0usize;
        let mut other_alpha = 0usize;
        for ch in plain.chars() {
            if ch.is_ascii_alphabetic() {
                ascii_letters += 1;
            } else if is_kana_char(ch) {
                kana_chars += 1;
            } else if is_hangul_char(ch) {
                hangul_chars += 1;
            } else if is_han_char(ch) {
                han_chars += 1;
            } else if ch.is_alphabetic() {
                other_alpha += 1;
            }
        }

        let target_lower = target_lang.to_ascii_lowercase();
        if target_lower.starts_with("zh") {
            // Japanese (kana) or Korean (hangul) replies MUST always be translated into Chinese
            if kana_chars > 0 || hangul_chars > 0 || other_alpha >= 2 {
                return true;
            }
            if ascii_letters < 2 {
                return false;
            }
            // Already Chinese-dominant prose (e.g. Chinese sentence mentioning a short identifier)
            if han_chars >= 4 && han_chars * 2 >= ascii_letters {
                return false;
            }
            return true;
        }

        if target_lower.starts_with("en") {
            return han_chars > 0 || kana_chars > 0 || hangul_chars > 0 || other_alpha >= 2;
        }

        ascii_letters >= 2 || han_chars > 0 || kana_chars > 0 || hangul_chars > 0 || other_alpha >= 2
    }

    /// Restore all protected spans into `translated`, verifying every placeholder survived.
    pub fn restore(&self, translated: &str) -> ProxyResult<String> {
        if self.spans.is_empty() {
            return Ok(translated.to_string());
        }

        let mut seen = vec![false; self.spans.len()];
        let mut out = String::with_capacity(translated.len() + 64);
        let mut last = 0usize;

        for caps in PLACEHOLDER_RESTORE_RE.captures_iter(translated) {
            let full = caps.get(0).unwrap();
            out.push_str(&translated[last..full.start()]);
            let idx_str = caps.get(1).unwrap().as_str();
            if let Ok(idx) = idx_str.parse::<usize>() {
                if let Some(original) = self.spans.get(idx) {
                    seen[idx] = true;
                    out.push_str(original);
                } else {
                    out.push_str(full.as_str());
                }
            } else {
                out.push_str(full.as_str());
            }
            last = full.end();
        }
        out.push_str(&translated[last..]);

        let missing: Vec<usize> = seen
            .iter()
            .enumerate()
            .filter_map(|(i, &ok)| (!ok).then_some(i))
            .collect();
        if !missing.is_empty() {
            return Err(ProxyError::PlaceholderMismatch(missing));
        }

        Ok(out)
    }
}

fn push_placeholder(spans: &mut Vec<String>, raw: &str) -> String {
    let idx = spans.len();
    spans.push(raw.to_string());
    format!("[[CD_{idx}]]")
}

/// Phase A (full): mask fenced code blocks, Claude XML tags, and inline code spans linearly.
fn mask_structural(input: &str, spans: &mut Vec<String>) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut at_line_start = true;

    while i < len {
        // 1. Check fenced code block at line start (up to 3 leading spaces)
        if at_line_start
            && let Some((fence_char, fence_len, open_line_end)) = detect_fence_open(input, i)
        {
            let block_end = find_fence_close(input, open_line_end, fence_char, fence_len);
            let token = push_placeholder(spans, &input[i..block_end]);
            out.push_str(&token);
            at_line_start = block_end == len || input[..block_end].ends_with('\n');
            i = block_end;
            continue;
        }

        // 2. Check Claude Code XML / system tags
        if bytes[i] == b'<'
            && let Some(end) = match_claude_xml_block(input, i)
        {
            let token = push_placeholder(spans, &input[i..end]);
            out.push_str(&token);
            at_line_start = input[..end].ends_with('\n');
            i = end;
            continue;
        }

        // 3. Check inline code backticks (`...`, ``...``)
        if bytes[i] == b'`'
            && let Some(end) = match_inline_code(input, i)
        {
            let token = push_placeholder(spans, &input[i..end]);
            out.push_str(&token);
            at_line_start = false;
            i = end;
            continue;
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        at_line_start = ch == '\n';
        i += ch.len_utf8();
    }

    out
}

/// Phase A (prose-only): mask Claude XML tags and inline code spans (no line-level fences).
fn mask_inline_code_and_xml(input: &str, spans: &mut Vec<String>) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<'
            && let Some(end) = match_claude_xml_block(input, i)
        {
            let token = push_placeholder(spans, &input[i..end]);
            out.push_str(&token);
            i = end;
            continue;
        }
        if bytes[i] == b'`'
            && let Some(end) = match_inline_code(input, i)
        {
            let token = push_placeholder(spans, &input[i..end]);
            out.push_str(&token);
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn detect_fence_open(input: &str, line_start: usize) -> Option<(u8, usize, usize)> {
    let rest = &input[line_start..];
    let line_end_rel = rest.find('\n').map(|p| p + 1).unwrap_or(rest.len());
    let line = &rest[..line_end_rel];
    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);

    let mut lead_spaces = 0usize;
    for b in trimmed.bytes() {
        if b == b' ' && lead_spaces < 3 {
            lead_spaces += 1;
        } else {
            break;
        }
    }
    let after_spaces = &trimmed.as_bytes()[lead_spaces..];
    if after_spaces.len() < 3 {
        return None;
    }
    let fence_char = after_spaces[0];
    if fence_char != b'`' && fence_char != b'~' {
        return None;
    }
    let fence_len = after_spaces
        .iter()
        .take_while(|&&b| b == fence_char)
        .count();
    if fence_len < 3 {
        return None;
    }
    // CommonMark: backtick fence info string cannot contain backticks
    let info = &after_spaces[fence_len..];
    if fence_char == b'`' && info.contains(&b'`') {
        return None;
    }

    Some((fence_char, fence_len, line_start + line_end_rel))
}

fn find_fence_close(input: &str, mut pos: usize, fence_char: u8, min_len: usize) -> usize {
    let len = input.len();
    while pos < len {
        let rest = &input[pos..];
        let line_end_rel = rest.find('\n').map(|p| p + 1).unwrap_or(rest.len());
        let line = &rest[..line_end_rel];
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);

        let mut lead_spaces = 0usize;
        for b in trimmed.bytes() {
            if b == b' ' && lead_spaces < 3 {
                lead_spaces += 1;
            } else {
                break;
            }
        }
        let after = &trimmed.as_bytes()[lead_spaces..];
        let count = after.iter().take_while(|&&b| b == fence_char).count();
        if count >= min_len && after[count..].iter().all(|&b| b == b' ' || b == b'\t') {
            return pos + line_end_rel;
        }
        pos += line_end_rel;
    }
    len
}

fn match_claude_xml_block(input: &str, start: usize) -> Option<usize> {
    let rest = &input[start..];
    if !rest.starts_with('<') || rest.starts_with("</") {
        return None;
    }
    let close_angle = rest.find('>')?;
    let open_inner = &rest[1..close_angle];
    let tag_name = open_inner
        .split(|c: char| c.is_ascii_whitespace() || c == '/')
        .next()
        .unwrap_or("");
    if tag_name.is_empty() {
        return None;
    }

    let is_known = CLAUDE_PROTECTED_TAGS.contains(&tag_name)
        || tag_name.starts_with("antml:")
        || tag_name.starts_with("claude_");
    if !is_known {
        return None;
    }

    // Self-closing tag
    if open_inner.trim_end().ends_with('/') {
        return Some(start + close_angle + 1);
    }

    let close_tag = format!("</{tag_name}>");
    let after_open = start + close_angle + 1;
    let close_rel = input[after_open..].find(&close_tag)?;
    Some(after_open + close_rel + close_tag.len())
}

fn match_inline_code(input: &str, start: usize) -> Option<usize> {
    let bytes = input.as_bytes();
    let tick_count = bytes[start..].iter().take_while(|&&b| b == b'`').count();
    if tick_count == 0 {
        return None;
    }
    let mut i = start + tick_count;
    while i < bytes.len() {
        // Don't cross double newlines for inline code
        if bytes[i] == b'\n' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            return None;
        }
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if run == tick_count {
                return Some(i + run);
            }
            i += run;
            continue;
        }
        i += 1;
    }
    None
}

/// Phase B: mask URLs, paths, `@file`, slash commands, filenames, CLI flags, and env vars
/// while skipping already-created `[[CD_n]]` placeholders.
fn mask_inline_tokens(input: &str, spans: &mut Vec<String>) -> String {
    let s =
        replace_outside_placeholders(input, spans, |seg, sp| replace_full_match(seg, &URL_RE, sp));
    let s = replace_outside_placeholders(&s, spans, |seg, sp| {
        replace_full_match(seg, &WIN_PATH_RE, sp)
    });
    let s = replace_outside_placeholders(&s, spans, |seg, sp| {
        replace_group_match(seg, &AT_FILE_RE, 2, sp)
    });
    let s = replace_outside_placeholders(&s, spans, |seg, sp| {
        replace_group_match(seg, &SLASH_CMD_RE, 2, sp)
    });
    let s =
        replace_outside_placeholders(&s, spans, |seg, sp| replace_full_match(seg, &PATH_RE, sp));
    let s = replace_outside_placeholders(&s, spans, |seg, sp| {
        replace_full_match(seg, &FILENAME_RE, sp)
    });
    replace_outside_placeholders(&s, spans, |seg, sp| {
        replace_group_match(seg, &CLI_FLAG_OR_ENV_RE, 2, sp)
    })
}

fn replace_outside_placeholders<F>(input: &str, spans: &mut Vec<String>, mut f: F) -> String
where
    F: FnMut(&str, &mut Vec<String>) -> String,
{
    let mut out = String::with_capacity(input.len());
    let mut last = 0usize;
    for m in PLACEHOLDER_STRIP_RE.find_iter(input) {
        if m.start() > last {
            out.push_str(&f(&input[last..m.start()], spans));
        }
        out.push_str(m.as_str());
        last = m.end();
    }
    if last < input.len() {
        out.push_str(&f(&input[last..], spans));
    }
    out
}

fn replace_full_match(seg: &str, re: &Regex, spans: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(seg.len());
    let mut last = 0usize;
    for m in re.find_iter(seg) {
        out.push_str(&seg[last..m.start()]);
        let tok = push_placeholder(spans, m.as_str());
        out.push_str(&tok);
        last = m.end();
    }
    out.push_str(&seg[last..]);
    out
}

fn replace_group_match(seg: &str, re: &Regex, group_idx: usize, spans: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(seg.len());
    let mut last = 0usize;
    for caps in re.captures_iter(seg) {
        if let Some(m) = caps.get(group_idx) {
            out.push_str(&seg[last..m.start()]);
            let tok = push_placeholder(spans, m.as_str());
            out.push_str(&tok);
            last = m.end();
        }
    }
    out.push_str(&seg[last..]);
    out
}

pub fn is_han_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

pub fn is_kana_char(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF)
}

pub fn is_hangul_char(ch: char) -> bool {
    matches!(ch as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF)
}

pub fn is_cjk_char(ch: char) -> bool {
    is_han_char(ch) || is_kana_char(ch) || is_hangul_char(ch)
}

pub fn is_non_latin_script_char(ch: char) -> bool {
    is_cjk_char(ch)
        || matches!(
            ch as u32,
            0x0400..=0x04FF // Cyrillic
                | 0x0600..=0x06FF // Arabic
                | 0x0E00..=0x0E7F // Thai
                | 0x0900..=0x097F // Devanagari
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_and_restores_all_protected_constructs() {
        let input = concat!(
            "<system-reminder>\nKeep secret 中文 tag untouched\n</system-reminder>\n",
            "请检查 @crates/claudaddy-proxy/src/sse.rs 的 `parse_event()`，",
            "运行 --release 并查看 https://api.anthropic.com/v1/messages 和 Cargo.toml\n",
            "```rust\n",
            "fn main() { /* 中文注释 */ println!(\"hi\"); }\n",
            "```\n"
        );

        let masked = MaskedText::mask(input);
        assert!(masked.needs_user_to_english());
        assert!(!masked.masked.contains("<system-reminder>"));
        assert!(!masked.masked.contains("parse_event()"));
        assert!(!masked.masked.contains("println!"));
        assert!(!masked.masked.contains("https://api.anthropic.com"));
        assert!(
            !masked
                .masked
                .contains("@crates/claudaddy-proxy/src/sse.rs")
        );
        assert!(!masked.masked.contains("Cargo.toml"));
        assert!(!masked.masked.contains("--release"));

        // Simulate LLM translating only prose while keeping placeholders intact (including a minor spacing quirk)
        let simulated_llm = masked
            .masked
            .replace("请检查", "Please check")
            .replace("的", "for")
            .replace("运行", "run")
            .replace("并查看", "and inspect")
            .replace("和", "and")
            .replace("[[CD_0]]", "【【CD_0】】");

        let restored = masked.restore(&simulated_llm).unwrap();
        assert!(
            restored
                .contains("<system-reminder>\nKeep secret 中文 tag untouched\n</system-reminder>")
        );
        assert!(restored.contains("@crates/claudaddy-proxy/src/sse.rs"));
        assert!(restored.contains("`parse_event()`"));
        assert!(restored.contains("--release"));
        assert!(restored.contains("https://api.anthropic.com/v1/messages"));
        assert!(restored.contains("Cargo.toml"));
        assert!(restored.contains("fn main() { /* 中文注释 */ println!(\"hi\"); }"));
    }

    #[test]
    fn skips_pure_english_and_bare_slash_commands() {
        let m1 = MaskedText::mask("Please refactor src/main.rs and run `cargo test`");
        assert!(!m1.needs_user_to_english());

        let m2 = MaskedText::mask("/compact");
        assert!(!m2.needs_user_to_english());

        let m3 = MaskedText::mask("/compact 保留架构设计决策");
        assert!(m3.needs_user_to_english());
        assert!(!m3.masked.contains("/compact"));
        assert!(m3.spans.iter().any(|s| s == "/compact"));
    }

    #[test]
    fn detects_dropped_placeholder_safely() {
        let masked = MaskedText::mask("请检查 `main.rs` 里的函数");
        let corrupted = "Please check the function"; // dropped [[CD_0]]
        let res = masked.restore(corrupted);
        assert!(matches!(res, Err(ProxyError::PlaceholderMismatch(_))));
    }

    #[test]
    fn does_not_treat_email_as_at_file_or_and_or_as_path() {
        let m = MaskedText::mask("请发给 user@example.com 选择 yes/no");
        assert!(m.spans.is_empty(), "unexpected masked spans: {:?}", m.spans);
    }

    #[test]
    fn multilang_upstream_and_downstream_script_detection() {
        // Chinese -> Japanese / Korean upstream MUST trigger translation
        let cn = MaskedText::mask("检查文档并修复错误");
        assert!(cn.needs_user_to_upstream("English"));
        assert!(cn.needs_user_to_upstream("Japanese"));
        assert!(cn.needs_user_to_upstream("Korean"));

        // Already Japanese/Korean upstream skips redundant calls
        let jp = MaskedText::mask("ドキュメントを確認してください");
        assert!(!jp.needs_user_to_upstream("Japanese"));
        let kr = MaskedText::mask("문서를 확인해 주세요");
        assert!(!kr.needs_user_to_upstream("Korean"));

        // Downstream into zh-CN MUST translate Japanese & Korean replies, NEVER re-translate pure Chinese!
        assert!(jp.needs_english_to_target("zh-CN"));
        assert!(kr.needs_english_to_target("zh-CN"));
        assert!(!cn.needs_english_to_target("zh-CN"));
    }
}
