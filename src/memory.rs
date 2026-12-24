//! Memory snapshot and per-program totals.
//!
//! Two depths of reading:
//! - [`capture_quick_stats`]: one kernel call, about five microseconds. The watchdog's heartbeat.
//! - [`capture_snapshot`]: every process and the cache lists too. Only while the window is open.
//!
//! [`Breakdown`] is what the screen draws: every byte of installed memory in exactly one place.

use std::collections::HashMap;
use std::mem::{size_of, zeroed};

use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};

use crate::winapi;

pub const GB: u64 = 1024 * 1024 * 1024;
pub const MB: u64 = 1024 * 1024;

/// The machine-wide figures Windows hands out in one call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuickMemoryStats {
    pub page_size: u64,
    pub total_physical_bytes: u64,
    /// Memory apps can have right now: truly free pages plus the cache, which Windows gives up
    /// the moment something needs it.
    pub available_physical_bytes: u64,
    pub used_physical_bytes: u64,
    /// "Commit": all memory promised to apps. When this reaches the limit (memory plus page
    /// file), apps start failing, however much memory looks available.
    pub commit_total_bytes: u64,
    pub commit_limit_bytes: u64,
}

impl QuickMemoryStats {
    pub fn used_pct(&self) -> f64 {
        percent(self.used_physical_bytes, self.total_physical_bytes)
    }

    pub fn pressure(&self) -> Pressure {
        Pressure::of(
            self.available_physical_bytes,
            self.total_physical_bytes,
            percent(self.commit_total_bytes, self.commit_limit_bytes),
        )
    }
}

fn percent(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { part as f64 / whole as f64 * 100.0 }
}

/// One verdict for the window, the tray icon and the notification, so they never disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    Fine,
    Tight,
    Low,
}

impl Pressure {
    /// The limits follow what a person notices: under a tenth of memory available Windows starts
    /// moving apps to disk, and past nine tenths of commit apps start failing to open.
    fn of(available: u64, total: u64, commit_pct: f64) -> Self {
        let available_pct = percent(available, total);
        if available_pct < 10.0 || commit_pct > 92.0 {
            Pressure::Low
        } else if available_pct < 20.0 || commit_pct > 82.0 {
            Pressure::Tight
        } else {
            Pressure::Fine
        }
    }
}

fn read_performance_info() -> Result<PERFORMANCE_INFORMATION, String> {
    let mut perf: PERFORMANCE_INFORMATION = unsafe { zeroed() };
    perf.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;
    if unsafe { GetPerformanceInfo(&mut perf, perf.cb) } == 0 {
        return Err("Windows did not return its memory figures".to_string());
    }
    Ok(perf)
}

fn quick_from(perf: &PERFORMANCE_INFORMATION) -> QuickMemoryStats {
    let page = perf.PageSize as u64;
    let total = perf.PhysicalTotal as u64 * page;
    let available = perf.PhysicalAvailable as u64 * page;
    QuickMemoryStats {
        page_size: page,
        total_physical_bytes: total,
        available_physical_bytes: available,
        used_physical_bytes: total.saturating_sub(available),
        commit_total_bytes: perf.CommitTotal as u64 * page,
        commit_limit_bytes: perf.CommitLimit as u64 * page,
    }
}

/// The machine-wide figures only: no process list, no cache lists.
pub fn capture_quick_stats() -> Result<QuickMemoryStats, String> {
    read_performance_info().map(|p| quick_from(&p))
}

/// Everything about memory at one moment.
#[derive(Debug, Clone)]
pub struct MemorySnapshot {
    pub quick: QuickMemoryStats,
    pub kernel_nonpaged_bytes: u64,
    /// The cache lists, or why Windows would not say. Never a made-up zero.
    pub lists: Result<CacheLists, String>,
    pub compressed_bytes: u64,
    /// Every program, biggest first.
    pub groups: Vec<ProcessGroup>,
}

/// Pages that belong to no process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheLists {
    pub standby_bytes: u64,
    pub modified_bytes: u64,
    pub free_bytes: u64,
}

