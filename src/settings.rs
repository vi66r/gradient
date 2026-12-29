//! App-wide preferences in `settings.json`, chosen in Settings (and the
//! Gradient menu). A missing or unreadable file means the defaults; the next
//! change replaces it.
use crate::model::SearchEngine;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// An engine this build doesn't know (a newer version's) reads as the
    /// default instead of discarding the file's other settings.
    #[serde(default, deserialize_with = "lenient")]
    pub search: SearchEngine,
    /// Ask the search engine for suggestions while typing in the address
    /// field (never in the Private Space). On unless turned off (Rafi).
    #[serde(default = "on")]
    pub suggest_searches: bool,
    /// The sidebar shows tabs as square icons only.
    #[serde(default)]
    pub compact_sidebar: bool,
    /// The address bar stays in sight beside the compact sidebar too.
    #[serde(default)]
    pub keep_address_bar: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search: SearchEngine::default(),
            suggest_searches: true,
            compact_sidebar: false,
            keep_address_bar: false,
        }
    }
}

fn on() -> bool {
    true
}

fn lenient<'de, D: serde::Deserializer<'de>>(value: D) -> Result<SearchEngine, D::Error> {
    let value = serde_json::Value::deserialize(value)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

impl Settings {
    pub fn load(dir: &Path) -> Self {
        fs::read(path(dir))
            .ok()
            .filter(|bytes| bytes.len() <= 64 * 1024)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.as_file().sync_all()?;
        file.persist(path(dir))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_engine_persists_and_unknown_ones_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Settings::load(dir.path()).search, SearchEngine::DuckDuckGo);
        assert!(Settings::load(dir.path()).suggest_searches);
        let settings = Settings {
            search: SearchEngine::Kagi,
            suggest_searches: false,
            compact_sidebar: true,
            keep_address_bar: true,
        };
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        fs::write(path(dir.path()), br#"{"search": "altavista"}"#).unwrap();
        assert_eq!(Settings::load(dir.path()).search, SearchEngine::DuckDuckGo);
        assert!(
            Settings::load(dir.path()).suggest_searches,
            "older files say nothing"
        );
        assert!(!Settings::load(dir.path()).compact_sidebar);
        assert!(!Settings::load(dir.path()).keep_address_bar);
        fs::write(path(dir.path()), b"not json").unwrap();
        assert_eq!(Settings::load(dir.path()), Settings::default());
    }
}
