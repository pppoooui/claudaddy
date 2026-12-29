#[tauri::command]
async fn translate_code_draft(
    state: State<'_, AppState>,
    profile_id: String,
    text: String,
    reply: Option<bool>,
) -> Result<String, String> {
    code_translate(&state, &profile_id, &text, reply.unwrap_or(false)).await
}
async fn code_translate(
    state: &AppState,
    id: &str,
    text: &str,
    reply: bool,
) -> Result<String, String> {
    use claudaddy_proxy::{MaskedText, OpenAiCompatibleTranslator, TranslationRequest, Translator};
    let raw = state.store.load_profile(id).map_err(|e| e.to_string())?;
    if !raw.static_proxy.enabled || !raw.static_proxy.kill_switch {
        return Err("请启用独立代理和断线阻断".into());
    }
    let mut profile = state.hydrate_profile_secrets(raw);
    let vm_dir = state.store.paths().profile_vm_dir(&profile.id);
    let (eff_proxy, _ephemeral_sb) = state
        .singbox
        .resolve_ephemeral_proxy(&profile.id, &vm_dir, &profile.static_proxy)
        .await?;
    profile.static_proxy = eff_proxy;
    let cfg = profile.translation;
    let masked = MaskedText::mask(text);
    if !reply && !masked.needs_user_to_upstream(&cfg.upstream_lang) {
        return Ok(text.into());
    }
    let req = TranslationRequest {
        text: masked.masked.clone(),
        target_lang: if reply {
            cfg.target_lang.clone()
        } else {
            cfg.upstream_lang.clone()
        },
        direction: if reply {
            claudaddy_core::TranslationDirection::EnglishToTarget
        } else {
            claudaddy_core::TranslationDirection::UserToEnglish
        },
    };
    let t = OpenAiCompatibleTranslator::routed(cfg, &profile.static_proxy)
        .map_err(|e| e.to_string())?;
    let out = t.translate(&req).await.map_err(|e| e.to_string())?;
    if out.trim().is_empty() {
        return Err("空译文".into());
    }
    masked.restore(&out).map_err(|e| e.to_string())
}

#[tauri::command]
async fn install_browser_translation_extensions(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    let (port, token) = state.resolve_agent_endpoint(&profile_id).await?;
    vm_agent::post_json(
        port,
        &token,
        "/v1/browser/translations",
        serde_json::json!({}),
        Duration::from_secs(30),
    )
    .await
    .map(|_| ())
    .map_err(|err| {
        if err.contains("404") || err.contains("not found") {
            "当前虚拟机 Agent 尚未更新：请先在左侧卡片停止并重新启动虚拟机，再点「安装 / 重装」".into()
        } else {
            err
        }
    })
}

#[cfg(test)]
mod official_tests {
    use claudaddy_proxy::MaskedText;
    #[test]
    fn code_prompt_roundtrip_and_missing_placeholder() {
        let draft = "请运行 `cat /workspace/a/marker` 并查看 https://example.org/a 和 ./src/main.rs\n```js\nconst a='中文'\n```";
        let m = MaskedText::mask(draft);
        assert!(m.needs_user_to_upstream("English"));
        for token in ["cat /workspace", "https://", "./src/main.rs", "const a"] {
            assert!(!m.masked.contains(token));
        }
        assert_eq!(m.restore(&m.masked).unwrap(), draft);
        assert!(m.restore("missing tokens").is_err());
    }
}
