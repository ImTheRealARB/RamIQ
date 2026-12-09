//! Memory snapshot and per-process RAM aggregation.
//!
//! Uses `GetPerformanceInfo` (one fast kernel call) + `NtQuerySystemInformation(5)` + PDH
//! to gather:
//! - Physical RAM (total, used, available)
//! - Virtual Commit Charge (total committed vs commit limit)
//! - Kernel Paged Pool & Non-Paged Pool (helps spot driver leaks!)
//! - Standby cache, Modified pages, & Truly Free/Zero pages (via persistent PDH query)
//! - Top memory-consuming process groups (using Task-Manager-accurate Private Working Set)

use std::collections::HashMap;
use std::mem::{size_of, zeroed};

use serde::Serialize;
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};

use crate::format;
use crate::winapi;

/// Ultra-lightweight memory metrics (~5 microseconds, zero heap allocations).
/// Used by the 5-second background watchdog & tray tooltip loop.
#[derive(Debug, Clone, Copy)]
pub struct QuickMemoryStats {
    pub page_size: u64,
    pub total_physical_bytes: u64,
    pub available_physical_bytes: u64,
    pub used_physical_bytes: u64,
    pub used_pct: f64,
}

/// Captures only `GetPerformanceInfo` without enumerating processes or querying PDH.
pub fn capture_quick_stats() -> Result<QuickMemoryStats, String> {
    let mut perf: PERFORMANCE_INFORMATION = unsafe { zeroed() };
    perf.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;

    let ok = unsafe { GetPerformanceInfo(&mut perf, perf.cb) };
    if ok == 0 {
        return Err("GetPerformanceInfo failed".to_string());
    }

    let page = perf.PageSize as u64;
    let total_phys = perf.PhysicalTotal as u64 * page;
    let avail_phys = perf.PhysicalAvailable as u64 * page;
    let used_phys = total_phys.saturating_sub(avail_phys);
    let used_pct = if total_phys > 0 {
        (used_phys as f64 / total_phys as f64) * 100.0
    } else {
        0.0
    };

    Ok(QuickMemoryStats {
        page_size: page,
        total_physical_bytes: total_phys,
        available_physical_bytes: avail_phys,
        used_physical_bytes: used_phys,
        used_pct,
    })
}

/// Full system memory snapshot at a single point in time.
#[derive(Debug, Clone, Serialize)]
pub struct MemorySnapshot {
    pub page_size: u64,
    pub total_physical_bytes: u64,
    pub available_physical_bytes: u64,
    pub used_physical_bytes: u64,
    pub used_pct: f64,

    pub commit_total_bytes: u64,
    pub commit_limit_bytes: u64,
    pub commit_peak_bytes: u64,
    pub commit_pct: f64,

    pub kernel_paged_bytes: u64,
    pub kernel_nonpaged_bytes: u64,
    pub system_cache_bytes: u64,

    pub standby_total_bytes: u64,
    pub modified_bytes: u64,
    pub free_zero_bytes: u64,
    pub compressed_bytes: u64,

    pub process_count: u32,
    pub handle_count: u32,
    pub thread_count: u32,

    pub sum_process_working_set_bytes: u64,
    pub sum_process_private_bytes: u64,
    pub top_processes: Vec<ProcessGroup>,
}

/// Aggregated memory usage for all instances of the same executable (e.g. 35 `brave.exe` tabs).
#[derive(Debug, Clone, Serialize)]
pub struct ProcessGroup {
    pub name: String,
    pub count: usize,
    pub working_set_bytes: u64,
    pub private_working_set_bytes: u64,
    /// Task-Manager-accurate display RAM (`private_working_set_bytes` when > 0, else `working_set_bytes`).
    pub display_ram_bytes: u64,
    pub private_bytes: u64,
    pub pids: Vec<u32>,
    /// True if the primary instance has Windows Efficiency Mode (Low Memory Priority / Idle QoS) active.
    pub eco_mode_active: bool,
}

