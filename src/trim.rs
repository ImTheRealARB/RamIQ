//! Smart, multi-stage Windows RAM reclamation and Efficiency Mode controls.
//!
//! Why traditional Standby-only cleaners look broken ("only frees 2-5 MB"):
//! Windows `Available RAM` ALREADY includes Standby Cache! So purging Standby alone
//! barely moves the "In Use / Available" counter — even when gigabytes of cache moved
//! to Free/Zero pages.
//!
//! RamIQ's Smart Quick Clean performs real, layered reclamation:
//! 1. **Shrink idle background app working sets** (`K32EmptyWorkingSet` on non-protected
//!    apps >= 12 MB, skipping whichever app owns your active foreground window so
//!    your active app never stutters — and working EVEN WITHOUT Admin for user apps!).
//! 2. **Kernel Page Combining** (`NtSetSystemInformation(130)` when Admin) deduplicates
//!    identical memory pages across processes into shared copy-on-write pages.
//! 3. **Flush Modified List & System File Cache** (when Admin) writes dirty pages cleanly
//!    and releases stale file cache bloat.
//! 4. **Purge Standby List** (when Admin) drops old closed-app file caches into Truly Free RAM.

use std::collections::HashSet;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};

use crate::{format, memory, winapi};

/// Core Windows OS, shell, and security processes that must NEVER have their working set
/// forcefully emptied or Efficiency Mode altered.
const PROTECTED_PROCESSES: &[&str] = &[
    "system",
    "registry",
    "memcompression",
    "memory compression",
    "csrss.exe",
    "smss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "dwm.exe",
    "explorer.exe",
    "msmpeng.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "audiodg.exe",
    "svchost.exe",
    "searchhost.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "runtimebroker.exe",
    "sihost.exe",
    "ctfmon.exe",
    "fontdrvhost.exe",
    "ramiq.exe",
];

/// Minimum working set (12 MB) required before shrinking a background process during Quick Clean.
/// Tiny processes (< 12 MB) yield almost no RAM and aren't worth the handle churn.
const MIN_SHRINK_WORKING_SET_BYTES: u64 = 12 * 1024 * 1024;

/// Returns true if a process name is on the protected Windows OS deny-list.
pub fn is_protected_process(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    let with_exe = if lower.ends_with(".exe") {
        lower.clone()
    } else {
        format!("{lower}.exe")
    };
    PROTECTED_PROCESSES
        .iter()
        .any(|&p| p == lower || p == with_exe)
}

#[derive(Debug, Clone)]
pub struct TrimOptions {
    /// Shrink working sets of all safe non-foreground background apps (>= 12 MB).
    pub shrink_background_apps: bool,
    /// Explicitly named apps to shrink (used by per-app Shrink or Auto-Pilot watchlist).
    pub processes: Vec<String>,
    /// Run kernel Physical Page Combining (Admin only).
    pub combine_pages: bool,
    /// Write out the Modified Page List so those pages become standby (Admin only).
    pub flush_modified: bool,
    /// Empty the System File Cache working set (Admin only). Costs re-reads, so explicit only.
    pub flush_file_cache: bool,
    /// Purge Windows Standby List (Admin only).
    pub standby: bool,
    /// When `standby` is true, purge only Low-Priority Standby pages (gentler for Auto-Pilot).
    pub low_priority_standby_only: bool,
    /// Smart gate: skip cleaning if available physical RAM is already >= `min_free_gb`.
    pub min_free_gb: Option<f64>,
    /// Skip whichever executable currently owns the active foreground window.
    pub skip_foreground: bool,
}

