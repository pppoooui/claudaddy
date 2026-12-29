use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::CoreResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationDirection {
    UserToEnglish,
    EnglishToTarget,
}

impl TranslationDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            TranslationDirection::UserToEnglish => "user_to_en",
            TranslationDirection::EnglishToTarget => "en_to_target",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CacheStats {
    pub translation_entries: u64,
    pub roundtrip_entries: u64,
    pub total_hits: u64,
    #[serde(default)]
    pub oldest_created_at: Option<i64>,
    #[serde(default)]
    pub last_hit_at: Option<i64>,
    #[serde(default)]
    pub lifetime_prompt_tokens: u64,
    #[serde(default)]
    pub lifetime_completion_tokens: u64,
    #[serde(default)]
    pub lifetime_total_tokens: u64,
    #[serde(default)]
    pub lifetime_saved_tokens: u64,
}

/// Strictly per-profile isolated SQLite cache.
///
/// Stores:
/// 1. `translation_cache`: hash-keyed translation memoization to eliminate duplicate API billing
///    and keep multi-turn prompt prefixes deterministic for Anthropic prompt caching.
/// 2. `assistant_roundtrip`: exact mapping from emitted translated assistant text back to
///    Claude's original English text so multi-turn follow-ups send clean original English back
///    to Claude with zero extra API calls.
#[derive(Clone)]
pub struct ProfileCache {
    profile_id: String,
    conn: Arc<Mutex<Connection>>,
}

impl std::fmt::Debug for ProfileCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileCache")
            .field("profile_id", &self.profile_id)
            .finish()
    }
}