/// Captures a complete, accurate snapshot of system and per-process memory.
/// Pass `top_n == 0` to keep all process groups (e.g., for full audit checks).
pub fn capture_snapshot(top_n: usize) -> Result<MemorySnapshot, String> {
    let mut perf: PERFORMANCE_INFORMATION = unsafe { zeroed() };
    perf.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;

    let ok = unsafe { GetPerformanceInfo(&mut perf, perf.cb) };
    if ok == 0 {
        return Err("GetPerformanceInfo failed".to_string());
    }

    let page = perf.PageSize as u64;
    let total_phys = perf.PhysicalTotal as u64 * page;
    let avail_phys = perf.PhysicalAvailable as u64 * page;
    let used_phys = total_phys.saturating_sub(avail_phys);
    let used_pct = if total_phys > 0 {
        (used_phys as f64 / total_phys as f64) * 100.0
    } else {
        0.0
    };

    let commit_total = perf.CommitTotal as u64 * page;
    let commit_limit = perf.CommitLimit as u64 * page;
    let commit_peak = perf.CommitPeak as u64 * page;
    let commit_pct = if commit_limit > 0 {
        (commit_total as f64 / commit_limit as f64) * 100.0
    } else {
        0.0
    };

    let standby = winapi::query_standby_breakdown().unwrap_or_default();
    let standby_total = standby.total_standby_bytes();
    let free_zero = if standby.free_zero_bytes > 0 {
        standby.free_zero_bytes
    } else {
        avail_phys.saturating_sub(standby_total)
    };

    // Scan all running processes and aggregate by process name
    let (groups, sum_ws, sum_priv, compressed_bytes) = scan_process_groups()?;
    let mut top_processes: Vec<ProcessGroup> = if top_n == 0 {
        groups
    } else {
        groups.into_iter().take(top_n).collect()
    };

    // Query Efficiency Mode only for the displayed top groups (keeps overhead minimal)
    for g in &mut top_processes {
        if let Some(&first_pid) = g.pids.first() {
            g.eco_mode_active = winapi::is_process_efficiency_mode(first_pid);
        }
    }

    Ok(MemorySnapshot {
        page_size: page,
        total_physical_bytes: total_phys,
        available_physical_bytes: avail_phys,
        used_physical_bytes: used_phys,
        used_pct,
        commit_total_bytes: commit_total,
        commit_limit_bytes: commit_limit,
        commit_peak_bytes: commit_peak,
        commit_pct,
        kernel_paged_bytes: perf.KernelPaged as u64 * page,
        kernel_nonpaged_bytes: perf.KernelNonpaged as u64 * page,
        system_cache_bytes: perf.SystemCache as u64 * page,
        standby_total_bytes: standby_total,
        modified_bytes: standby.modified_bytes,
        free_zero_bytes: free_zero,
        compressed_bytes,
        process_count: perf.ProcessCount,
        handle_count: perf.HandleCount,
        thread_count: perf.ThreadCount,
        sum_process_working_set_bytes: sum_ws,
        sum_process_private_bytes: sum_priv,
        top_processes,
    })
}

