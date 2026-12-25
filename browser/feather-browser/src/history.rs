//! D4 history leg (shell-owned, FR-D2, DATA-MODEL §5).
//!
//! The browser shell records finished loads (URL + title from the
//! engine public API only — ENGINE-BOUNDARY E3) into a shell-owned
//! JSON document at `<profile>/history/history.json`
//! (`schema: 1`, atomic tmp+rename; corrupt file → renamed `.bak`
//! + fresh start, mirroring DATA-MODEL §5 and the B7 engine storage
//! store). Private windows / no-profile launches write nothing.
//!
//! Format deviation note: DATA-MODEL §5 names SQLite (`rusqlite`
//! only — the JSONL alternative was removed there) for the history
//! store. This bounded leg deliberately ships the JSON document
//! instead of adding a rusqlite dependency: the store contract —
//! `url`, `title`, `visit_count`, `last_visit` (unix ms), `schema: 1`
//! field, atomic writes, corrupt→`.bak` recovery — is identical, the
//! rows stay in-memory `HistoryEntry` values, and a future SQLite
//! migration reads the same fields. No PASS is claimed for D4 by
//! this leg: shell E2E (persist across restart on the windowed
//! shell) is the record's test type and remains open.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One history row (DATA-MODEL §5): `url`, `title`, `visit_count`,
/// `last_visit` (unix ms).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: u64,
    pub last_visit_ms: u64,
}

/// Retained history rows (oldest evicted first). Bounds memory and
/// file size; mirrors the 1024-entry caps used elsewhere in the
/// shell/engine (see PR #44 console queue).
pub const MAX_HISTORY_ENTRIES: usize = 1024;
/// Oldest retained schema. Unknown future schemas refuse to load.
pub const HISTORY_SCHEMA: u64 = 1;

/// Shell-owned history store: at most one row per URL, newest
/// visit wins for title + recency.
#[derive(Debug, Default)]
pub struct HistoryStore {
    entries: BTreeMap<String, HistoryEntry>,
    schema: u64,
}