impl ProfileCache {
    pub fn open(profile_id: impl Into<String>, db_path: &Path) -> CoreResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            if !db_path.exists() {
                let _ = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(db_path);
            }
            let _ = std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600));
        }
        let conn = Connection::open(db_path)?;
        let cache = Self::init_connection(conn, profile_id.into())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(db_path, std::fs::Permissions::from_mode(0o600));
            for suffix in ["-wal", "-shm"] {
                let side = std::path::PathBuf::from(format!("{}{suffix}", db_path.display()));
                if side.exists() {
                    let _ = std::fs::set_permissions(&side, std::fs::Permissions::from_mode(0o600));
                }
            }
        }
        Ok(cache)
    }

    pub fn open_in_memory(profile_id: impl Into<String>) -> CoreResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn, profile_id.into())
    }

    fn init_connection(conn: Connection, profile_id: String) -> CoreResult<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS translation_cache (
                cache_key TEXT PRIMARY KEY,
                direction TEXT NOT NULL,
                target_lang TEXT NOT NULL,
                provider_model TEXT NOT NULL,
                source_text TEXT NOT NULL,
                translated_text TEXT NOT NULL,
                hit_count INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS assistant_roundtrip (
                emitted_hash TEXT PRIMARY KEY,
                original_english TEXT NOT NULL,
                ambiguous INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS translation_usage_totals (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                prompt_tokens INTEGER NOT NULL DEFAULT 0,
                completion_tokens INTEGER NOT NULL DEFAULT 0,
                total_tokens INTEGER NOT NULL DEFAULT 0,
                saved_tokens INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO translation_usage_totals
                (id, prompt_tokens, completion_tokens, total_tokens, saved_tokens, updated_at)
            VALUES (1, 0, 0, 0, 0, 0);
            "#,
        )?;

        // Idempotent migration for pre-existing databases lacking the `ambiguous` column.
        let _ = conn.execute(
            "ALTER TABLE assistant_roundtrip ADD COLUMN ambiguous INTEGER NOT NULL DEFAULT 0",
            [],
        );

        Ok(Self {
            profile_id,
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn profile_id(&self) -> &str {
        &self.profile_id
    }

    pub fn compute_translation_key(
        &self,
        direction: TranslationDirection,
        target_lang: &str,
        provider_model: &str,
        source_text: &str,
    ) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.profile_id.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(direction.as_str().as_bytes());
        hasher.update(b"\x1f");
        hasher.update(target_lang.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(provider_model.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(source_text.as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Exact whitespace-preserving roundtrip hash key.
    pub fn compute_roundtrip_exact_key(&self, emitted_text: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.profile_id.as_bytes());
        hasher.update(b"\x1froundtrip-exact\x1f");
        hasher.update(emitted_text.as_bytes());
        hex::encode(hasher.finalize())
    }

    /// Trimmed fallback roundtrip hash key (tolerates trailing/leading newline differences
    /// when unambiguous across the profile).
    pub fn compute_roundtrip_key(&self, emitted_text: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.profile_id.as_bytes());
        hasher.update(b"\x1froundtrip\x1f");
        hasher.update(emitted_text.trim().as_bytes());
        hex::encode(hasher.finalize())
    }

    pub fn get_translation(
        &self,
        direction: TranslationDirection,
        target_lang: &str,
        provider_model: &str,
        source_text: &str,
    ) -> CoreResult<Option<String>> {
        let key = self.compute_translation_key(direction, target_lang, provider_model, source_text);
        let conn = self.conn.lock().expect("cache mutex poisoned");
        let found: Option<String> = conn
            .query_row(
                "SELECT translated_text FROM translation_cache WHERE cache_key = ?1",
                params![&key],
                |row| row.get(0),
            )
            .optional()?;

        if found.is_some() {
            let now = Utc::now().timestamp();
            let _ = conn.execute(
                "UPDATE translation_cache SET hit_count = hit_count + 1, last_used_at = ?2 WHERE cache_key = ?1",
                params![&key, now],
            );
        }

        Ok(found)
    }

    pub fn put_translation(
        &self,
        direction: TranslationDirection,
        target_lang: &str,
        provider_model: &str,
        source_text: &str,
        translated_text: &str,
    ) -> CoreResult<()> {
        let key = self.compute_translation_key(direction, target_lang, provider_model, source_text);
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().expect("cache mutex poisoned");
        conn.execute(
            r#"
            INSERT INTO translation_cache
                (cache_key, direction, target_lang, provider_model, source_text, translated_text, hit_count, created_at, last_used_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?7)
            ON CONFLICT(cache_key) DO UPDATE SET
                translated_text = excluded.translated_text,
                last_used_at = excluded.last_used_at
            "#,
            params![
                key,
                direction.as_str(),
                target_lang,
                provider_model,
                source_text,
                translated_text,
                now
            ],
        )?;
        Ok(())
    }

    /// Record exact emitted assistant block -> original English block for lossless multi-turn restore.
    ///
    /// If two distinct English originals map to the same emitted text, the mapping is marked
    /// `ambiguous = 1` instead of silently overwriting the prior original, so subsequent lookups
    /// skip automatic substitution rather than sending the wrong assistant history upstream.
    pub fn put_assistant_roundtrip(
        &self,
        emitted_text: &str,
        original_english: &str,
    ) -> CoreResult<()> {
        if emitted_text.trim().is_empty() || original_english.trim().is_empty() {
            return Ok(());
        }
        let exact_key = self.compute_roundtrip_exact_key(emitted_text);
        let trimmed_key = self.compute_roundtrip_key(emitted_text);
        let now = Utc::now().timestamp();
        let mut conn = self.conn.lock().expect("cache mutex poisoned");
        let tx = conn.transaction()?;

        Self::upsert_roundtrip_key(&tx, &exact_key, original_english, now)?;
        Self::upsert_roundtrip_key(&tx, &trimmed_key, original_english, now)?;
        tx.commit()?;
        Ok(())
    }

    fn upsert_roundtrip_key(
        conn: &Connection,
        key: &str,
        original_english: &str,
        now: i64,
    ) -> CoreResult<()> {
        conn.execute(
            r#"
            INSERT INTO assistant_roundtrip (emitted_hash, original_english, ambiguous, created_at, last_used_at)
            VALUES (?1, ?2, 0, ?3, ?3)
            ON CONFLICT(emitted_hash) DO UPDATE SET
                ambiguous = CASE
                    WHEN assistant_roundtrip.ambiguous = 1 THEN 1
                    WHEN assistant_roundtrip.original_english != excluded.original_english THEN 1
                    ELSE 0
                END,
                last_used_at = excluded.last_used_at
            "#,
            params![key, original_english, now],
        )?;
        Ok(())
    }

    /// Restore original English assistant text when Claude Code sends previous assistant turns back.
    ///
    /// Lookup prefers the exact whitespace-preserving key first; if absent, falls back to the
    /// trimmed key only when unambiguous. Returns `Ok(None)` when the key is marked ambiguous.
    pub fn get_assistant_roundtrip(&self, emitted_text: &str) -> CoreResult<Option<String>> {
        if emitted_text.trim().is_empty() {
            return Ok(None);
        }
        let exact_key = self.compute_roundtrip_exact_key(emitted_text);
        let trimmed_key = self.compute_roundtrip_key(emitted_text);
        let conn = self.conn.lock().expect("cache mutex poisoned");

        if let Some((original, ambiguous)) = Self::query_roundtrip_key(&conn, &exact_key)? {
            if ambiguous != 0 {
                return Ok(None);
            }
            let now = Utc::now().timestamp();
            let _ = conn.execute(
                "UPDATE assistant_roundtrip SET last_used_at = ?2 WHERE emitted_hash = ?1",
                params![&exact_key, now],
            );
            return Ok(Some(original));
        }

        if let Some((original, ambiguous)) = Self::query_roundtrip_key(&conn, &trimmed_key)? {
            if ambiguous != 0 {
                return Ok(None);
            }
            let now = Utc::now().timestamp();
            let _ = conn.execute(
                "UPDATE assistant_roundtrip SET last_used_at = ?2 WHERE emitted_hash = ?1",
                params![&trimmed_key, now],
            );
            return Ok(Some(original));
        }

        Ok(None)
    }

    fn query_roundtrip_key(conn: &Connection, key: &str) -> CoreResult<Option<(String, i64)>> {
        conn.query_row(
            "SELECT original_english, ambiguous FROM assistant_roundtrip WHERE emitted_hash = ?1",
            params![key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn record_token_usage(
        &self,
        prompt_tokens: u64,
        completion_tokens: u64,
        total_tokens: u64,
    ) -> CoreResult<()> {
        if prompt_tokens == 0 && completion_tokens == 0 && total_tokens == 0 {
            return Ok(());
        }
        let effective_total = if total_tokens > 0 {
            total_tokens
        } else {
            prompt_tokens.saturating_add(completion_tokens)
        };
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().expect("cache mutex poisoned");
        conn.execute(
            r#"
            UPDATE translation_usage_totals
            SET prompt_tokens = prompt_tokens + ?1,
                completion_tokens = completion_tokens + ?2,
                total_tokens = total_tokens + ?3,
                updated_at = ?4
            WHERE id = 1
            "#,
            params![
                prompt_tokens.min(i64::MAX as u64) as i64,
                completion_tokens.min(i64::MAX as u64) as i64,
                effective_total.min(i64::MAX as u64) as i64,
                now
            ],
        )?;
        Ok(())
    }

    pub fn record_cache_saved_tokens(&self, saved_tokens: u64) -> CoreResult<()> {
        if saved_tokens == 0 {
            return Ok(());
        }
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().expect("cache mutex poisoned");
        conn.execute(
            r#"
            UPDATE translation_usage_totals
            SET saved_tokens = saved_tokens + ?1,
                updated_at = ?2
            WHERE id = 1
            "#,
            params![saved_tokens.min(i64::MAX as u64) as i64, now],
        )?;
        Ok(())
    }

    pub fn clear_translations(&self) -> CoreResult<usize> {
        let mut conn = self.conn.lock().expect("cache mutex poisoned");
        conn.pragma_update(None, "secure_delete", true)?;
        let tx = conn.transaction()?;
        let rows = tx.execute("DELETE FROM translation_cache", [])?;
        let mappings = tx.execute("DELETE FROM assistant_roundtrip", [])?;
        tx.commit()?;
        let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        if busy != 0 {
            return Err(std::io::Error::other("缓存已删除，数据库忙，请稍后重试清理 WAL").into());
        }
        Ok(rows + mappings)
    }

    pub fn stats(&self) -> CoreResult<CacheStats> {
        let mut conn = self.conn.lock().expect("cache mutex poisoned");
        let tx = conn.transaction()?;
        let translation_entries: i64 =
            tx.query_row("SELECT COUNT(*) FROM translation_cache", [], |r| r.get(0))?;
        let roundtrip_entries: i64 =
            tx.query_row("SELECT COUNT(*) FROM assistant_roundtrip", [], |r| r.get(0))?;
        let total_hits: i64 = tx.query_row(
            "SELECT COALESCE(SUM(hit_count), 0) FROM translation_cache",
            [],
            |r| r.get(0),
        )?;
        let oldest_created_at: Option<i64> = tx
            .query_row("SELECT MIN(created_at) FROM translation_cache", [], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        let last_hit_at: Option<i64> = tx
            .query_row(
                "SELECT MAX(last_used_at) FROM translation_cache WHERE hit_count > 0",
                [],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let (lifetime_prompt_tokens, lifetime_completion_tokens, lifetime_total_tokens, lifetime_saved_tokens): (i64, i64, i64, i64) = tx
            .query_row(
                "SELECT prompt_tokens, completion_tokens, total_tokens, saved_tokens FROM translation_usage_totals WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .unwrap_or((0, 0, 0, 0));
        tx.commit()?;
        Ok(CacheStats {
            translation_entries: translation_entries.max(0) as u64,
            roundtrip_entries: roundtrip_entries.max(0) as u64,
            total_hits: total_hits.max(0) as u64,
            oldest_created_at,
            last_hit_at,
            lifetime_prompt_tokens: lifetime_prompt_tokens.max(0) as u64,
            lifetime_completion_tokens: lifetime_completion_tokens.max(0) as u64,
            lifetime_total_tokens: lifetime_total_tokens.max(0) as u64,
            lifetime_saved_tokens: lifetime_saved_tokens.max(0) as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn per_profile_caches_are_isolated() {
        let tmp = TempDir::new().unwrap();
        let cache_a = ProfileCache::open("profile-a", &tmp.path().join("a.sqlite")).unwrap();
        let cache_b = ProfileCache::open("profile-b", &tmp.path().join("b.sqlite")).unwrap();

        cache_a
            .put_translation(
                TranslationDirection::UserToEnglish,
                "zh-CN",
                "deepseek-chat",
                "你好",
                "Hello",
            )
            .unwrap();

        assert_eq!(
            cache_a
                .get_translation(
                    TranslationDirection::UserToEnglish,
                    "zh-CN",
                    "deepseek-chat",
                    "你好"
                )
                .unwrap()
                .as_deref(),
            Some("Hello")
        );
        assert_eq!(
            cache_b
                .get_translation(
                    TranslationDirection::UserToEnglish,
                    "zh-CN",
                    "deepseek-chat",
                    "你好"
                )
                .unwrap(),
            None
        );

        let stats = cache_a.stats().unwrap();
        assert_eq!(stats.translation_entries, 1);
        assert_eq!(stats.total_hits, 1);
    }

    #[test]
    fn assistant_roundtrip_restores_exact_english() {
        let cache = ProfileCache::open_in_memory("p1").unwrap();
        cache
            .put_assistant_roundtrip("我会先读取文件。", "I will read the file first.")
            .unwrap();
        assert_eq!(
            cache
                .get_assistant_roundtrip("我会先读取文件。\n")
                .unwrap()
                .as_deref(),
            Some("I will read the file first.")
        );
    }

    #[test]
    fn assistant_roundtrip_marks_collisions_ambiguous_and_preserves_whitespace() {
        let cache = ProfileCache::open_in_memory("p1").unwrap();

        // Two distinct originals producing the same displayed text -> ambiguous -> None
        cache.put_assistant_roundtrip("完成了。", "Done.").unwrap();
        assert_eq!(
            cache.get_assistant_roundtrip("完成了。").unwrap().as_deref(),
            Some("Done.")
        );
        cache
            .put_assistant_roundtrip("完成了。", "All finished.")
            .unwrap();
        assert_eq!(cache.get_assistant_roundtrip("完成了。").unwrap(), None);
        assert_eq!(cache.get_assistant_roundtrip("完成了。\n").unwrap(), None);

        // Distinct whitespace with distinct originals still resolves via exact match
        cache.put_assistant_roundtrip("好的", "Okay").unwrap();
        cache.put_assistant_roundtrip("  好的  ", "Sure thing").unwrap();
        assert_eq!(
            cache.get_assistant_roundtrip("好的").unwrap().as_deref(),
            Some("Okay")
        );
        assert_eq!(
            cache.get_assistant_roundtrip("  好的  ").unwrap().as_deref(),
            Some("Sure thing")
        );
        // Trimmed fallback for an unstored whitespace variant is ambiguous -> None
        assert_eq!(cache.get_assistant_roundtrip("好的\n").unwrap(), None);
    }
}

#[test]
fn clearing_translations_does_not_clear_other_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let a = ProfileCache::open("a", &dir.path().join("a.sqlite")).unwrap();
    let b = ProfileCache::open("b", &dir.path().join("b.sqlite")).unwrap();
    for db in [&a, &b] {
        db.put_translation(TranslationDirection::UserToEnglish, "en", "test", "输入", "input").unwrap();
    }
    assert_eq!(a.clear_translations().unwrap(), 1);
    assert_eq!(a.clear_translations().unwrap(), 0);
    assert_eq!(b.clear_translations().unwrap(), 1);
}

#[test]
fn clearing_cache_scrubs_roundtrips_preserves_usage_and_truncates_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.sqlite");
    let db = ProfileCache::open("test", &path).unwrap();
    db.record_token_usage(2, 3, 5).unwrap();
    db.record_cache_saved_tokens(7).unwrap();
    db.put_assistant_roundtrip("answer", "sensitive-roundtrip-text").unwrap();
    assert!(db.stats().unwrap().roundtrip_entries > 0);
    db.clear_translations().unwrap();
    assert_eq!(std::fs::metadata(dir.path().join("cache.sqlite-wal")).map(|m| m.len()).unwrap_or(0), 0);
    assert!(!std::fs::read(path).unwrap().windows(24).any(|w| w == b"sensitive-roundtrip-text"));
    assert_eq!(db.get_assistant_roundtrip("answer").unwrap(), None);
    let stats = db.stats().unwrap();
    assert_eq!(stats.roundtrip_entries, 0);
    assert_eq!((stats.lifetime_prompt_tokens, stats.lifetime_completion_tokens,
        stats.lifetime_total_tokens, stats.lifetime_saved_tokens), (2,3,5,7));
}
