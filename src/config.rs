//! Persistent user settings stored in `%LOCALAPPDATA%\ramiq\config.json`.
//!
//! Why we persist settings:
//! When Windows launches `ramiq.exe --tray` at startup, the app immediately loads
//! the user's chosen watchdog threshold, Standby Guard, Auto-Eco watchlist, and theme.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Whether the threshold-based background watchdog is active
    pub watchdog_enabled: bool,
    /// Only reclaim memory when available physical RAM drops below this many GB
    pub min_free_gb: f32,
    /// Polling interval in seconds while watchdog is running
    pub interval_sec: u64,
    /// Minimum cooldown between automatic trims so SSDs are never thrashed
    pub cooldown_sec: u64,
    /// Purge Windows Standby List when triggered (requires Admin)
    pub purge_standby: bool,
    /// Optional comma-separated idle app names to trim when triggered (e.g. "Discord, Spotify")
    pub trim_targets_csv: String,
    /// Clicking window Close (X) minimizes to System Tray instead of quitting
    pub minimize_to_tray_on_close: bool,
    /// Selected UI theme key ("dark" or "paper")
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Whether the left navigation sidebar is collapsed to compact icon-only mode
    #[serde(default)]
    pub sidebar_compact: bool,

    /// Shrink safe non-foreground background apps automatically when available RAM drops below
    /// `min_free_gb`. Off by default since v0.4: trimmed memory faults straight back in (see
    /// `TrimOptions::smart_quick_clean`). Existing configs keep whatever the user chose.
    #[serde(default)]
    pub auto_shrink_background: bool,
    /// Standby List Guard (ISLC-style): sweeps standby cache if standby >= `standby_guard_mb`
    /// while truly free/zero RAM < `standby_min_free_mb` (requires Admin)
    #[serde(default)]
    pub standby_guard_enabled: bool,
    #[serde(default = "default_standby_guard_mb")]
    pub standby_guard_mb: u32,
    #[serde(default = "default_standby_min_free_mb")]
    pub standby_min_free_mb: u32,
    /// Comma-separated background apps to keep in Windows Efficiency Mode (EcoQoS + Low RAM Priority)
    #[serde(default)]
    pub auto_eco_apps_csv: String,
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
            sidebar_compact: false,
            auto_shrink_background: false,
            standby_guard_enabled: false,
            standby_guard_mb: default_standby_guard_mb(),
            standby_min_free_mb: default_standby_min_free_mb(),
            auto_eco_apps_csv: String::new(),
        }
    }
}

impl AppConfig {
    /// Parses the comma-separated target list into clean process name strings.
    pub fn parsed_targets(&self) -> Vec<String> {
        parse_csv_list(&self.trim_targets_csv)
    }

    /// Parses the comma-separated Auto-Eco watchlist into clean process name strings.
    pub fn parsed_eco_targets(&self) -> Vec<String> {
        parse_csv_list(&self.auto_eco_apps_csv)
    }
}

fn parse_csv_list(csv: &str) -> Vec<String> {
    csv.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn config_path() -> Result<PathBuf, String> {
    let base = std::env::var("LOCALAPPDATA")
        .map_err(|_| "LOCALAPPDATA environment variable is missing".to_string())?;
    let dir = PathBuf::from(base).join("ramiq");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    Ok(dir.join("config.json"))
}

pub fn load_config() -> AppConfig {
    let Ok(path) = config_path() else {
        return AppConfig::default();
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return AppConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let path = config_path()?;
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_legacy_config_without_new_fields() {
        let legacy_json = r#"{
            "watchdog_enabled": false,
            "min_free_gb": 3.0,
            "interval_sec": 45,
            "cooldown_sec": 180,
            "purge_standby": true,
            "trim_targets_csv": "Discord, Spotify",
            "minimize_to_tray_on_close": true
        }"#;
        let cfg: AppConfig = serde_json::from_str(legacy_json).expect("legacy config must parse");
        assert!(!cfg.watchdog_enabled);
        assert_eq!(cfg.theme, "dark");
        assert!(!cfg.sidebar_compact);
        assert!(!cfg.auto_shrink_background, "configs without the key now default to off");
        assert!(!cfg.standby_guard_enabled);
        assert_eq!(cfg.standby_guard_mb, 2048);
        assert_eq!(cfg.standby_min_free_mb, 1024);
    }

    #[test]
    fn round_trips_theme_and_sidebar_compact() {
        let cfg = AppConfig {
            theme: "paper".to_string(),
            sidebar_compact: true,
            standby_guard_enabled: true,
            auto_eco_apps_csv: "Discord, Spotify".to_string(),
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed.theme, "paper");
        assert!(parsed.sidebar_compact);
        assert!(parsed.standby_guard_enabled);
        assert_eq!(parsed.parsed_eco_targets(), vec!["Discord", "Spotify"]);
    }
}
