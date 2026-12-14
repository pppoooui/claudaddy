use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use claudaddy_core::{
    AppPaths, ProfileConfig, ProfileStore, TranslationMode, TranslationProviderKind, redact_secret,
    validate_profile_id,
};
use claudaddy_gateway::{StaticProxySpec, probe_static_proxy};
use claudaddy_proxy::{ProxyManager, validate_profile_proxy_config};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "claudaddy",
    version,
    about = "Claudaddy — Multi-Profile Bidirectional Streaming Translation Proxy & Isolation Engine"
)]
struct Cli {
    /// Override application data directory (also honors CLAUDADDY_DATA_DIR).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Manage isolated profiles (independent port, cache, translation config, static IP, VM dir).
    Profile {
        #[command(subcommand)]
        action: ProfileCommands,
    },
    /// Start or inspect bidirectional translation proxies.
    Proxy {
        #[command(subcommand)]
        action: ProxyCommands,
    },
    /// Print shell export statements to connect official Claude Code CLI to a profile proxy.
    Env {
        /// Profile ID (defaults to active profile, then `default`).
        profile: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum ProfileCommands {
    /// Create a new isolated profile.
    Create {
        /// Unique profile slug (e.g. work-us, personal-jp).
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        mode: Option<TranslationMode>,
        #[arg(long)]
        deepseek_key: Option<String>,
        #[arg(long)]
        translator_base_url: Option<String>,
        #[arg(long)]
        translator_model: Option<String>,
        #[arg(long)]
        target_lang: Option<String>,
        /// Static residential proxy (`socks5://...`, `http://...`, or `host:port:user:pass`).
        #[arg(long)]
        proxy: Option<String>,
        /// Allow host-direct egress without a static proxy (`kill_switch=false`).
        #[arg(long, default_value_t = false)]
        allow_direct: bool,
        #[arg(long)]
        upstream_base_url: Option<String>,
    },
    /// List all configured profiles.
    List,
    /// Show profile details (secrets redacted).
    Show { id: String },
    /// Update translation mode (`zh_only`, `bilingual`, `off`) on disk and live if running.
    Mode { id: String, mode: TranslationMode },
    /// Configure translation API provider (defaults to DeepSeek).
    Translator {
        id: String,
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        target_lang: Option<String>,
    },
    /// Configure static residential proxy and Kill Switch for a profile.
    SetProxy {
        id: String,
        /// Proxy string (`host:port:user:pass`, `socks5://...`, `http://...`), or `none` to disable.
        spec: String,
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        kill_switch: bool,
    },
    /// Delete a profile and its isolated directory/cache.
    Delete { id: String },
}

#[derive(Subcommand, Debug)]
enum ProxyCommands {
    /// Start one profile proxy or all profiles concurrently.
    Start {
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Pure-local self-check of a profile's static proxy, exit IP, timezone, and translator readiness.
    Check {
        /// Profile ID (defaults to active profile, then `default`).
        profile: Option<String>,
        /// Optional custom IP probe URL (primarily for local/offline verification).
        #[arg(long, hide = true)]
        probe_url: Option<String>,
    },
}

/// Resolve an explicit profile ID or, when omitted, prefer `active_profile_id` from global config,
/// falling back to `default` (or creating default when `create_default_if_empty` is true).
fn resolve_target_profile(
    store: &ProfileStore,
    explicit_id: Option<&str>,
    create_default_if_empty: bool,
) -> Result<ProfileConfig> {
    if let Some(id) = explicit_id {
        return Ok(store.load_profile(id)?);
    }
    if let Ok(global) = store.load_global()
        && let Some(active_id) = global.active_profile_id.as_deref()
        && let Ok(prof) = store.load_profile(active_id)
    {
        return Ok(prof);
    }
    if let Ok(prof) = store.load_profile("default") {
        return Ok(prof);
    }
    if create_default_if_empty {
        return Ok(store.ensure_default_profile()?);
    }
    if let Some(first) = store.list_profiles()?.into_iter().next() {
        return Ok(first);
    }
    Err(claudaddy_core::CoreError::ProfileNotFound("default".into()).into())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let paths = match cli.data_dir {
        Some(dir) => AppPaths::from_dir(dir),
        None => AppPaths::resolve(),
    };
    let store = ProfileStore::new(paths);

    match cli.command {
        Commands::Profile { action } => handle_profile(store, action).await,
        Commands::Proxy { action } => handle_proxy(store, action).await,
        Commands::Env { profile } => {
            let prof = resolve_target_profile(&store, profile.as_deref(), true)?;
            println!("export ANTHROPIC_BASE_URL=\"{}\"", prof.local_base_url());
            println!("# Now run official Claude Code CLI unchanged: claude");
            Ok(())
        }
    }
}

fn validate_http_url(label: &str, raw: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(raw)
        .with_context(|| format!("invalid {label} '{raw}': malformed URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("invalid {label} '{raw}': must use http:// or https://");
    }
    if parsed.host_str().is_none_or(|h| h.is_empty()) {
        bail!("invalid {label} '{raw}': missing host");
    }
    Ok(())
}

fn redact_proxy_spec_for_display(raw: &str) -> String {
    match StaticProxySpec::parse(raw) {
        Ok(parsed) => parsed.redacted_display(),
        Err(_) => redact_secret(raw),
    }
}

#[cfg(target_os = "macos")]
fn delete_desktop_keychain_entry(profile_id: &str, field: &str) {
    let account = format!("profile:{profile_id}:{field}");
    let _ = std::process::Command::new("/usr/bin/security")
        .args([
            "delete-generic-password",
            "-s",
            "com.claudaddy.desktop",
            "-a",
            &account,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(not(target_os = "macos"))]
fn delete_desktop_keychain_entry(_profile_id: &str, _field: &str) {}

async fn handle_profile(store: ProfileStore, action: ProfileCommands) -> Result<()> {
    match action {
        ProfileCommands::Create {
            id,
            name,
            port,
            mode,
            deepseek_key,
            translator_base_url,
            translator_model,
            target_lang,
            proxy,
            allow_direct,
            upstream_base_url,
        } => {
            // Validate ALL parameters before writing any files or touching active_profile_id.
            validate_profile_id(&id)?;
            if let Some(spec) = proxy.as_deref() {
                StaticProxySpec::parse(spec).context("invalid static proxy specification")?;
            }
            if let Some(url) = upstream_base_url.as_deref() {
                validate_http_url("upstream_base_url", url)?;
            }
            if let Some(url) = translator_base_url.as_deref() {
                validate_http_url("translator_base_url", url)?;
            }

            let created = store.create_profile(&id, name.as_deref(), port)?;
            let apply_res = store.update_profile(&created.id, |prof| {
                if let Some(m) = mode {
                    prof.translation.mode = m;
                }
                if let Some(k) = deepseek_key {
                    prof.translation.api_key = Some(k);
                }
                if let Some(base) = translator_base_url {
                    prof.translation.provider = TranslationProviderKind::OpenAiCompatible;
                    prof.translation.base_url = base;
                }
                if let Some(model) = translator_model {
                    prof.translation.model = model;
                }
                if let Some(lang) = target_lang {
                    prof.translation.target_lang = lang;
                }
                if let Some(spec) = proxy {
                    prof.static_proxy.enabled = true;
                    prof.static_proxy.raw_spec = Some(spec);
                    prof.static_proxy.kill_switch = true;
                } else if allow_direct {
                    prof.static_proxy.enabled = false;
                    prof.static_proxy.kill_switch = false;
                }
                if let Some(up) = upstream_base_url {
                    prof.upstream_base_url = up;
                }
                Ok(())
            });

            let prof = match apply_res {
                Ok(p) => p,
                Err(e) => {
                    let _ = store.delete_profile(&created.id);
                    return Err(e.into());
                }
            };
            println!(
                "Created profile '{}' ({}) -> {}",
                prof.id,
                prof.name,
                prof.local_base_url()
            );
        }

        ProfileCommands::List => {
            let report = store.list_profiles_report()?;
            if report.profiles.is_empty() && report.corrupted.is_empty() {
                println!(
                    "No profiles yet. Run `claudaddy profile create default` or `claudaddy proxy start`."
                );
                return Ok(());
            }
            println!(
                "{:<18} {:<24} {:<10} {:<10} {:<12} MODEL",
                "ID", "LISTEN", "MODE", "LANG", "PROXY"
            );
            for p in report.profiles {
                let proxy_str = if p.static_proxy.enabled {
                    if p.static_proxy.kill_switch {
                        "on(KS)"
                    } else {
                        "on"
                    }
                } else if p.static_proxy.kill_switch {
                    "locked(KS)"
                } else {
                    "direct"
                };
                println!(
                    "{:<18} {:<24} {:<10} {:<10} {:<12} {}",
                    p.id,
                    p.local_base_url(),
                    p.translation.mode,
                    p.translation.target_lang,
                    proxy_str,
                    p.translation.model
                );
            }
            for bad in report.corrupted {
                eprintln!(
                    "Warning: skipped corrupted profile '{}' ({}): {}",
                    bad.id, bad.path, bad.error
                );
            }
        }

        ProfileCommands::Show { id } => {
            let prof = store.load_profile(&id)?;
            let mut safe = prof.clone();
            if let Some(k) = safe.translation.api_key.as_deref() {
                safe.translation.api_key = Some(redact_secret(k));
            }
            if let Some(raw) = safe.static_proxy.raw_spec.as_deref() {
                safe.static_proxy.raw_spec = Some(redact_proxy_spec_for_display(raw));
            }
            println!("{}", serde_json::to_string_pretty(&safe)?);
        }

        ProfileCommands::Mode { id, mode } => {
            let prof = store.update_translation_mode(&id, mode)?;

            // Attempt live update on running proxy (best-effort), sending Bearer token if present.
            let url = format!("{}/_claudaddy/mode", prof.local_base_url());
            let token_path = store.paths().profile_dir(&id).join("proxy-control.token");
            let control_token = std::fs::read_to_string(&token_path)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()?;
            let mut req = client.post(&url).json(&serde_json::json!({ "mode": mode }));
            if let Some(tok) = control_token {
                req = req.bearer_auth(tok);
            }
            let live_ok = req
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());

            println!(
                "Profile '{}' mode set to '{}' (live reload: {})",
                id,
                mode,
                if live_ok {
                    "applied"
                } else {
                    "saved for next start"
                }
            );
        }

        ProfileCommands::Translator {
            id,
            api_key,
            base_url,
            model,
            target_lang,
        } => {
            if let Some(b) = base_url.as_deref() {
                validate_http_url("translator base_url", b)?;
            }
            let updating_key = api_key.is_some();
            let prof = store.update_profile(&id, |prof| {
                if let Some(k) = api_key {
                    let trimmed = k.trim().to_string();
                    prof.translation.api_key = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    };
                    prof.translation.api_key_ref = None;
                }
                if let Some(b) = base_url {
                    prof.translation.provider = TranslationProviderKind::OpenAiCompatible;
                    prof.translation.base_url = b;
                }
                if let Some(m) = model {
                    prof.translation.model = m;
                }
                if let Some(lang) = target_lang {
                    prof.translation.target_lang = lang;
                }
                Ok(())
            })?;
            if updating_key {
                delete_desktop_keychain_entry(&id, "translator_api_key");
            }
            println!(
                "Updated translator for '{}': {} ({}, key={})",
                prof.id,
                prof.translation.base_url,
                prof.translation.model,
                prof.translation
                    .effective_api_key()
                    .as_deref()
                    .map(redact_secret)
                    .unwrap_or_else(|| "<unset>".into())
            );
        }

        ProfileCommands::SetProxy {
            id,
            spec,
            kill_switch,
        } => {
            if spec.eq_ignore_ascii_case("none") || spec.eq_ignore_ascii_case("off") {
                store.update_profile(&id, |prof| {
                    prof.static_proxy.enabled = false;
                    prof.static_proxy.raw_spec = None;
                    prof.static_proxy.spec_ref = None;
                    prof.static_proxy.kill_switch = kill_switch;
                    Ok(())
                })?;
                delete_desktop_keychain_entry(&id, "static_proxy_spec");
                println!(
                    "Disabled static proxy for profile '{}' (kill_switch={})",
                    id, kill_switch
                );
            } else {
                let parsed = StaticProxySpec::parse(&spec)?;
                store.update_profile(&id, |prof| {
                    prof.static_proxy.enabled = true;
                    prof.static_proxy.raw_spec = Some(spec.clone());
                    prof.static_proxy.spec_ref = None;
                    prof.static_proxy.kill_switch = kill_switch;
                    Ok(())
                })?;
                delete_desktop_keychain_entry(&id, "static_proxy_spec");
                println!(
                    "Configured static proxy for '{}': {} (kill_switch={})",
                    id,
                    parsed.redacted_display(),
                    kill_switch
                );
            }
        }

        ProfileCommands::Delete { id } => {
            store.delete_profile(&id)?;
            delete_desktop_keychain_entry(&id, "static_proxy_spec");
            delete_desktop_keychain_entry(&id, "translator_api_key");
            println!("Deleted profile '{}'", id);
        }
    }
    Ok(())
}

async fn run_proxy_check(
    store: &ProfileStore,
    profile: Option<&str>,
    probe_url: Option<&str>,
) -> Result<()> {
    let prof = resolve_target_profile(store, profile, false)?;
    println!("=== ClauDaddy Local Environment Self-Check (Zero Telemetry) ===");
    println!("Profile:          {} ({})", prof.id, prof.name);
    println!("Proxy Listen:     {}", prof.local_base_url());
    println!("Upstream Base:    {}", prof.upstream_base_url);
    println!("Translation Mode: {}", prof.translation.mode);
    println!(
        "Translator API:   {} [{}]",
        prof.translation.base_url, prof.translation.model
    );
    println!(
        "Translator Key:   {}",
        prof.translation
            .effective_api_key()
            .as_deref()
            .map(redact_secret)
            .unwrap_or_else(|| "<NOT SET>".into())
    );

    let mut config_error: Option<String> = None;
    let proxy_label = if prof.static_proxy.enabled {
        match prof
            .static_proxy
            .raw_spec
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(spec) => match StaticProxySpec::parse(spec) {
                Ok(p) => p.redacted_display(),
                Err(e) => {
                    config_error = Some(e.to_string());
                    "<INVALID>".into()
                }
            },
            None => {
                config_error = Some("static proxy enabled without address".into());
                "<MISSING>".into()
            }
        }
    } else if prof.static_proxy.kill_switch {
        "locked (kill_switch=true)".into()
    } else {
        "disabled (direct)".into()
    };
    println!(
        "Static Proxy:     {} (kill_switch={})",
        proxy_label, prof.static_proxy.kill_switch
    );

    let vm_backend = claudaddy_vm::default_vm_backend();
    let vm_status = vm_backend.status(&prof.id).await;
    match vm_status {
        Ok(st) => println!("VM Backend:       {} ({:?})", st.backend, st.state),
        Err(e) => println!(
            "VM Backend:       {} (error: {e})",
            vm_backend.backend_name()
        ),
    }

    let probe = probe_static_proxy(&prof.static_proxy, probe_url, Duration::from_secs(10)).await;
    println!(
        "Egress Probe:     ok={} ({} ms)",
        probe.ok, probe.latency_ms
    );
    if let Some(ip) = &probe.exit_ip {
        println!("  Exit IP:        {ip}");
    }
    if let Some(country) = &probe.country {
        println!("  Country:        {country}");
    }
    if let Some(tz) = &probe.timezone {
        println!("  Timezone (TZ):  {tz}");
    }
    if let Some(err) = &probe.error {
        println!("  Error:          {err}");
    }

    if let Some(err) = config_error {
        bail!("self-check failed: invalid static proxy configuration ({err})");
    }
    if !probe.ok {
        bail!(
            "self-check failed: egress probe failed ({})",
            probe.error.unwrap_or_else(|| "unknown error".into())
        );
    }
    Ok(())
}

async fn handle_proxy(store: ProfileStore, action: ProxyCommands) -> Result<()> {
    match action {
        ProxyCommands::Start { profile, all } => {
            let targets = if all {
                let list = store.list_profiles()?;
                if list.is_empty() {
                    vec![store.ensure_default_profile()?]
                } else {
                    list
                }
            } else {
                vec![resolve_target_profile(&store, profile.as_deref(), true)?]
            };

            let mut manager = ProxyManager::new(store.clone());
            for prof in &targets {
                validate_profile_proxy_config(prof)?;
                let url = manager.start_profile(&prof.id).await?;
                println!(
                    "Profile '{}' listening at {} (mode={}, model={}, key={})",
                    prof.id,
                    url,
                    prof.translation.mode,
                    prof.translation.model,
                    prof.translation
                        .effective_api_key()
                        .as_deref()
                        .map(redact_secret)
                        .unwrap_or_else(|| "<unset - passthrough fallback>".into())
                );
                println!("  -> export ANTHROPIC_BASE_URL=\"{url}\" && claude");
            }

            info!("Press Ctrl+C to stop ClauDaddy proxy...");
            tokio::signal::ctrl_c().await?;
            info!("Shutting down proxies...");
            manager.stop_all().await;
            Ok(())
        }

        ProxyCommands::Check { profile, probe_url } => {
            run_proxy_check(&store, profile.as_deref(), probe_url.as_deref()).await
        }
    }
}

#[cfg(test)]
mod tests;
