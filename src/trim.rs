//! The memory-cleaning stages, each one separate so a clean only does what it says.
//!
//! What to know before changing anything here: "available" memory already includes the cache
//! (Windows calls it the standby list), so emptying the cache cannot raise it. Trimming apps does
//! raise it, but the apps read their memory straight back in as soon as they are used. That is
//! why the everyday clean trims nothing, and why every result reports available memory before and
//! after instead of a "freed" number.
//!
//! 1. **Trim apps** (`K32EmptyWorkingSet`): works without admin rights, on apps only.
//! 2. **Merge identical pages** (admin): the kernel keeps one copy of pages that are the same.
//! 3. **Write out changed pages / empty the file cache** (admin).
//! 4. **Empty the cache** (admin): all of it, or only the part Windows values least.

use std::collections::HashSet;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};

use crate::apps::{self, Paths};
use crate::efficiency::matches_target;
use crate::{format, memory, winapi};

/// Minimum working set (12 MB) required before shrinking a background process during Quick Clean.
/// Tiny processes (< 12 MB) yield almost no RAM and aren't worth the handle churn.
const MIN_SHRINK_WORKING_SET_BYTES: u64 = 12 * 1024 * 1024;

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
    /// Quick Clean (Memory page, tray, Ctrl+Shift+C).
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

#[derive(Debug, Clone, Default)]
pub struct TrimOutcome {
    pub skipped_healthy: bool,
    pub before_avail_bytes: u64,
    pub after_avail_bytes: u64,
    pub before_standby_bytes: u64,
    pub after_standby_bytes: u64,
    pub trimmed_pid_count: usize,
    pub trimmed_app_count: usize,
    /// Apps on the "always trim" list that RamIQ refuses to touch.
    pub refused: Vec<String>,
    pub combined_bytes: u64,
    pub standby_purged: bool,
    pub modified_flushed: bool,
    pub file_cache_flushed: bool,
}

impl TrimOutcome {
    fn did_nothing(&self) -> bool {
        self.trimmed_pid_count == 0
            && !self.standby_purged
            && !self.modified_flushed
            && !self.file_cache_flushed
            && self.combined_bytes == 0
    }

    /// Bytes that left the cache.
    pub fn standby_cleared_bytes(&self) -> u64 {
        self.before_standby_bytes.saturating_sub(self.after_standby_bytes)
    }

    /// One honest line: what was done, then what it did to available memory.
    pub fn summary(&self) -> String {
        if self.skipped_healthy {
            return format!("Nothing to do: {} is available.", format::fmt_bytes(self.before_avail_bytes));
        }
        let mut parts = Vec::new();
        if self.trimmed_app_count > 0 {
            parts.push(format!(
                "trimmed {} ({})",
                format::count(self.trimmed_app_count, "app"),
                format::count(self.trimmed_pid_count, "process")
            ));
        }
        if self.standby_purged {
            parts.push(match self.standby_cleared_bytes() {
                0 => "checked the cache".to_string(),
                bytes => format!("emptied {} of cache", format::fmt_bytes(bytes)),
            });
        }
        if self.combined_bytes > 0 {
            parts.push(format!("merged {} of identical pages", format::fmt_bytes(self.combined_bytes)));
        }
        if self.modified_flushed {
            parts.push("wrote changed pages to disk".to_string());
        }
        if self.file_cache_flushed {
            parts.push("emptied the file cache".to_string());
        }
        let done = format::sentence(&parts.join(", "));
        let refused = if self.refused.is_empty() {
            String::new()
        } else {
            format!(" Left alone: {}.", self.refused.join(", "))
        };
        format!(
            "{done}. Available went from {} to {}.{refused}",
            format::fmt_bytes(self.before_avail_bytes),
            format::fmt_bytes(self.after_avail_bytes),
        )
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
            "Cleaning needs admin rights. Click Unlock at the top right."
                .to_string(),
        );
    }

    let before_quick = memory::capture_quick_stats()?;
    let before_standby = winapi::query_standby_breakdown()?.total_standby_bytes();
    let avail_gb = before_quick.available_physical_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

    // Smart gate: skip if physical available RAM is already above the threshold
    if opts.min_free_gb.is_some_and(|threshold| avail_gb >= threshold) {
        return Ok(TrimOutcome {
            skipped_healthy: true,
            before_avail_bytes: before_quick.available_physical_bytes,
            after_avail_bytes: before_quick.available_physical_bytes,
            before_standby_bytes: before_standby,
            after_standby_bytes: before_standby,
            ..TrimOutcome::default()
        });
    }

    let is_admin = winapi::is_admin();
    let mut trimmed = Trimmed::default();
    let mut refused = Vec::new();

    // Stage 1: apps. Names RamIQ refuses are reported, and do not stop the other stages.
    if opts.shrink_background_apps {
        trimmed = trim_background_apps(opts.skip_foreground)?;
    } else if !opts.processes.is_empty() {
        let (allowed, off_limits): (Vec<String>, Vec<String>) =
            opts.processes.iter().cloned().partition(|t| !apps::is_protected_name(t));
        refused = off_limits;
        trimmed = trim_named(&allowed)?;
    }

    // Kernel stages. Each requested stage either runs or is reported: nothing is skipped or
    // swallowed silently. Failures are collected so one failing stage does not hide the others,
    // then returned as an error that also says what did succeed.
    let mut failures: Vec<String> = Vec::new();
    let needs_admin = |stage: &str| format!("{stage}: needs admin rights");
    if trims_apps && trimmed.pids == 0 {
        failures.push(match trimmed.denied {
            0 if refused.is_empty() => "No matching app is running".to_string(),
            0 => format!("RamIQ does not trim {}", refused.join(", ")),
            n => format!("Windows allowed none of {} to be trimmed", format::count(n, "process")),
        });
    }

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
        before_avail_bytes: before_quick.available_physical_bytes,
        after_avail_bytes: after_quick.available_physical_bytes,
        before_standby_bytes: before_standby,
        after_standby_bytes: after_standby,
        trimmed_pid_count: trimmed.pids,
        trimmed_app_count: trimmed.apps,
        refused,
        combined_bytes,
        standby_purged,
        modified_flushed,
        file_cache_flushed,
    };
    if failures.is_empty() {
        Ok(outcome)
    } else if outcome.did_nothing() {
        Err(format!("{}. Nothing was changed.", failures.join("; ")))
    } else {
        Err(format!("{}. The rest worked: {}", failures.join("; "), outcome.summary()))
    }
}

