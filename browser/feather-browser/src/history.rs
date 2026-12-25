//! D4 (FR-D2): shell-owned history + bookmarks stores.
//!
//! DATA-MODEL §5: history/bookmarks are shell-owned, persisted
//! across restarts; bookmarks are a JSON tree (`bookmarks.json`),
//! history lands as JSON here (`history.json`, schema 1) with
//! atomic writes — matching the engine B7 local-storage pattern
//! (`<data_dir>/storage/local.json`, tmp + rename, corrupt → `.bak`).
//! The SQLite history backend named in FR-D2 is a later leg; this
//! leg ships the bounded JSON store + shell wiring only.
//!
//! No profile dir (`--profile` unset) ⇒ in-memory only; nothing is
//! written. Loads never panic: missing/corrupt files start fresh
//! (corrupt files are renamed `.bak`, per DATA-MODEL §5).

use std::path::{Path, PathBuf};

/// One recorded page visit (newest first in the store).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
}

/// One bookmark (insertion order preserved; deduped by URL).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

/// Shell history store: most-recent-first, deduped by URL on revisit
/// (a revisit moves the entry to the front with its latest title).
/// Capped so an unbounded session cannot grow the file without limit.
#[derive(Debug, Clone, Default)]
pub struct HistoryStore {
    entries: Vec<HistoryEntry>,
}

const MAX_HISTORY_ENTRIES: usize = 1000;

impl HistoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load `<dir>/history.json`; missing/corrupt ⇒ empty
    /// (corrupt ⇒ renamed `.bak`).
    pub fn load(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self::new();
        };
        let path = history_path(dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::new();
        };
        match parse_history(&text) {
            Some(entries) => Self { entries },
            None => {
                let _ = std::fs::rename(&path, path.with_extension("json.bak"));
                Self::new()
            }
        }
    }

    /// Record a visit to `url` with page `title`. Empty URL is a
    /// no-op (about:blank new-tab stub never pollutes history).
    pub fn record(&mut self, url: &str, title: &str) {
        if url.is_empty() {
            return;
        }
        self.entries.retain(|e| e.url != url);
        self.entries.insert(
            0,
            HistoryEntry {
                url: url.to_owned(),
                title: title.to_owned(),
            },
        );
        self.entries.truncate(MAX_HISTORY_ENTRIES);
    }

    /// Entries newest-first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Persist atomically (tmp + rename). No dir ⇒ no-op.
    pub fn save(&self, dir: Option<&Path>) {
        let Some(dir) = dir else { return };
        write_json(&history_path(dir), &history_to_json(&self.entries));
    }
}

/// Shell bookmark store: insertion-ordered, deduped by URL
/// (re-adding a URL updates its title in place).
#[derive(Debug, Clone, Default)]
pub struct BookmarkStore {
    bookmarks: Vec<Bookmark>,
}

impl BookmarkStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Load `<dir>/bookmarks.json`; missing/corrupt ⇒ empty
    /// (corrupt ⇒ renamed `.bak`).
    pub fn load(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self::new();
        };
        let path = bookmarks_path(dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::new();
        };
        match parse_bookmarks(&text) {
            Some(bookmarks) => Self { bookmarks },
            None => {
                let _ = std::fs::rename(&path, path.with_extension("json.bak"));
                Self::new()
            }
        }
    }

    /// Add (or title-update) a bookmark. Returns `true` if newly added.
    pub fn add(&mut self, url: &str, title: &str) -> bool {
        if let Some(existing) = self.bookmarks.iter_mut().find(|b| b.url == url) {
            existing.title = title.to_owned();
            return false;
        }
        self.bookmarks.push(Bookmark {
            url: url.to_owned(),
            title: title.to_owned(),
        });
        true
    }

    /// Remove by URL. Returns `true` if something was removed.
    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.bookmarks.len();
        self.bookmarks.retain(|b| b.url != url);
        self.bookmarks.len() != before
    }

    pub fn contains(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.bookmarks
    }

    pub fn len(&self) -> usize {
        self.bookmarks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bookmarks.is_empty()
    }

    /// Persist atomically (tmp + rename). No dir ⇒ no-op.
    pub fn save(&self, dir: Option<&Path>) {
        let Some(dir) = dir else { return };
        write_json(&bookmarks_path(dir), &bookmarks_to_json(&self.bookmarks));
    }
}

fn history_path(dir: &Path) -> PathBuf {
    dir.join("history.json")
}

fn bookmarks_path(dir: &Path) -> PathBuf {
    dir.join("bookmarks.json")
}

fn write_json(path: &Path, value: &serde_json::Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(text) = serde_json::to_string(value) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_err() {
        return;
    }
    let _ = std::fs::rename(&tmp, path);
}