/// All processes of one program (35 `brave.exe` become one).
#[derive(Debug, Clone)]
pub struct ProcessGroup {
    /// The file name as Windows reports it.
    pub name: String,
    /// The same in lowercase: the key used everywhere to look this program up.
    pub key: String,
    /// The "Memory" number Task Manager shows: what only this program uses.
    pub ram_bytes: u64,
    /// Memory promised to it, including the part that sits in the page file.
    pub commit_bytes: u64,
    pub pids: Vec<u32>,
}

impl ProcessGroup {
    #[cfg(any(test, feature = "demo"))]
    pub fn for_test(name: &str, pids: Vec<u32>, ram_bytes: u64) -> Self {
        Self { name: name.into(), key: name.to_lowercase(), ram_bytes, commit_bytes: ram_bytes * 5 / 4, pids }
    }

    pub fn is_compression_store(&self) -> bool {
        matches!(self.key.as_str(), "memcompression" | "memory compression")
    }
}

/// Reads everything: machine totals, cache lists and all processes.
pub fn capture_snapshot() -> Result<MemorySnapshot, String> {
    let perf = read_performance_info()?;
    let page = perf.PageSize as u64;
    let lists = winapi::query_standby_breakdown().map(|s| CacheLists {
        standby_bytes: s.total_standby_bytes(),
        modified_bytes: s.modified_bytes,
        free_bytes: s.free_zero_bytes,
    });
    let groups = scan_process_groups()?;
    Ok(MemorySnapshot {
        quick: quick_from(&perf),
        kernel_nonpaged_bytes: perf.KernelNonpaged as u64 * page,
        lists,
        compressed_bytes: groups.iter().filter(|g| g.is_compression_store()).map(|g| g.ram_bytes).sum(),
        groups,
    })
}

/// Lists all processes grouped by program, biggest first.
pub fn scan_process_groups() -> Result<Vec<ProcessGroup>, String> {
    Ok(group_processes(winapi::query_all_processes()?))
}

fn group_processes(procs: Vec<winapi::KernelProcessMem>) -> Vec<ProcessGroup> {
    let mut groups: Vec<ProcessGroup> = Vec::with_capacity(160);
    // Processes of one program nearly always spell their name the same way, so the lowercase
    // copy is only made for the first of each spelling, not for all three hundred.
    let mut by_spelling: HashMap<String, usize> = HashMap::with_capacity(160);
    let mut by_key: HashMap<String, usize> = HashMap::with_capacity(160);

    for p in procs {
        let index = match by_spelling.get(&p.name) {
            Some(&i) => i,
            None => {
                let key = p.name.to_lowercase();
                let i = *by_key.entry(key.clone()).or_insert_with(|| {
                    groups.push(ProcessGroup {
                        name: p.name.clone(),
                        key,
                        ram_bytes: 0,
                        commit_bytes: 0,
                        pids: Vec::new(),
                    });
                    groups.len() - 1
                });
                by_spelling.insert(p.name, i);
                i
            }
        };
        let g = &mut groups[index];
        // Kernel helpers such as the compression store have no private pages; their whole working
        // set is the honest figure.
        g.ram_bytes += if p.private_working_set_bytes > 0 { p.private_working_set_bytes } else { p.working_set_bytes };
        g.commit_bytes += p.private_bytes;
        g.pids.push(p.pid);
    }
    groups.sort_by(|a, b| b.ram_bytes.cmp(&a.ram_bytes).then_with(|| a.key.cmp(&b.key)));
    groups
}

/// Installed memory split so that the parts add up to exactly the whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Breakdown {
    pub apps: u64,
    pub windows: u64,
    pub compressed: u64,
    /// In use, but no single program's: pages several programs share, graphics memory.
    pub shared: u64,
    /// Held by drivers and the Windows core, never moved to disk.
    pub drivers: u64,
    pub cache: u64,
    pub free: u64,
}