/// Enumerates ALL processes via `NtQuerySystemInformation(SystemProcessInformation)`
/// and returns them grouped by executable name, sorted descending by Task Manager RAM (`display_ram_bytes`).
pub fn scan_process_groups() -> Result<(Vec<ProcessGroup>, u64, u64, u64), String> {
    let procs = winapi::query_all_processes()?;

    let mut map: HashMap<String, ProcessGroup> = HashMap::new();
    let mut sum_ws: u64 = 0;
    let mut sum_priv: u64 = 0;
    let mut compressed_bytes: u64 = 0;

    for p in procs {
        sum_ws += p.working_set_bytes;
        sum_priv += p.private_bytes;

        if p.name.eq_ignore_ascii_case("MemCompression")
            || p.name.eq_ignore_ascii_case("Memory Compression")
        {
            compressed_bytes += p.working_set_bytes;
        }

        let key = p.name.to_lowercase();
        let group = map.entry(key).or_insert_with(|| ProcessGroup {
            name: p.name,
            count: 0,
            working_set_bytes: 0,
            private_working_set_bytes: 0,
            display_ram_bytes: 0,
            private_bytes: 0,
            pids: Vec::new(),
            eco_mode_active: false,
        });
        group.count += 1;
        group.working_set_bytes += p.working_set_bytes;
        group.private_working_set_bytes += p.private_working_set_bytes;
        group.private_bytes += p.private_bytes;
        group.pids.push(p.pid);
    }

    let mut groups: Vec<ProcessGroup> = map
        .into_values()
        .map(|mut g| {
            // Task Manager shows Private Working Set for user apps, while kernel pseudo-processes
            // like `Memory Compression` report 0 private WS and store compressed pages in Working Set.
            g.display_ram_bytes = if g.private_working_set_bytes > 0 {
                g.private_working_set_bytes
            } else {
                g.working_set_bytes
            };
            g
        })
        .collect();
    groups.sort_by(|a, b| b.display_ram_bytes.cmp(&a.display_ram_bytes));
    Ok((groups, sum_ws, sum_priv, compressed_bytes))
}

/// Generates human-readable health warnings based on real Windows memory thresholds.
pub fn diagnose_findings(s: &MemorySnapshot) -> Vec<(&'static str, String)> {
    let mut findings = Vec::new();
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;

    // 1. Non-Paged Pool check: kernel/driver memory that can NEVER be paged to disk.
    let nonpaged_threshold = (s.total_physical_bytes / 20).max(700 * MB);
    if s.kernel_nonpaged_bytes > nonpaged_threshold {
        findings.push((
            "HIGH",
            format!(
                "Locked driver memory is high ({}; normal is 300-600 MB). Extra VPNs, antivirus tools, or hardware utilities lock this RAM permanently.",
                format::fmt_bytes(s.kernel_nonpaged_bytes)
            ),
        ));
    }

    // 2. Commit over physical RAM check
    if s.commit_total_bytes > s.total_physical_bytes {
        findings.push((
            "WARN",
            format!(
                "Open apps have reserved more memory ({}) than your physical RAM ({}), forcing Windows to squeeze and swap data to disk.",
                format::fmt_bytes(s.commit_total_bytes),
                format::fmt_bytes(s.total_physical_bytes)
            ),
        ));
    }

    // 3. Heavy Memory Compression check
    if s.compressed_bytes > 1024 * MB {
        findings.push((
            "WARN",
            format!(
                "Windows is squeezing {} of app memory to make extra room — a sign your RAM has been busy for a while.",
                format::fmt_bytes(s.compressed_bytes)
            ),
        ));
    }

    // 4. High process count check
    if s.process_count > 260 {
        findings.push((
            "INFO",
            format!(
                "{} background tasks are running right now. Check 'Apps at Boot' and 'Hidden Helpers' to quiet unused ones.",
                s.process_count
            ),
        ));
    }

    // 5. Low available RAM check
    if s.available_physical_bytes < 2 * GB {
        findings.push((
            "HIGH",
            format!(
                "Only {} of free RAM left. Close heavy browser tabs or click 'Quick Clean RAM'.",
                format::fmt_bytes(s.available_physical_bytes)
            ),
        ));
    }

    if findings.is_empty() {
        findings.push((
            "OK",
            "Everything looks healthy! You have plenty of breathing room — no cleanup needed right now."
                .to_string(),
        ));
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_stats_and_snapshot_work_readonly() {
        let q = capture_quick_stats().expect("quick stats");
        assert!(q.total_physical_bytes > 0);
        let snap = capture_snapshot(10).expect("full snapshot");
        assert!(snap.total_physical_bytes > 0);
        assert!(!snap.top_processes.is_empty());
    }
}
