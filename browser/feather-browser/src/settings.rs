//! D7 (Settings, profiles, themes): shell-owned settings store.
//!
//! DATA-MODEL §5 names Settings a shell-owned store (format TOML:
//! zoom, JS on/off, UA, themes, privacy toggles). This leg ships the
//! bounded JSON form (`<profile>/settings.json`, schema 1) with
//! atomic writes — matching the engine B7 local-storage pattern
//! (`<data_dir>/storage/local.json`, tmp + rename, corrupt → `.bak`)
//! and the D4 shell history/bookmarks pattern. The TOML file format
//! named in DATA-MODEL §5 is a later leg; JSON keeps this leg
//! dependency-light (no new crates).
//!
//! The profile dir is the existing `--profile=DIR` option: it already
//! wires the engine `data_dir` (B7), so settings live beside the
//! persisted localStorage, cookies and cache. No profile dir ⇒
//! defaults only; nothing is written. Loads never panic:
//! missing/corrupt files start from defaults (corrupt files are
//! renamed `.bak`, per DATA-MODEL §5).
//!
//! Values are shell-owned preferences applied through the
//! `feather-webview` public API only (ENGINE-BOUNDARY E3): zoom
//! (FR-D5, 25–500%), text scale + min-font floor (G3, ACCESSIBILITY
//! §2), color scheme/theme (A13), JavaScript on/off, HTTPS-only
//! (F4), reduced motion (X5), locale (G5) and custom user-agent.
//! CLI flags always win over stored values (explicit invocation
//! beats persisted preference, mirroring `--zoom`-style flags).

use std::path::{Path, PathBuf};

/// Shell settings persisted under the profile dir (D7).
///
/// `theme` is the stored color scheme (`light` default / `dark`,
/// A13). Unknown stored values resolve to light on load (same rule
/// as `ColorScheme::from_host_value`), never an error.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Page zoom factor (FR-D5): clamped 0.25–5.0 on apply.
    pub zoom: f32,
    /// Text scaling factor (G3): clamped 1.0–2.0 on apply.
    pub text_scale: f32,
    /// Minimum font-size floor in px (G3): 0 = off (default 12).
    pub min_font_size: f32,
    /// Theme / preferred color scheme (A13): `"light"` or `"dark"`.
    pub theme: String,
    /// Whether JavaScript runs (default on).
    pub javascript_enabled: bool,
    /// HTTPS-only mode (F4): upgrade http loads, block http
    /// subresources (default off).
    pub https_only: bool,
    /// Honor `prefers-reduced-motion` (X5, default off).
    pub reduced_motion: bool,
    /// UI locale tag (G5): `"en"` default, e.g. `"de"`, `"es"`.
    pub locale: String,
    /// Custom user-agent override; `None` = engine default.
    pub user_agent: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            text_scale: 1.0,
            min_font_size: 12.0,
            theme: "light".to_owned(),
            javascript_enabled: true,
            https_only: false,
            reduced_motion: false,
            locale: "en".to_owned(),
            user_agent: None,
        }
    }
}

impl Settings {
    /// Load `<dir>/settings.json`; missing/corrupt ⇒ defaults
    /// (corrupt ⇒ renamed `.bak`). No dir ⇒ defaults.
    pub fn load(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self::default();
        };
        let path = settings_path(dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match parse_settings(&text) {
            Some(settings) => settings,
            None => {
                let _ = std::fs::rename(&path, path.with_extension("json.bak"));
                Self::default()
            }
        }
    }

    /// Persist atomically (tmp + rename). No dir ⇒ no-op.
    pub fn save(&self, dir: Option<&Path>) {
        let Some(dir) = dir else { return };
        write_json(&settings_path(dir), &settings_to_json(self));
    }
}

fn settings_path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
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

fn settings_to_json(settings: &Settings) -> serde_json::Value {
    let mut root = serde_json::Map::new();
    let _ = root.insert("schema".to_owned(), serde_json::Value::from(1u32));
    let _ = root.insert(
        "zoom".to_owned(),
        serde_json::Number::from_f64(f64::from(settings.zoom))
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
    );
    let _ = root.insert(
        "text_scale".to_owned(),
        serde_json::Number::from_f64(f64::from(settings.text_scale))
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
    );
    let _ = root.insert(
        "min_font_size".to_owned(),
        serde_json::Number::from_f64(f64::from(settings.min_font_size))
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
    );
    let _ = root.insert(
        "theme".to_owned(),
        serde_json::Value::String(settings.theme.clone()),
    );
    let _ = root.insert(
        "javascript_enabled".to_owned(),
        serde_json::Value::Bool(settings.javascript_enabled),
    );
    let _ = root.insert(
        "https_only".to_owned(),
        serde_json::Value::Bool(settings.https_only),
    );
    let _ = root.insert(
        "reduced_motion".to_owned(),
        serde_json::Value::Bool(settings.reduced_motion),
    );
    let _ = root.insert(
        "locale".to_owned(),
        serde_json::Value::String(settings.locale.clone()),
    );
    let user_agent = match &settings.user_agent {
        Some(ua) => serde_json::Value::String(ua.clone()),
        None => serde_json::Value::Null,
    };
    let _ = root.insert("user_agent".to_owned(), user_agent);
    serde_json::Value::Object(root)
}