impl TrimOptions {
    /// Quick Clean (Overview button, tray, Ctrl+Shift+C).
    ///
    /// Deliberately does NOT trim app working sets. Measured on the dev machine (2026-12-08):
    /// trimming Brave raised Available by 1.65 GB, which was back to baseline within 2 minutes
    /// through 1.2 million page faults with nobody using Brave, and a trimmed 1 GB buffer took
    /// 56x longer to read again. So Quick Clean only does the kernel stages that cost apps
    /// nothing: merge identical pages, write out modified pages, and drop the low-priority
    /// standby list (the cache Windows itself values least). All of them need admin rights;
    /// without them `run_trim` fails with a message instead of doing nothing quietly.
    /// Trimming stays available as the explicit per-app Trim and "Trim all" actions.
    pub fn smart_quick_clean() -> Self {
        Self {
            shrink_background_apps: false,
            processes: Vec::new(),
            combine_pages: true,
            flush_modified: true,
            flush_file_cache: false,
            standby: true,
            low_priority_standby_only: true,
            min_free_gb: None,
            skip_foreground: true,
        }
    }

    /// Shrinks every safe running app >= 12 MB (explicit user action on the Apps card).
    pub fn shrink_all_safe_apps() -> Self {
        Self {
            shrink_background_apps: true,
            processes: Vec::new(),
            combine_pages: false,
            flush_modified: false,
            flush_file_cache: false,
            standby: false,
            low_priority_standby_only: false,
            min_free_gb: None,
            skip_foreground: false,
        }
    }

    /// Cache-only kernel sweep (Standby + Modified + Page Combining) without touching app working sets.
    pub fn cache_only() -> Self {
        Self {
            shrink_background_apps: false,
            processes: Vec::new(),
            combine_pages: true,
            flush_modified: true,
            flush_file_cache: true,
            standby: true,
            low_priority_standby_only: false,
            min_free_gb: None,
            skip_foreground: false,
        }
    }

