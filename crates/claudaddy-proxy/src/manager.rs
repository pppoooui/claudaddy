use std::collections::HashMap;
use std::sync::Arc;

use claudaddy_core::{ProfileCache, ProfileStore, TranslationMode};

use crate::error::ProxyResult;
use crate::server::{RunningProxy, start_profile_proxy, start_profile_proxy_with_translator};
use crate::translator::Translator;

/// Multi-profile proxy supervisor managing multiple simultaneously running,
/// fully isolated profile proxies (each with its own port, SQLite cache, static proxy, and live mode).
pub struct ProxyManager {
    store: ProfileStore,
    running: HashMap<String, RunningProxy>,
}

impl ProxyManager {
    pub fn new(store: ProfileStore) -> Self {
        Self {
            store,
            running: HashMap::new(),
        }
    }

    pub async fn start_profile(&mut self, profile_id: &str) -> ProxyResult<String> {
        if let Some(existing) = self.running.get(profile_id) {
            return Ok(existing.base_url());
        }
        let profile = self.store.load_profile(profile_id)?;
        let cache = ProfileCache::open(
            &profile.id,
            &self.store.paths().profile_cache_path(&profile.id),
        )?;
        let running = start_profile_proxy(profile, cache, Some(self.store.clone())).await?;
        let url = running.base_url();
        self.running.insert(profile_id.to_string(), running);
        Ok(url)
    }

    pub async fn start_profile_with_translator(
        &mut self,
        profile_id: &str,
        translator: Arc<dyn Translator>,
    ) -> ProxyResult<String> {
        if let Some(existing) = self.running.get(profile_id) {
            return Ok(existing.base_url());
        }
        let profile = self.store.load_profile(profile_id)?;
        let cache = ProfileCache::open(
            &profile.id,
            &self.store.paths().profile_cache_path(&profile.id),
        )?;
        let running = start_profile_proxy_with_translator(
            profile,
            cache,
            translator,
            Some(self.store.clone()),
        )
        .await?;
        let url = running.base_url();
        self.running.insert(profile_id.to_string(), running);
        Ok(url)
    }

    pub async fn set_mode(&self, profile_id: &str, mode: TranslationMode) -> ProxyResult<()> {
        if let Some(proxy) = self.running.get(profile_id) {
            proxy.set_mode(mode).await;
            Ok(())
        } else {
            let mut profile = self.store.load_profile(profile_id)?;
            profile.translation.mode = mode;
            self.store.save_profile(&mut profile)?;
            Ok(())
        }
    }

    pub fn running_urls(&self) -> HashMap<String, String> {
        self.running
            .iter()
            .map(|(k, v)| (k.clone(), v.base_url()))
            .collect()
    }

    pub async fn stop_profile(&mut self, profile_id: &str) {
        if let Some(proxy) = self.running.remove(profile_id) {
            proxy.shutdown().await;
        }
    }

    pub async fn stop_all(&mut self) {
        let drained: Vec<RunningProxy> = self.running.drain().map(|(_, v)| v).collect();
        for proxy in drained {
            proxy.shutdown().await;
        }
    }
}