/// What a round of trimming achieved.
#[derive(Default)]
struct Trimmed {
    pids: usize,
    apps: usize,
    /// Processes Windows would not let us trim.
    denied: usize,
}

/// Trims every app of at least 12 MB that RamIQ is allowed to touch. RamIQ itself is always
/// skipped, and so is the app in front when `skip_foreground` is set.
fn trim_background_apps(skip_foreground: bool) -> Result<Trimmed, String> {
    let procs = winapi::query_all_processes()?;
    let front: Option<String> = winapi::foreground_process_id()
        .filter(|_| skip_foreground)
        .and_then(|pid| procs.iter().find(|p| p.pid == pid))
        .map(|p| p.name.to_lowercase());
    trim_where(&procs, |p| {
        p.working_set_bytes >= MIN_SHRINK_WORKING_SET_BYTES
            && front.as_deref() != Some(p.name.to_lowercase().as_str())
    })
}

/// Trims only the named apps.
fn trim_named(targets: &[String]) -> Result<Trimmed, String> {
    let procs = winapi::query_all_processes()?;
    trim_where(&procs, |p| {
        let key = p.name.to_lowercase();
        targets.iter().any(|t| matches_target(&key, t))
    })
}

fn trim_where(
    procs: &[winapi::KernelProcessMem],
    wanted: impl Fn(&winapi::KernelProcessMem) -> bool,
) -> Result<Trimmed, String> {
    let paths = Paths::new();
    let mut out = Trimmed::default();
    let mut names: HashSet<String> = HashSet::new();
    for p in procs.iter().filter(|p| wanted(p)) {
        // Checked per process, with its folder, so a system program nobody listed is still safe.
        if paths.off_limits(&p.name, p.pid) {
            continue;
        }
        if empty_pid_working_set(p.pid) {
            out.pids += 1;
            names.insert(p.name.to_lowercase());
        } else {
            out.denied += 1;
        }
    }
    out.apps = names.len();
    Ok(out)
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
    fn a_protected_name_is_refused_and_named() {
        let opts = TrimOptions { processes: vec!["csrss".into()], ..TrimOptions::single_app("x") };
        let err = run_trim(&opts).unwrap_err();
        assert!(err.contains("csrss") && err.contains("Nothing was changed"), "{err}");
    }

    #[test]
    fn trimming_an_app_that_is_not_running_is_not_a_success() {
        let err = run_trim(&TrimOptions::single_app("no-such-app-here")).unwrap_err();
        assert!(err.contains("No matching app"), "{err}");
    }

    #[test]
    fn the_summary_reports_available_memory_not_freed_memory() {
        let out = TrimOutcome {
            before_avail_bytes: 3 * memory::GB,
            after_avail_bytes: 4 * memory::GB,
            trimmed_app_count: 1,
            trimmed_pid_count: 3,
            ..TrimOutcome::default()
        };
        assert_eq!(out.summary(), "Trimmed 1 app (3 processes). Available went from 3.0 GB to 4.0 GB.");
    }
}
