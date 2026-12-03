use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use claudaddy_core::{
    AppPaths, ProfileStore, TranslationMode, TranslationProviderKind, redact_secret,
};
use claudaddy_gateway::{StaticProxySpec, probe_static_proxy};
use claudaddy_proxy::{ProxyManager, validate_profile_proxy_config};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(
    name = "claudaddy",
    version,
    about = "ClauDaddy — Multi-Profile Bidirectional Streaming Translation Proxy & Isolation Engine"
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
        /// Profile ID (defaults to active/default profile).
        #[arg(default_value = "default")]
        profile: String,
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
        #[arg(long, default_value_t = true)]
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
        #[arg(default_value = "default")]
        profile: String,
    },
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
            let prof = if profile == "default" {
                match store.load_profile("default") {
                    Ok(p) => p,
                    Err(_) => store.ensure_default_profile()?,
                }
            } else {
                store.load_profile(&profile)?
            };
            println!("export ANTHROPIC_BASE_URL=\"{}\"", prof.local_base_url());
            println!("# Now run official Claude Code CLI unchanged: claude");
            Ok(())
        }
    }
}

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
            upstream_base_url,
        } => {
            let mut prof = store.create_profile(&id, name.as_deref(), port)?;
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
                StaticProxySpec::parse(&spec).context("invalid static proxy specification")?;
                prof.static_proxy.enabled = true;
                prof.static_proxy.raw_spec = Some(spec);
                prof.static_proxy.kill_switch = true;
            }
            if let Some(up) = upstream_base_url {
                prof.upstream_base_url = up;
            }
            store.save_profile(&mut prof)?;
            println!(
                "Created profile '{}' ({}) -> {}",
                prof.id,
                prof.name,
                prof.local_base_url()
            );
        }

        ProfileCommands::List => {
            let profiles = store.list_profiles()?;
            if profiles.is_empty() {
                println!(
                    "No profiles yet. Run `claudaddy profile create default` or `claudaddy proxy start`."
                );
                return Ok(());
            }
            println!(
                "{:<18} {:<24} {:<10} {:<10} {:<12} MODEL",
                "ID", "LISTEN", "MODE", "LANG", "PROXY"
            );
            for p in profiles {
                let proxy_str = if p.static_proxy.enabled {
                    if p.static_proxy.kill_switch {
                        "on(KS)"
                    } else {
                        "on"
                    }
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
        }

        ProfileCommands::Show { id } => {
            let prof = store.load_profile(&id)?;
            let mut safe = prof.clone();
            if let Some(k) = safe.translation.api_key.as_deref() {
                safe.translation.api_key = Some(redact_secret(k));
            }
            if let Some(raw) = safe.static_proxy.raw_spec.as_deref()
                && let Ok(parsed) = StaticProxySpec::parse(raw)
            {
                safe.static_proxy.raw_spec = Some(parsed.redacted_display());
            }
            println!("{}", serde_json::to_string_pretty(&safe)?);
        }

        ProfileCommands::Mode { id, mode } => {
            let mut prof = store.load_profile(&id)?;
            prof.translation.mode = mode;
            store.save_profile(&mut prof)?;

            // Attempt live update on running proxy (best-effort)
            let url = format!("{}/_claudaddy/mode", prof.local_base_url());
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()?;
            let live_ok = client
                .post(&url)
                .json(&serde_json::json!({ "mode": mode }))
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
            let mut prof = store.load_profile(&id)?;
            if let Some(k) = api_key {
                prof.translation.api_key = Some(k);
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
            store.save_profile(&mut prof)?;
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
            let mut prof = store.load_profile(&id)?;
            if spec.eq_ignore_ascii_case("none") || spec.eq_ignore_ascii_case("off") {
                prof.static_proxy.enabled = false;
                prof.static_proxy.raw_spec = None;
                store.save_profile(&mut prof)?;
                println!("Disabled static proxy for profile '{}'", id);
            } else {
                let parsed = StaticProxySpec::parse(&spec)?;
                prof.static_proxy.enabled = true;
                prof.static_proxy.raw_spec = Some(spec);
                prof.static_proxy.kill_switch = kill_switch;
                store.save_profile(&mut prof)?;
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
            println!("Deleted profile '{}'", id);
        }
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
            } else if let Some(id) = profile {
                vec![store.load_profile(&id)?]
            } else {
                vec![store.ensure_default_profile()?]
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
        }

        ProxyCommands::Check { profile } => {
            let prof = store.load_profile(&profile)?;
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
            println!(
                "Static Proxy:     {} (kill_switch={})",
                if prof.static_proxy.enabled {
                    prof.static_proxy
                        .raw_spec
                        .as_deref()
                        .and_then(|s| StaticProxySpec::parse(s).ok())
                        .map(|p| p.redacted_display())
                        .unwrap_or_else(|| "<INVALID>".into())
                } else {
                    "disabled (direct)".into()
                },
                prof.static_proxy.kill_switch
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

            let probe = probe_static_proxy(&prof.static_proxy, None, Duration::from_secs(10)).await;
            println!(
                "Egress Probe:     ok={} ({} ms)",
                probe.ok, probe.latency_ms
            );
            if let Some(ip) = probe.exit_ip {
                println!("  Exit IP:        {ip}");
            }
            if let Some(country) = probe.country {
                println!("  Country:        {country}");
            }
            if let Some(tz) = probe.timezone {
                println!("  Timezone (TZ):  {tz}");
            }
            if let Some(err) = probe.error {
                println!("  Error:          {err}");
            }
        }
    }
    Ok(())
}
