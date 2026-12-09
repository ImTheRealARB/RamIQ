//! Background threshold + Standby Guard watchdog & Windows logon Scheduled Task installer.
//!
//! Why this design beats naive startup RAM cleaners:
//! - Uses `GetPerformanceInfo` (~5 microseconds, zero allocations) on its 5s heartbeat so
//!   idle CPU stays ~0%.
//! - Does NOTHING while available RAM is healthy.
//! - Triggers smart reclamation when available RAM drops below `config.min_free_gb` OR when
//!   Standby List Guard detects heavy cache crowding (`standby >= standby_guard_mb` while
//!   truly free/zero RAM < `standby_min_free_mb`).
//! - Optionally keeps user-chosen background apps in Windows Efficiency Mode (EcoQoS + Low RAM Priority).
//! - Uses `CREATE_NO_WINDOW` when calling `schtasks.exe` so no console window flashes.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Local;

use crate::config::AppConfig;
use crate::trim::{self, TrimOptions};
use crate::{format, memory, winapi};

const TASK_NAME: &str = "RamIQWatchdog";
/// Win32 flag that stops child console processes (`schtasks.exe`) from flashing a black window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Thread-safe state shared between the GUI, System Tray, and background watchdog thread.
pub struct WatchShared {
    pub config: AppConfig,
    pub logs: Vec<String>,
    pub last_used_pct: f64,
    pub last_avail_bytes: u64,
    pub last_total_bytes: u64,
    pub last_trigger_summary: Option<String>,
}

impl WatchShared {
    pub fn new(config: AppConfig) -> Self {
        Self {
            config,
            logs: Vec::new(),
            last_used_pct: 0.0,
            last_avail_bytes: 0,
            last_total_bytes: 0,
            last_trigger_summary: None,
        }
    }

    pub fn push_log(&mut self, msg: String) {
        let stamp = Local::now().format("%H:%M:%S");
        let line = format!("[{stamp}] {msg}");
        self.logs.push(line.clone());
        if self.logs.len() > 150 {
            let drain = self.logs.len() - 150;
            self.logs.drain(0..drain);
        }
        append_log_file(&line);
    }

    pub fn tray_summary(&self) -> String {
        if self.last_total_bytes == 0 {
            "RamIQ — Loading...".to_string()
        } else {
            format!(
                "RamIQ — {:.0}% used | {} free",
                self.last_used_pct,
                format::fmt_bytes(self.last_avail_bytes)
            )
        }
    }
}