impl HistoryStore {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            schema: HISTORY_SCHEMA,
        }
    }

    /// Record one finished load. Empty/dangerous URLs are never
    /// recorded; a repeat visit bumps `visit_count` and refreshes
    /// the title + `last_visit`. Returns `false` when nothing was
    /// recorded (empty URL/title-only callers still record the URL
    /// with an empty title).
    pub fn record(&mut self, url: &str, title: Option<&str>, now_ms: u64) -> bool {
        let url = url.trim();
        if url.is_empty() || is_dangerous_url(url) {
            return false;
        }
        let title = title.unwrap_or("").trim().to_owned();
        match self.entries.get_mut(url) {
            Some(entry) => {
                entry.visit_count = entry.visit_count.saturating_add(1);
                entry.last_visit_ms = now_ms;
                if !title.is_empty() {
                    entry.title = title;
                }
            }
            None => {
                let _ = self.entries.insert(
                    url.to_owned(),
                    HistoryEntry {
                        url: url.to_owned(),
                        title,
                        visit_count: 1,
                        last_visit_ms: now_ms,
                    },
                );
            }
        }
        // Evict the least-recently visited rows past the cap.
        while self.entries.len() > MAX_HISTORY_ENTRIES {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, e)| (e.last_visit_ms, e.url.clone()))
                .map(|(url, _)| url.clone());
            match oldest {
                Some(url) => {
                    let _ = self.entries.remove(&url);
                }
                None => break,
            }
        }
        true
    }

    /// Entries newest-first (then URL ascending for stability).
    pub fn entries(&self) -> Vec<&HistoryEntry> {
        let mut entries: Vec<&HistoryEntry> = self.entries.values().collect();
        entries.sort_by(|a, b| {
            b.last_visit_ms
                .cmp(&a.last_visit_ms)
                .then_with(|| a.url.cmp(&b.url))
        });
        entries
    }

    /// Drop every row (PRIVACY §2 clear-history control).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Serialize to the on-disk JSON document (`schema: 1`).
    pub fn to_json(&self) -> serde_json::Value {
        let mut rows = serde_json::Map::new();
        for entry in self.entries.values() {
            let mut row = serde_json::Map::new();
            let _ = row.insert(
                "url".to_owned(),
                serde_json::Value::String(entry.url.clone()),
            );
            let _ = row.insert(
                "title".to_owned(),
                serde_json::Value::String(entry.title.clone()),
            );
            let _ = row.insert(
                "visit_count".to_owned(),
                serde_json::Value::from(entry.visit_count),
            );
            let _ = row.insert(
                "last_visit".to_owned(),
                serde_json::Value::from(entry.last_visit_ms),
            );
            let _ = rows.insert(entry.url.clone(), serde_json::Value::Object(row));
        }
        let mut root = serde_json::Map::new();
        let _ = root.insert("schema".to_owned(), serde_json::Value::from(self.schema));
        let _ = root.insert("entries".to_owned(), serde_json::Value::Object(rows));
        serde_json::Value::Object(root)
    }

    /// Parse the on-disk document; `None` on any malformed row,
    /// unknown schema, or non-object shape (caller renames `.bak`).
    pub fn from_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let obj = value.as_object()?;
        let schema = obj.get("schema")?.as_u64()?;
        if schema != HISTORY_SCHEMA {
            return None;
        }
        let mut entries = BTreeMap::new();
        if let Some(entries_obj) = obj.get("entries") {
            let entries_obj = entries_obj.as_object()?;
            for (url, row_value) in entries_obj {
                let row = row_value.as_object()?;
                let row_url = row.get("url")?.as_str()?;
                if row_url != url || row_url.trim().is_empty() || is_dangerous_url(row_url) {
                    return None;
                }
                let title = row.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let visit_count = row.get("visit_count").and_then(|v| v.as_u64())?;
                let last_visit = row.get("last_visit").and_then(|v| v.as_u64())?;
                let _ = entries.insert(
                    url.clone(),
                    HistoryEntry {
                        url: row_url.to_owned(),
                        title: title.to_owned(),
                        visit_count,
                        last_visit_ms: last_visit,
                    },
                );
            }
        }
        Some(Self { entries, schema })
    }

    /// Load `<profile>/history/history.json`; missing ⇒ empty,
    /// corrupt/unknown-schema ⇒ renamed `.bak` + empty (never a
    /// panic, DATA-MODEL §5).
    pub fn load(profile: &Path) -> Self {
        let path = history_file_path(profile);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::new();
        };
        match Self::from_json(&text) {
            Some(store) => store,
            None => {
                let bak = path.with_extension("json.bak");
                let _ = std::fs::rename(&path, &bak);
                eprintln!("feather-browser: corrupt history renamed to .bak; starting fresh");
                Self::new()
            }
        }
    }

    /// Persist atomically (tmp + rename). Failures are reported to
    /// stderr only; they never surface into the page (FR-B1).
    pub fn save(&self, profile: &Path) -> Result<(), std::io::Error> {
        let path = history_file_path(profile);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string(&self.to_json())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }
}

/// `<profile>/history/history.json` (DATA-MODEL §5: history lives
/// in the profile dir; shell-owned, never engine-written).
pub fn history_file_path(profile: &Path) -> PathBuf {
    profile.join("history").join("history.json")
}

/// Dangerous-URL screen for recording (FR-F3): `javascript:` /
/// `vbscript:` / `data:` loads are shell navigation, never history.
fn is_dangerous_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("javascript:") || lower.starts_with("vbscript:") || lower.starts_with("data:")
}

