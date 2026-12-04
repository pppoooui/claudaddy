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
fn detects_dropped_duplicate_and_unknown_placeholders_while_allowing_reordering() {
    let masked = MaskedText::mask("请检查 `main.rs` 和 `lib.rs`");
    assert_eq!(masked.spans.len(), 2);

    // Dropped placeholder -> error
    assert!(matches!(
        masked.restore("Please check [[CD_0]] only"),
        Err(ProxyError::PlaceholderMismatch(_))
    ));
    // Duplicate placeholder -> error
    assert!(matches!(
        masked.restore("Please check [[CD_0]], [[CD_0]], and [[CD_1]]"),
        Err(ProxyError::PlaceholderMismatch(_))
    ));
    // Extra out-of-range placeholder -> error
    assert!(matches!(
        masked.restore("Please check [[CD_0]], [[CD_1]], and [[CD_99]]"),
        Err(ProxyError::PlaceholderMismatch(_))
    ));
    // Reordering for natural target grammar -> allowed!
    let reordered = masked.restore("Please check [[CD_1]] and [[CD_0]]").unwrap();
    assert_eq!(reordered, "Please check `lib.rs` and `main.rs`");

    // Even when source has 0 spans, hallucinated placeholder must fail
    let plain = MaskedText::mask("你好世界");
    assert!(plain.spans.is_empty());
    assert!(matches!(
        plain.restore("Hello [[CD_0]]"),
        Err(ProxyError::PlaceholderMismatch(_))
    ));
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