fn entry_obj(url: &str, title: &str) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    let _ = obj.insert("url".to_owned(), serde_json::Value::String(url.to_owned()));
    let _ = obj.insert(
        "title".to_owned(),
        serde_json::Value::String(title.to_owned()),
    );
    serde_json::Value::Object(obj)
}

fn history_to_json(entries: &[HistoryEntry]) -> serde_json::Value {
    let mut root = serde_json::Map::new();
    let _ = root.insert("schema".to_owned(), serde_json::Value::from(1u32));
    let items: Vec<serde_json::Value> = entries
        .iter()
        .map(|e| entry_obj(&e.url, &e.title))
        .collect();
    let _ = root.insert("entries".to_owned(), serde_json::Value::Array(items));
    serde_json::Value::Object(root)
}

fn bookmarks_to_json(bookmarks: &[Bookmark]) -> serde_json::Value {
    let mut root = serde_json::Map::new();
    let _ = root.insert("schema".to_owned(), serde_json::Value::from(1u32));
    let items: Vec<serde_json::Value> = bookmarks
        .iter()
        .map(|b| entry_obj(&b.url, &b.title))
        .collect();
    let _ = root.insert("bookmarks".to_owned(), serde_json::Value::Array(items));
    serde_json::Value::Object(root)
}

fn parse_entries(text: &str, key: &str) -> Option<Vec<(String, String)>> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let schema = obj.get("schema")?.as_u64()?;
    if schema != 1 {
        return None;
    }
    let arr = obj.get(key)?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let item_obj = item.as_object()?;
        let url = item_obj.get("url")?.as_str()?;
        let title = item_obj.get("title").and_then(|t| t.as_str()).unwrap_or("");
        out.push((url.to_owned(), title.to_owned()));
    }
    Some(out)
}

fn parse_history(text: &str) -> Option<Vec<HistoryEntry>> {
    parse_entries(text, "entries").map(|items| {
        items
            .into_iter()
            .map(|(url, title)| HistoryEntry { url, title })
            .collect()
    })
}

fn parse_bookmarks(text: &str) -> Option<Vec<Bookmark>> {
    parse_entries(text, "bookmarks").map(|items| {
        items
            .into_iter()
            .map(|(url, title)| Bookmark { url, title })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "feather-d4-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn history_records_newest_first_and_dedupes_revisit() {
        let mut store = HistoryStore::new();
        store.record("https://a.example/", "A");
        store.record("https://b.example/", "B");
        store.record("https://a.example/", "A2");
        assert_eq!(store.len(), 2);
        assert_eq!(store.entries()[0].url, "https://a.example/");
        assert_eq!(store.entries()[0].title, "A2");
        assert_eq!(store.entries()[1].url, "https://b.example/");
    }

    #[test]
    fn history_ignores_empty_url() {
        let mut store = HistoryStore::new();
        store.record("", "nope");
        assert!(store.is_empty());
    }

    #[test]
    fn history_persists_across_restart() {
        let dir = temp_dir("hist-persist");
        let mut store = HistoryStore::new();
        store.record("https://example.org/", "Example");
        store.save(Some(&dir));

        let loaded = HistoryStore::load(Some(&dir));
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.entries()[0].url, "https://example.org/");
        assert_eq!(loaded.entries()[0].title, "Example");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_corrupt_file_starts_fresh_with_bak() {
        let dir = temp_dir("hist-corrupt");
        let path = history_path(&dir);
        std::fs::write(&path, "not json").expect("write corrupt");
        let loaded = HistoryStore::load(Some(&dir));
        assert!(loaded.is_empty());
        assert!(path.with_extension("json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmarks_add_update_remove_and_persist() {
        let dir = temp_dir("bm");
        let mut store = BookmarkStore::new();
        assert!(store.add("https://example.org/", "Example"));
        // Re-add updates title in place, does not duplicate.
        assert!(!store.add("https://example.org/", "Example Domain"));
        assert_eq!(store.len(), 1);
        assert_eq!(store.bookmarks()[0].title, "Example Domain");
        assert!(store.contains("https://example.org/"));
        store.save(Some(&dir));

        let mut loaded = BookmarkStore::load(Some(&dir));
        assert_eq!(loaded.len(), 1);
        assert!(loaded.remove("https://example.org/"));
        assert!(!loaded.remove("https://example.org/"));
        assert!(loaded.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_dir_is_in_memory_only() {
        let mut history = HistoryStore::new();
        history.record("https://example.org/", "Example");
        history.save(None); // no-op, must not panic
        let mut bookmarks = BookmarkStore::new();
        assert!(bookmarks.add("https://example.org/", "Example"));
        bookmarks.save(None);
        assert_eq!(HistoryStore::load(None).len(), 0);
        assert_eq!(BookmarkStore::load(None).len(), 0);
    }
}