/// Parse a settings document. Unknown keys are ignored (forward
/// compatibility); wrong-typed known keys reject the document
/// (corrupt ⇒ defaults + `.bak`, never a panic, never a print of
/// the file contents). Wrong schema ⇒ `None`. Finite numbers only:
/// a non-finite stored value rejects the document.
fn parse_settings(text: &str) -> Option<Settings> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    if obj.get("schema")?.as_u64()? != 1 {
        return None;
    }
    let mut settings = Settings::default();
    if let Some(v) = obj.get("zoom") {
        settings.zoom = number_as_f32(v)?;
    }
    if let Some(v) = obj.get("text_scale") {
        settings.text_scale = number_as_f32(v)?;
    }
    if let Some(v) = obj.get("min_font_size") {
        settings.min_font_size = number_as_f32(v)?;
    }
    if let Some(v) = obj.get("theme") {
        settings.theme = feather_webview::ColorScheme::from_host_value(v.as_str()?)
            .as_str()
            .to_owned();
    }
    if let Some(v) = obj.get("javascript_enabled") {
        settings.javascript_enabled = v.as_bool()?;
    }
    if let Some(v) = obj.get("https_only") {
        settings.https_only = v.as_bool()?;
    }
    if let Some(v) = obj.get("reduced_motion") {
        settings.reduced_motion = v.as_bool()?;
    }
    if let Some(v) = obj.get("locale") {
        if !v.as_str()?.is_empty() {
            settings.locale = v.as_str()?.to_owned();
        }
    }
    if let Some(v) = obj.get("user_agent") {
        settings.user_agent = if v.is_null() {
            None
        } else {
            Some(v.as_str()?.to_owned())
        };
    }
    Some(settings)
}

fn number_as_f32(value: &serde_json::Value) -> Option<f32> {
    let n = value.as_f64()?;
    if n.is_finite() && n >= f64::from(f32::MIN) && n <= f64::from(f32::MAX) {
        Some(n as f32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "feather-d7-{tag}-{}-{}",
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
    fn defaults_when_no_profile_or_missing_file() {
        assert_eq!(Settings::load(None), Settings::default());
        let dir = temp_dir("missing");
        assert_eq!(Settings::load(Some(&dir)), Settings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trips_through_profile_dir() {
        let dir = temp_dir("roundtrip");
        let mut settings = Settings {
            zoom: 1.5,
            text_scale: 1.25,
            min_font_size: 14.0,
            theme: "dark".to_owned(),
            javascript_enabled: false,
            https_only: true,
            reduced_motion: true,
            locale: "de".to_owned(),
            user_agent: Some("FeatherTest/1.0".to_owned()),
        };
        settings.save(Some(&dir));
        assert_eq!(Settings::load(Some(&dir)), settings);
        // Atomic write leaves no tmp behind.
        assert!(!dir.join("settings.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_starts_from_defaults_and_backs_up() {
        let dir = temp_dir("corrupt");
        std::fs::write(dir.join("settings.json"), "not json").expect("write corrupt");
        assert_eq!(Settings::load(Some(&dir)), Settings::default());
        assert!(dir.join("settings.json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_theme_resolves_to_light_and_unknown_keys_ignored() {
        let dir = temp_dir("unknown");
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema":1,"theme":"sepia","future_key":true,"zoom":2.0}"#,
        )
        .expect("write");
        let loaded = Settings::load(Some(&dir));
        assert_eq!(loaded.theme, "light");
        assert_eq!(loaded.zoom, 2.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_schema_and_wrong_types_reject_to_defaults() {
        let dir = temp_dir("schema");
        std::fs::write(dir.join("settings.json"), r#"{"schema":2,"zoom":2.0}"#).expect("write");
        assert_eq!(Settings::load(Some(&dir)), Settings::default());
        std::fs::write(dir.join("settings.json"), r#"{"schema":1,"zoom":"fast"}"#).expect("write");
        assert_eq!(Settings::load(Some(&dir)), Settings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