    /// Explicitly shrinks one named app (e.g., clicking `Shrink` beside `Brave Browser`).
    pub fn single_app(name: impl Into<String>) -> Self {
        Self {
            shrink_background_apps: false,
            processes: vec![name.into()],
            combine_pages: false,
            flush_modified: false,
            flush_file_cache: false,
            standby: false,
            low_priority_standby_only: false,
            min_free_gb: None,
            skip_foreground: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrimOutcome {
    pub skipped_healthy: bool,
    pub before_used_bytes: u64,
    pub after_used_bytes: u64,
    pub before_avail_bytes: u64,
    pub after_avail_bytes: u64,
    pub before_standby_bytes: u64,
    pub after_standby_bytes: u64,
    pub trimmed_pid_count: usize,
    pub trimmed_app_count: usize,
    pub combined_bytes: u64,
    pub standby_purged: bool,
    pub modified_flushed: bool,
    pub file_cache_flushed: bool,
    pub had_admin: bool,
}

impl TrimOutcome {
    /// Positive bytes of active physical RAM freed (`before_used - after_used`).
    pub fn ram_freed_bytes(&self) -> u64 {
        self.before_used_bytes.saturating_sub(self.after_used_bytes)
    }

    /// Positive bytes of Standby Cache converted into Truly Free/Zero RAM.
    pub fn standby_cleared_bytes(&self) -> u64 {
        self.before_standby_bytes
            .saturating_sub(self.after_standby_bytes)
    }

    /// Formats a clear, honest one-line summary for GUI banners, toasts, and watchdog logs.
    pub fn summary(&self) -> String {
        if self.skipped_healthy {
            return format!(
                "Skipped: available RAM is already healthy ({}).",
                format::fmt_bytes(self.before_avail_bytes)
            );
        }

        let mut parts = Vec::new();
        let freed = self.ram_freed_bytes();

        if self.trimmed_app_count > 0 {
            if freed > 0 {
                parts.push(format!(
                    "Freed {} from {} apps ({} tasks)",
                    format::fmt_bytes(freed),
                    self.trimmed_app_count,
                    self.trimmed_pid_count
                ));
            } else {
                parts.push(format!(
                    "Trimmed {} apps ({} tasks)",
                    self.trimmed_app_count, self.trimmed_pid_count
                ));
            }
        }

        if self.standby_purged {
            let cleared = self.standby_cleared_bytes();
            if cleared > 0 {
                parts.push(format!("Swept {} standby cache", format::fmt_bytes(cleared)));
            } else {
                parts.push("Standby cache swept".to_string());
            }
        }

        if self.combined_bytes > 0 {
            parts.push(format!("Combined {}", format::fmt_bytes(self.combined_bytes)));
        }

        if self.modified_flushed {
            parts.push("Wrote out modified pages".to_string());
        }
        if self.file_cache_flushed {
            parts.push("Emptied file cache".to_string());
        }

        if parts.is_empty() {
            parts.push("Memory sweep complete".to_string());
        }

        let avail_delta = self.after_avail_bytes as i64 - self.before_avail_bytes as i64;
        let mut line = format!(
            "{}. Available {} to {} ({})",
            parts.join(" · "),
            format::fmt_bytes(self.before_avail_bytes),
            format::fmt_bytes(self.after_avail_bytes),
            format::fmt_signed_bytes(avail_delta),
        );

        if !self.had_admin && !self.standby_purged {
            line.push_str(". Unlock Full Control to also clear caches and merge pages");
        }
        line
    }
}

/// Runs multi-stage smart memory cleaning according to `opts`.
pub fn run_trim(opts: &TrimOptions) -> Result<TrimOutcome, String> {
    if !opts.shrink_background_apps
        && opts.processes.is_empty()
        && !opts.standby
        && !opts.combine_pages
        && !opts.flush_modified
        && !opts.flush_file_cache
    {
        return Err("Nothing selected to clean.".to_string());
    }

    // Kernel-only cleans (Quick Clean, Clear caches) are all admin stages. Without admin they
    // would silently do nothing, so say why instead.
    let trims_apps = opts.shrink_background_apps || !opts.processes.is_empty();
    if !trims_apps && !winapi::is_admin() {
        return Err(
            "Cleaning memory needs admin rights. Click Unlock Full Control (the lock button in the sidebar)."
                .to_string(),
        );
    }

    let before_quick = memory::capture_quick_stats()?;
    let before_standby = winapi::query_standby_breakdown()?.total_standby_bytes();
    let avail_gb = before_quick.available_physical_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

    // Smart gate: skip if physical available RAM is already above the threshold
    if let Some(threshold_gb) = opts.min_free_gb {
        if avail_gb >= threshold_gb {
            return Ok(TrimOutcome {
                skipped_healthy: true,
                before_used_bytes: before_quick.used_physical_bytes,
                after_used_bytes: before_quick.used_physical_bytes,
                before_avail_bytes: before_quick.available_physical_bytes,
                after_avail_bytes: before_quick.available_physical_bytes,
                before_standby_bytes: before_standby,
                after_standby_bytes: before_standby,
                trimmed_pid_count: 0,
                trimmed_app_count: 0,
                combined_bytes: 0,
                standby_purged: false,
                modified_flushed: false,
                file_cache_flushed: false,
                had_admin: winapi::is_admin(),
            });
        }
    }

    let is_admin = winapi::is_admin();
    let mut trimmed_pid_count = 0usize;
    let mut trimmed_app_count = 0usize;

    // Stage 1: Shrink background app working sets (or explicitly requested apps)
    if opts.shrink_background_apps {
        let (pids, apps) = trim_all_safe_background_apps(opts.skip_foreground)?;
        trimmed_pid_count += pids;
        trimmed_app_count += apps;
    } else if !opts.processes.is_empty() {
        let (pids, apps) = trim_named_processes(&opts.processes)?;
        trimmed_pid_count += pids;
        trimmed_app_count += apps;
    }

    // Kernel stages. Each requested stage either runs or is reported: nothing is skipped or
    // swallowed silently. Failures are collected so one failing stage does not hide the others,
    // then returned as an error that also says what did succeed.
    let mut failures: Vec<String> = Vec::new();
    let needs_admin = |stage: &str| format!("{stage}: needs admin rights (Unlock Full Control)");

    // Stage 2: Kernel physical page combining.
    let mut combined_bytes = 0u64;
    if opts.combine_pages {
        if !is_admin {
            failures.push(needs_admin("Merge identical pages"));
        } else {
            match winapi::combine_physical_memory_pages(before_quick.page_size) {
                Ok(bytes) => combined_bytes = bytes,
                Err(e) => failures.push(format!("Merge identical pages: {e}")),
            }
        }
    }

    // Stage 3: write out the modified list, and (explicit cleans only) empty the file cache.
    let mut modified_flushed = false;
    let mut file_cache_flushed = false;
    if opts.flush_modified {
        if !is_admin {
            failures.push(needs_admin("Write out modified pages"));
        } else {
            match winapi::flush_modified_page_list() {
                Ok(()) => modified_flushed = true,
                Err(e) => failures.push(format!("Write out modified pages: {e}")),
            }
        }
    }
    if opts.flush_file_cache {
        if !is_admin {
            failures.push(needs_admin("Empty file cache"));
        } else {
            match winapi::flush_system_file_cache() {
                Ok(()) => file_cache_flushed = true,
                Err(e) => failures.push(format!("Empty file cache: {e}")),
            }
        }
    }

    // Stage 4: purge the standby list (low-priority part only for Quick Clean and Auto-Pilot).
    let mut standby_purged = false;
    if opts.standby {
        let res = if opts.low_priority_standby_only {
            winapi::purge_low_priority_standby_list()
        } else {
            winapi::purge_standby_list()
        };
        match res {
            Ok(()) => standby_purged = true,
            Err(e) => failures.push(format!("Clear standby list: {e}")),
        }
    }

    // Pause briefly (250ms) so Windows kernel memory lists settle before measuring "after"
    std::thread::sleep(std::time::Duration::from_millis(250));
    let after_quick = memory::capture_quick_stats()?;
    let after_standby = winapi::query_standby_breakdown()?.total_standby_bytes();

    let outcome = TrimOutcome {
        skipped_healthy: false,
        before_used_bytes: before_quick.used_physical_bytes,
        after_used_bytes: after_quick.used_physical_bytes,
        before_avail_bytes: before_quick.available_physical_bytes,
        after_avail_bytes: after_quick.available_physical_bytes,
        before_standby_bytes: before_standby,
        after_standby_bytes: after_standby,
        trimmed_pid_count,
        trimmed_app_count,
        combined_bytes,
        standby_purged,
        modified_flushed,
        file_cache_flushed,
        had_admin: is_admin,
    };
    if failures.is_empty() {
        Ok(outcome)
    } else {
        Err(format!("{}. Done anyway: {}", failures.join("; "), outcome.summary()))
    }
}

/// Shrinks working sets of all safe, non-protected processes >= 12 MB.
/// Skips RamIQ itself and (when `skip_foreground` is true) whichever non-RamIQ app owns the active window.
fn trim_all_safe_background_apps(skip_foreground: bool) -> Result<(usize, usize), String> {
    let current_pid = std::process::id();
    let procs = winapi::query_all_processes()?;

    // Determine which app currently owns the foreground window (ignoring RamIQ itself so
    // clicking Quick Clean inside RamIQ still cleans all other apps!).
    let fg_name_lower: Option<String> = if skip_foreground {
        winapi::foreground_process_id().and_then(|fg_pid| {
            procs
                .iter()
                .find(|p| p.pid == fg_pid)
                .map(|p| p.name.to_lowercase())
                .filter(|n| n != "ramiq.exe")
        })
    } else {
        None
    };

    let mut trimmed_pids = 0usize;
    let mut trimmed_apps: HashSet<String> = HashSet::new();

    for p in procs {
        if p.pid == current_pid {
            continue;
        }
        if p.working_set_bytes < MIN_SHRINK_WORKING_SET_BYTES {
            continue;
        }
        if is_protected_process(&p.name) {
            continue;
        }
        let lower = p.name.to_lowercase();
        if let Some(ref fg) = fg_name_lower {
            if &lower == fg {
                continue;
            }
        }

        if empty_pid_working_set(p.pid) {
            trimmed_pids += 1;
            trimmed_apps.insert(lower);
        }
    }

    Ok((trimmed_pids, trimmed_apps.len()))
}

/// Empties working sets ONLY for explicitly requested process names (skipping protected system procs).
fn trim_named_processes(targets: &[String]) -> Result<(usize, usize), String> {
    let normalized_targets: Vec<String> = targets
        .iter()
        .map(|t| t.trim().to_lowercase().trim_end_matches(".exe").to_string())
        .filter(|t| !t.is_empty())
        .collect();

    // Refuse upfront if user explicitly passed a protected OS process
    for t in &normalized_targets {
        if is_protected_process(t) {
            return Err(format!(
                "Refusing to trim protected Windows process `{t}`. Trimming OS processes causes severe stutters or crashes."
            ));
        }
    }

    let (groups, _, _, _) = memory::scan_process_groups()?;
    let mut trimmed_pids = 0usize;
    let mut trimmed_apps = 0usize;

    for g in groups {
        let proc_base = g.name.to_lowercase();
        let proc_stem = proc_base.trim_end_matches(".exe");
        if is_protected_process(&proc_base) {
            continue;
        }
        let matched = normalized_targets
            .iter()
            .any(|t| proc_stem == t || proc_base == *t);
        if !matched {
            continue;
        }

        let mut app_hit = false;
        for pid in g.pids {
            if empty_pid_working_set(pid) {
                trimmed_pids += 1;
                app_hit = true;
            }
        }
        if app_hit {
            trimmed_apps += 1;
        }
    }

    Ok((trimmed_pids, trimmed_apps))
}

fn empty_pid_working_set(pid: u32) -> bool {
    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA,
            0,
            pid,
        );
        if handle.is_null() {
            return false;
        }
        let ok = K32EmptyWorkingSet(handle) != 0;
        CloseHandle(handle);
        ok
    }
}

/// Toggles Windows 11 Efficiency Mode (EcoQoS + Low Memory Priority + Idle CPU class)
/// on all running instances of `app_name`.
pub fn toggle_app_efficiency_mode(app_name: &str, enable: bool) -> Result<String, String> {
    if is_protected_process(app_name) {
        return Err(format!(
            "Refusing to throttle protected Windows process `{app_name}`."
        ));
    }
    let (groups, _, _, _) = memory::scan_process_groups()?;
    let target = groups
        .into_iter()
        .find(|g| g.name.eq_ignore_ascii_case(app_name))
        .ok_or_else(|| format!("`{app_name}` is no longer running."))?;

    let mut updated = 0usize;
    let mut last_err: Option<String> = None;
    for pid in target.pids {
        match winapi::set_process_efficiency_mode(pid, enable) {
            Ok(()) => updated += 1,
            Err(e) => last_err = Some(e),
        }
    }

    if updated == 0 {
        return Err(last_err.unwrap_or_else(|| {
            format!(
                "Windows denied permission to change Efficiency Mode on `{app_name}`. Try 'Unlock Full Control' in the sidebar."
            )
        }));
    }

    if enable {
        Ok(format!(
            "Enabled Efficiency Mode (EcoQoS + Low RAM Priority) on `{app_name}` ({updated} task(s))."
        ))
    } else {
        Ok(format!(
            "Restored Normal priority on `{app_name}` ({updated} task(s))."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_clean_never_trims_apps_or_the_file_cache() {
        let o = TrimOptions::smart_quick_clean();
        assert!(!o.shrink_background_apps && o.processes.is_empty(), "apps keep their memory");
        assert!(!o.flush_file_cache, "file cache stays; only Clear caches empties it");
        assert!(o.standby && o.low_priority_standby_only, "only the low-priority standby list");
        assert!(o.combine_pages && o.flush_modified);
    }

    #[test]
    fn refuses_to_trim_protected_os_processes() {
        assert!(trim_named_processes(&["csrss".to_string()]).is_err());
        assert!(trim_named_processes(&["lsass.exe".to_string()]).is_err());
        assert!(trim_named_processes(&["MsMpEng".to_string()]).is_err());
        assert!(is_protected_process("SearchHost.exe"));
        assert!(is_protected_process("dwm.exe"));
    }
}