/// Wall-clock unix ms for `last_visit` (shell-side only).
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Print the store as tab-separated rows for `--history`
/// (`last_visit_ms<TAB>visit_count<TAB>title<TAB>url`), newest first.
pub fn print_history(store: &HistoryStore) {
    for entry in store.entries() {
        println!(
            "{}\t{}\t{}\t{}",
            entry.last_visit_ms, entry.visit_count, entry.title, entry.url
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_dedups_and_bumps_visit_count() {
        let mut store = HistoryStore::new();
        assert!(store.record("https://example.org/", Some("Example"), 1000));
        assert!(store.record("https://example.org/", Some("Example 2"), 2000));
        assert_eq!(store.len(), 1);
        let entry = store.entries()[0];
        assert_eq!(entry.visit_count, 2);
        assert_eq!(entry.title, "Example 2");
        assert_eq!(entry.last_visit_ms, 2000);
    }

    #[test]
    fn record_skips_empty_and_dangerous_urls() {
        let mut store = HistoryStore::new();
        assert!(!store.record("", Some("x"), 1));
        assert!(!store.record("javascript:alert(1)", None, 1));
        assert!(!store.record("vbscript:msgbox(1)", None, 1));
        assert!(!store.record("data:text/html,hi", None, 1));
        assert!(store.is_empty());
    }

    #[test]
    fn round_trips_through_json() {
        let mut store = HistoryStore::new();
        assert!(store.record("https://example.org/a", Some("A"), 100));
        assert!(store.record("https://example.org/b", None, 200));
        let text = serde_json::to_string(&store.to_json()).expect("serialize");
        let loaded = HistoryStore::from_json(&text).expect("parse");
        assert_eq!(loaded.len(), 2);
        // Newest first.
        assert_eq!(loaded.entries()[0].url, "https://example.org/b");
        assert_eq!(loaded.entries()[1].title, "A");
    }

    #[test]
    fn malformed_and_unknown_schema_refuse_to_load() {
        assert!(HistoryStore::from_json("not json").is_none());
        assert!(HistoryStore::from_json(r#"{"schema":99,"entries":{}}"#).is_none());
        assert!(HistoryStore::from_json(
            r#"{"schema":1,"entries":{"https://e/":{"url":"https://other/","visit_count":1,"last_visit":1}}}"#
        )
        .is_none());
        assert!(HistoryStore::from_json(
            r#"{"schema":1,"entries":{"javascript:x":{"url":"javascript:x","visit_count":1,"last_visit":1}}}"#
        )
        .is_none());
    }

    #[test]
    fn evicts_least_recent_past_cap() {
        let mut store = HistoryStore::new();
        for i in 0..(MAX_HISTORY_ENTRIES + 2) {
            let url = format!("https://example.org/{i}");
            assert!(store.record(&url, None, i as u64));
        }
        assert_eq!(store.len(), MAX_HISTORY_ENTRIES);
        // Oldest rows evicted; newest retained.
        assert!(!store
            .entries()
            .iter()
            .any(|e| e.url == "https://example.org/0"));
    }

    #[test]
    fn clear_drops_all_rows() {
        let mut store = HistoryStore::new();
        assert!(store.record("https://example.org/", None, 1));
        store.clear();
        assert!(store.is_empty());
    }

    #[test]
    fn load_missing_is_empty_and_corrupt_backs_up() {
        let dir = std::env::temp_dir().join(format!(
            "feather-d4-history-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let profile = dir.join("profile");
        // Missing file → empty store, nothing created.
        let store = HistoryStore::load(&profile);
        assert!(store.is_empty());

        // Corrupt file → .bak + empty store.
        let path = history_file_path(&profile);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(&path, "{corrupt").expect("write corrupt");
        let store = HistoryStore::load(&profile);
        assert!(store.is_empty());
        assert!(path.with_extension("json.bak").exists());

        // Round-trip through save/load with atomic tmp+rename.
        let mut store = HistoryStore::new();
        assert!(store.record("https://example.org/", Some("Example"), 42));
        store.save(&profile).expect("save");
        let loaded = HistoryStore::load(&profile);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.entries()[0].title, "Example");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