impl Breakdown {
    /// `is_windows` says whether a program belongs to Windows.
    pub fn of(s: &MemorySnapshot, is_windows: impl Fn(&ProcessGroup) -> bool) -> Self {
        let used = s.quick.used_physical_bytes;
        let available = s.quick.available_physical_bytes;
        let (mut apps, mut windows) = (0, 0);
        for g in s.groups.iter().filter(|g| !g.is_compression_store()) {
            if is_windows(g) { windows += g.ram_bytes } else { apps += g.ram_bytes }
        }
        let mut compressed = s.compressed_bytes;
        // The process list and the totals are read a moment apart. If the parts come out larger
        // than the whole, shrink them evenly instead of drawing past the end.
        let named = apps + windows + compressed;
        if named > used {
            let scale = |v: u64| (v as f64 * used as f64 / named as f64) as u64;
            (apps, windows, compressed) = (scale(apps), scale(windows), scale(compressed));
        }
        let free = s.lists.as_ref().map_or(0, |l| l.free_bytes).min(available);
        let rest = used - apps - windows - compressed;
        let drivers = s.kernel_nonpaged_bytes.min(rest);
        Self {
            apps,
            windows,
            compressed,
            shared: rest - drivers,
            drivers,
            cache: available - free,
            free,
        }
    }

    pub fn total(&self) -> u64 {
        self.apps + self.windows + self.compressed + self.shared + self.drivers + self.cache + self.free
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(name: &str, pid: u32, private: u64, whole: u64) -> winapi::KernelProcessMem {
        winapi::KernelProcessMem {
            pid,
            name: name.into(),
            working_set_bytes: whole,
            private_working_set_bytes: private,
            private_bytes: private,
            created: 0,
        }
    }

    #[test]
    fn a_real_snapshot_adds_up() {
        let s = capture_snapshot().expect("snapshot");
        assert!(s.quick.total_physical_bytes > 0 && s.groups.len() > 10);
        let b = Breakdown::of(&s, |_| false);
        assert_eq!(b.total(), s.quick.total_physical_bytes);
    }

    #[test]
    fn processes_group_by_program_whatever_the_spelling() {
        let g = group_processes(vec![
            process("Brave.exe", 1, 100, 300),
            process("brave.exe", 2, 50, 90),
            process("MemCompression", 3, 0, 400),
        ]);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].key.as_str(), g[0].ram_bytes), ("memcompression", 400));
        assert_eq!((g[1].ram_bytes, g[1].pids.len()), (150, 2));
    }

    #[test]
    fn parts_never_exceed_the_whole() {
        let mut s = MemorySnapshot {
            quick: QuickMemoryStats {
                page_size: 4096,
                total_physical_bytes: 1000,
                available_physical_bytes: 400,
                used_physical_bytes: 600,
                commit_total_bytes: 1,
                commit_limit_bytes: 2,
            },
            kernel_nonpaged_bytes: 0,
            lists: Ok(CacheLists { standby_bytes: 300, modified_bytes: 0, free_bytes: 5000 }),
            compressed_bytes: 100,
            groups: vec![ProcessGroup::for_test("a.exe", vec![1], 900), ProcessGroup::for_test("b.exe", vec![2], 300)],
        };
        let b = Breakdown::of(&s, |g| g.key == "b.exe");
        assert_eq!(b.total(), 1000);
        assert!(b.apps > b.windows && b.free == 400 && b.cache == 0);
        // Without the cache lists, everything available is drawn as one part and nothing is lost.
        s.lists = Err("no counters".into());
        let b = Breakdown::of(&s, |_| false);
        assert_eq!((b.cache, b.free, b.total()), (400, 0, 1000));
    }

    #[test]
    fn pressure_looks_at_commit_as_well_as_memory() {
        assert_eq!(Pressure::of(50, 100, 50.0), Pressure::Fine);
        assert_eq!(Pressure::of(15, 100, 50.0), Pressure::Tight);
        assert_eq!(Pressure::of(5, 100, 50.0), Pressure::Low);
        assert_eq!(Pressure::of(50, 100, 95.0), Pressure::Low, "plenty free, but apps would fail to open");
    }
}