/// Spawns the lightweight background watchdog thread.
pub fn spawn_watchdog_thread(shared: Arc<Mutex<WatchShared>>, stop_flag: Arc<AtomicBool>) {
    thread::spawn(move || {
        // Use Option<Instant> instead of subtracting from Instant::now() (avoids fresh-boot panic!)
        let mut last_eval: Option<Instant> = None;
        let mut last_trigger: Option<Instant> = None;

        if let Ok(mut guard) = shared.lock() {
            guard.push_log("Auto-Pilot watchdog ready (monitoring quietly in tray).".to_string());
        }

        while !stop_flag.load(Ordering::Relaxed) {
            if let Ok(quick) = memory::capture_quick_stats() {
                let (cfg, eval_due) = {
                    let mut guard = match shared.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    guard.last_used_pct = quick.used_pct;
                    guard.last_avail_bytes = quick.available_physical_bytes;
                    guard.last_total_bytes = quick.total_physical_bytes;
                    let interval = Duration::from_secs(guard.config.interval_sec.max(5));
                    let due = last_eval.map(|t| t.elapsed() >= interval).unwrap_or(true);
                    (guard.config.clone(), due)
                };

                if eval_due {
                    last_eval = Some(Instant::now());
                    let is_admin = winapi::is_admin();

                    // 1. Auto-Eco Watchlist: keep chosen background apps in Efficiency Mode (skipping foreground app)
                    let eco_targets = cfg.parsed_eco_targets();
                    if cfg.watchdog_enabled && !eco_targets.is_empty() {
                        apply_auto_eco_watchlist(&eco_targets);
                    }

                    // 2. Threshold & Standby Guard checks (respecting cooldown)
                    let cooldown = Duration::from_secs(cfg.cooldown_sec.max(30));
                    let cooled_down = last_trigger
                        .map(|t| t.elapsed() >= cooldown)
                        .unwrap_or(true);

                    if cfg.watchdog_enabled && cooled_down {
                        let avail_gb =
                            quick.available_physical_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                        let targets = cfg.parsed_targets();
                        let can_standby = cfg.purge_standby && is_admin;
                        let can_shrink = cfg.auto_shrink_background || !targets.is_empty();

                        if avail_gb < cfg.min_free_gb as f64 && (can_standby || can_shrink) {
                            let opts = TrimOptions {
                                shrink_background_apps: cfg.auto_shrink_background,
                                processes: if cfg.auto_shrink_background {
                                    Vec::new()
                                } else {
                                    targets
                                },
                                combine_pages: is_admin,
                                flush_modified: false,
                                flush_file_cache: false,
                                standby: can_standby,
                                low_priority_standby_only: true,
                                min_free_gb: Some(cfg.min_free_gb as f64),
                                skip_foreground: true,
                            };
                            match trim::run_trim(&opts) {
                                Ok(out) if !out.skipped_healthy => {
                                    last_trigger = Some(Instant::now());
                                    let summary = out.summary();
                                    if let Ok(mut guard) = shared.lock() {
                                        guard.last_trigger_summary = Some(summary.clone());
                                        guard.push_log(format!(
                                            "Auto-Pilot (< {:.1} GB free): {summary}",
                                            cfg.min_free_gb
                                        ));
                                    }
                                }
                                Ok(_) => {}
                                Err(e) => {
                                    if let Ok(mut guard) = shared.lock() {
                                        guard.push_log(format!("Auto-Pilot error: {e}"));
                                    }
                                }
                            }
                        } else if cfg.standby_guard_enabled && is_admin {
                            // Standby List Guard: only queries PDH when enabled and cooled down
                            if let Ok(bd) = winapi::query_standby_breakdown() {
                                let standby_mb = bd.total_standby_bytes() / (1024 * 1024);
                                let free_zero_mb = bd.free_zero_bytes / (1024 * 1024);
                                if standby_mb >= cfg.standby_guard_mb as u64
                                    && free_zero_mb < cfg.standby_min_free_mb as u64
                                {
                                    let opts = TrimOptions::cache_only();
                                    match trim::run_trim(&opts) {
                                        Ok(out) => {
                                            last_trigger = Some(Instant::now());
                                            let summary = out.summary();
                                            if let Ok(mut guard) = shared.lock() {
                                                guard.last_trigger_summary = Some(summary.clone());
                                                guard.push_log(format!(
                                                    "Standby Guard (standby {standby_mb} MB, free {free_zero_mb} MB): {summary}"
                                                ));
                                            }
                                        }
                                        Err(e) => {
                                            if let Ok(mut guard) = shared.lock() {
                                                guard.push_log(format!("Standby Guard error: {e}"));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Sleep in 500ms slices so app quit exits immediately
            for _ in 0..10 {
                if stop_flag.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
    });
}

/// Ensures user-listed background apps are placed in Efficiency Mode (skipping protected & foreground apps).
fn apply_auto_eco_watchlist(targets: &[String]) {
    let normalized: Vec<String> = targets
        .iter()
        .map(|t| t.trim().to_lowercase().trim_end_matches(".exe").to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if normalized.is_empty() {
        return;
    }

    let Ok(procs) = winapi::query_all_processes() else {
        return;
    };
    let fg_pid = winapi::foreground_process_id();
    let fg_name = fg_pid.and_then(|pid| {
        procs
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| p.name.to_lowercase())
    });

    for p in procs {
        if trim::is_protected_process(&p.name) {
            continue;
        }
        let lower = p.name.to_lowercase();
        if fg_name.as_deref() == Some(lower.as_str()) {
            continue;
        }
        let stem = lower.trim_end_matches(".exe");
        let matched = normalized.iter().any(|t| stem == t || lower == *t);
        if matched && !winapi::is_process_efficiency_mode(p.pid) {
            let _ = winapi::set_process_efficiency_mode(p.pid, true);
        }
    }
}

/// Returns true if the `RamIQWatchdog` Windows logon Scheduled Task is registered.
pub fn is_startup_task_installed() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Registers `ramiq.exe --tray` to launch quietly in the System Tray when Windows starts.
pub fn install_startup_task() -> Result<String, String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Could not resolve current ramiq.exe path: {e}"))?;
    let task_cmd = format!("\"{}\" --tray", exe_path.display());
    let admin = winapi::is_admin();

    let mut args = vec![
        "/Create".to_string(),
        "/F".to_string(),
        "/SC".to_string(),
        "ONLOGON".to_string(),
        "/TN".to_string(),
        TASK_NAME.to_string(),
        "/TR".to_string(),
        task_cmd,
    ];
    if admin {
        args.push("/RL".to_string());
        args.push("HIGHEST".to_string());
    }

    let output = Command::new("schtasks.exe")
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to invoke schtasks.exe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!("schtasks failed: {} {}", stderr.trim(), stdout.trim()));
    }

    Ok(format!(
        "Enabled startup in System Tray ({} privileges).",
        if admin {
            "Admin — auto standby purge enabled"
        } else {
            "Standard user — restart as Admin for full kernel cleaning"
        }
    ))
}

/// Removes the `RamIQWatchdog` Windows logon Scheduled Task.
pub fn uninstall_startup_task() -> Result<String, String> {
    let output = Command::new("schtasks.exe")
        .args(["/Delete", "/TN", TASK_NAME, "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to invoke schtasks.exe: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Could not remove startup task: {}", stderr.trim()));
    }
    Ok("Removed RamIQ from Windows startup.".to_string())
}

fn append_log_file(line: &str) {
    if let Ok(base) = std::env::var("LOCALAPPDATA") {
        let dir = PathBuf::from(base).join("ramiq");
        let _ = fs::create_dir_all(&dir);
        let log_path = dir.join("watch.log");
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path) {
            let _ = writeln!(f, "{line}");
        }
    }
}
