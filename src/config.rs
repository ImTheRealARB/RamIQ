//! Settings, kept in `%LOCALAPPDATA%\ramiq\config.json`.
//!
//! Every field added after the first release has a `serde` default, so settings files written by
//! an older RamIQ keep loading. Unknown fields (from a newer or older version) are ignored.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Auto-Pilot on or off as a whole.
    pub watchdog_enabled: bool,
    /// Auto-Pilot steps in when less than this many GB are available.
    pub min_free_gb: f32,
    /// Seconds between two checks.
    pub interval_sec: u64,
    /// Seconds to wait after a clean before the next one.
    pub cooldown_sec: u64,
    /// When stepping in: merge identical pages and empty the least useful cache (needs admin).
    pub purge_standby: bool,
    /// When stepping in: trim only these apps ("Discord, Spotify").
    pub trim_targets_csv: String,
    /// The close button keeps RamIQ in the tray instead of quitting.
    pub minimize_to_tray_on_close: bool,
    /// "dark" or "light" ("paper" in old files).
    #[serde(default = "default_theme")]
    pub theme: String,

    /// When stepping in: trim every background app. Off by default since v0.4, because trimmed
    /// apps read their memory straight back in (see `trim.rs`).
    #[serde(default)]
    pub auto_shrink_background: bool,
    /// Empty the cache when it is at least `standby_guard_mb` while truly free memory is under
    /// `standby_min_free_mb` (needs admin).
    #[serde(default)]
    pub standby_guard_enabled: bool,
    #[serde(default = "default_standby_guard_mb")]
    pub standby_guard_mb: u32,
    #[serde(default = "default_standby_min_free_mb")]
    pub standby_min_free_mb: u32,
    /// Apps kept in Windows Efficiency mode while they are in the background.
    #[serde(default)]
    pub auto_eco_apps_csv: String,
    /// Show a Windows notification when memory runs low.
    #[serde(default)]
    pub notify_low_memory: bool,
    /// The window as it was last closed.
    #[serde(default)]
    pub window: Option<WindowSize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

fn default_theme() -> String {
    "dark".to_string()
}

fn default_standby_guard_mb() -> u32 {
    2048
}

fn default_standby_min_free_mb() -> u32 {
    1024
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            watchdog_enabled: true,
            min_free_gb: 2.5,
            interval_sec: 30,
            cooldown_sec: 120,
            purge_standby: true,
            trim_targets_csv: String::new(),
            minimize_to_tray_on_close: true,
            theme: default_theme(),
            auto_shrink_background: false,
            standby_guard_enabled: false,
            standby_guard_mb: default_standby_guard_mb(),
            standby_min_free_mb: default_standby_min_free_mb(),
            auto_eco_apps_csv: String::new(),
            notify_low_memory: false,
            window: None,
        }
    }
}

impl AppConfig {
    pub fn parsed_targets(&self) -> Vec<String> {
        parse_list(&self.trim_targets_csv)
    }

    pub fn parsed_eco_targets(&self) -> Vec<String> {
        parse_list(&self.auto_eco_apps_csv)
    }

    /// Whether Auto-Pilot has anything it could do when memory runs short. It can be switched on
    /// and still be powerless: without admin rights only trimming apps is possible.
    pub fn can_step_in(&self, is_admin: bool) -> bool {
        self.auto_shrink_background
            || !self.parsed_targets().is_empty()
            || (is_admin && (self.purge_standby || self.standby_guard_enabled))
    }
}

/// Splits "Discord, Spotify" into names.
pub fn parse_list(csv: &str) -> Vec<String> {
    csv.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

fn config_path() -> Result<PathBuf, String> {
    Ok(store::data_dir()?.join("config.json"))
}

/// Loads the settings. The second value is a warning for the user when they could not be read:
/// starting with default settings must never happen silently.
pub fn load_config() -> (AppConfig, Option<String>) {
    match config_path() {
        Ok(path) => load_from(&path),
        Err(e) => (AppConfig::default(), Some(format!("Settings cannot be saved. {e}"))),
    }
}

fn load_from(path: &Path) -> (AppConfig, Option<String>) {
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        // First start: defaults are correct and there is nothing to report.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (AppConfig::default(), None),
        Err(e) => {
            return (AppConfig::default(), Some(format!("Your settings could not be read, so RamIQ uses its defaults. {e}")))
        }
    };
    match serde_json::from_str(raw.trim_start_matches('\u{feff}')) {
        Ok(cfg) => (cfg, None),
        Err(e) => {
            // Keep the damaged file: the next save would otherwise wipe out what was in it.
            let kept = path.with_file_name("config.broken.json");
            let note = match fs::copy(path, &kept) {
                Ok(_) => format!("The old file is kept as {}.", kept.display()),
                Err(copy) => format!("The old file could not be copied: {copy}."),
            };
            (AppConfig::default(), Some(format!("Your settings file is damaged, so RamIQ uses its defaults. {note} ({e})")))
        }
    }
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("Failed to save settings: {e}"))?;
    store::write_atomic(&config_path()?, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_first_releases_settings() {
        let old = r#"{ "watchdog_enabled": false, "min_free_gb": 3.0, "interval_sec": 45,
            "cooldown_sec": 180, "purge_standby": true, "trim_targets_csv": "Discord, Spotify",
            "minimize_to_tray_on_close": true, "sidebar_compact": true }"#;
        let cfg: AppConfig = serde_json::from_str(old).expect("old settings must load");
        assert!(!cfg.watchdog_enabled && cfg.theme == "dark");
        assert!(!cfg.auto_shrink_background, "missing means off");
        assert!(!cfg.notify_low_memory && cfg.window.is_none());
        assert_eq!((cfg.standby_guard_mb, cfg.standby_min_free_mb), (2048, 1024));
        assert_eq!(cfg.parsed_targets(), ["Discord", "Spotify"]);
    }

    #[test]
    fn a_damaged_file_is_kept_and_reported() {
        let path = store::test_dir("config").join("config.json");
        fs::write(&path, "{ \"min_free_gb\": ").unwrap();
        let (cfg, warning) = load_from(&path);
        assert_eq!(cfg, AppConfig::default());
        assert!(warning.unwrap().contains("damaged"));
        assert!(path.with_file_name("config.broken.json").exists());
    }

    #[test]
    fn a_missing_file_is_a_normal_first_start() {
        let (_, warning) = load_from(&store::test_dir("config").join("nothing.json"));
        assert!(warning.is_none());
    }

    #[test]
    fn auto_pilot_knows_when_it_is_powerless() {
        let mut cfg = AppConfig::default();
        assert!(cfg.can_step_in(true) && !cfg.can_step_in(false), "cache work needs admin");
        cfg.trim_targets_csv = "Discord".into();
        assert!(cfg.can_step_in(false));
    }
}
