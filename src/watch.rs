//! Auto-Pilot: the quiet thread that keeps an eye on memory while RamIQ sits in the tray.
//!
//! Every five seconds it reads the machine-wide figures (one kernel call, about five
//! microseconds). Everything heavier hangs off that heartbeat and runs rarely:
//! - step in when available memory falls below the user's limit,
//! - keep the listed apps in Efficiency mode,
//! - remember one figure per minute for the 24 hour chart,
//! - look every five minutes for apps that only ever grow (a memory leak),
//! - ask the tray for a notification when memory runs low.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, MutexGuard,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{Local, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::config::AppConfig;
use crate::memory::{Pressure, QuickMemoryStats, GB, MB};
use crate::trim::{self, TrimOptions};
use crate::winapi::{KernelProcessMem, SendHandle};
use crate::{efficiency, format, memory, store, winapi};

const HEARTBEAT: Duration = Duration::from_secs(5);
const GROWTH_EVERY: Duration = Duration::from_secs(5 * 60);
const NOTIFY_EVERY: Duration = Duration::from_secs(30 * 60);
/// Longest wait between two cleans that did not help.
const MAX_BACKOFF: Duration = Duration::from_secs(30 * 60);
const DAY_MINUTES: usize = 24 * 60;
const MAX_LOG_LINES: usize = 200;
const MAX_LOG_BYTES: u64 = 256 * 1024;
const LOG_TIME: &str = "%Y-%m-%d %H:%M:%S";

/// One line of the activity log. Lines from older versions have no date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub at: Option<NaiveDateTime>,
    pub text: String,
}

impl LogLine {
    fn parse(line: &str) -> Self {
        if let Some((stamp, text)) = line.get(..19).zip(line.get(21..)) {
            if let Ok(at) = NaiveDateTime::parse_from_str(stamp, LOG_TIME) {
                return Self { at: Some(at), text: text.to_string() };
            }
        }
        Self { at: None, text: line.to_string() }
    }
}

/// Available memory at one minute of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaySample {
    /// Unix seconds.
    pub at: i64,
    pub available: u64,
}

/// The last 24 hours. Kept on disk while RamIQ is not running, so unlocking or restarting does
/// not empty the chart.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Day {
    pub samples: VecDeque<DaySample>,
    /// When Auto-Pilot stepped in.
    pub cleans: VecDeque<i64>,
}

impl Day {
    fn add(&mut self, sample: DaySample) {
        self.samples.push_back(sample);
        self.forget_before(sample.at - DAY_MINUTES as i64 * 60);
    }

    fn forget_before(&mut self, oldest: i64) {
        while self.samples.front().is_some_and(|s| s.at < oldest) {
            self.samples.pop_front();
        }
        while self.cleans.front().is_some_and(|c| *c < oldest) {
            self.cleans.pop_front();
        }
    }
}

/// An app whose memory has only gone up for hours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Growth {
    /// Lowercase program name.
    pub key: String,
    pub from_bytes: u64,
    pub to_bytes: u64,
    pub minutes: u32,
}

/// State shared by the window, the tray and the Auto-Pilot thread.
pub struct WatchShared {
    pub config: AppConfig,
    pub logs: VecDeque<LogLine>,
    pub quick: Option<QuickMemoryStats>,
    pub day: Day,
    pub growing: Vec<Growth>,
    /// Text for a Windows notification. The tray thread takes it and shows it.
    pub notice: Option<String>,
    /// Something the user must see once a window is open (damaged settings, no tray icon).
    pub warning: Option<String>,
    /// False until the tray icon exists. Without it a closed window could never be reopened.
    pub tray_ready: bool,
    /// Wakes the tray thread, so it redraws now and not at its next look.
    pub nudge: Option<SendHandle>,
    log_file: Option<PathBuf>,
}

impl WatchShared {
    pub fn new(config: AppConfig) -> Self {
        Self {
            config,
            logs: VecDeque::new(),
            quick: None,
            day: Day::default(),
            growing: Vec::new(),
            notice: None,
            warning: None,
            tray_ready: false,
            nudge: None,
            log_file: None,
        }
    }

    /// Connects the log and the 24 hour chart to their files and reads what is there.
    pub fn open_files(&mut self) -> Result<(), String> {
        let dir = store::data_dir()?;
        let log = dir.join("watch.log");
        shorten_log(&log)?;
        if let Ok(raw) = fs::read_to_string(&log) {
            let lines: Vec<&str> = raw.lines().collect();
            let skip = lines.len().saturating_sub(MAX_LOG_LINES);
            self.logs = lines[skip..].iter().map(|l| LogLine::parse(l)).collect();
        }
        self.log_file = Some(log);
        // Only a chart: if the file is missing or damaged, a new day simply starts.
        if let Some(mut day) = fs::read_to_string(dir.join("day.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<Day>(&raw).ok())
        {
            day.forget_before(Utc::now().timestamp() - DAY_MINUTES as i64 * 60);
            self.day = day;
        }
        Ok(())
    }

    pub fn push_log(&mut self, text: impl Into<String>) {
        let line = LogLine { at: Some(Local::now().naive_local()), text: text.into() };
        if let Some(path) = &self.log_file {
            let stamp = Local::now().format(LOG_TIME);
            let written = OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut f| writeln!(f, "{stamp}  {}", line.text));
            if let Err(e) = written {
                self.warning = Some(format!("The activity log could not be written: {e}"));
                self.log_file = None; // say it once, not every few minutes
            }
        }
        self.logs.push_back(line);
        if self.logs.len() > MAX_LOG_LINES {
            self.logs.pop_front();
        }
    }

    /// Makes the tray show a change right away.
    pub fn poke_tray(&self) {
        if let Some(ev) = self.nudge {
            winapi::set_event(ev);
        }
    }
}

/// Locks the shared state. A thread that panicked while holding it left nothing half done that
/// matters here, so the state stays usable instead of taking the other threads down too.
pub fn lock(shared: &Mutex<WatchShared>) -> MutexGuard<'_, WatchShared> {
    shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps the newest quarter of a log that has grown too large.
fn shorten_log(path: &Path) -> Result<(), String> {
    let too_big = fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
    if !too_big {
        return Ok(());
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let lines: Vec<&str> = raw.lines().collect();
    let keep = &lines[lines.len() - lines.len() / 4..];
    store::write_atomic(path, &(keep.join("\n") + "\n"))
}

/// Starts Auto-Pilot. `unpark()` the returned thread after setting `stop` and it ends at once,
/// giving back every app it had slowed down.
pub fn spawn_watchdog_thread(shared: Arc<Mutex<WatchShared>>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("ramiq-watch".into())
        .spawn(move || {
            let mut pilot = Pilot::default();
            while !stop.load(Ordering::SeqCst) {
                pilot.beat(&shared);
                // Sleeps five seconds or until someone unparks this thread.
                thread::park_timeout(HEARTBEAT);
            }
            efficiency::release_all();
            let day = lock(&shared).day.clone();
            if let (Ok(dir), Ok(json)) = (store::data_dir(), serde_json::to_string(&day)) {
                // Losing the chart is not worth holding up the exit for.
                let _ = store::write_atomic(&dir.join("day.json"), &json);
            }
        })
        .expect("Windows can start a thread")
}

/// What Auto-Pilot remembers between two heartbeats.
#[derive(Default)]
struct Pilot {
    last_check: Option<Instant>,
    /// The list the last Efficiency mode check worked with, so an edit takes effect at once.
    last_eco: Vec<String>,
    last_clean: Option<Instant>,
    /// Cleans in a row after which memory was still short.
    misses: u32,
    last_minute: Option<i64>,
    last_growth: Option<Instant>,
    growth: GrowthBook,
    last_notice: Option<Instant>,
    was_low: bool,
    last_problem: Option<(String, Instant)>,
}

/// What to do about memory at one check.
#[derive(Debug, PartialEq)]
enum Step {
    Nothing,
    /// Available memory is under the limit.
    Clean { trim_all: bool, targets: Vec<String>, kernel: bool },
    /// Look at the cache lists and empty them if the guard's conditions hold.
    CheckCache,
}

/// Decides without doing, so every rule can be tested.
fn decide(cfg: &AppConfig, available: u64, is_admin: bool, rested: bool) -> Step {
    if !cfg.watchdog_enabled || !rested {
        return Step::Nothing;
    }
    let targets = cfg.parsed_targets();
    let kernel = cfg.purge_standby && is_admin;
    let short = available < (cfg.min_free_gb.max(0.0) as f64 * GB as f64) as u64;
    if short && (kernel || cfg.auto_shrink_background || !targets.is_empty()) {
        return Step::Clean { trim_all: cfg.auto_shrink_background, targets, kernel };
    }
    if cfg.standby_guard_enabled && is_admin { Step::CheckCache } else { Step::Nothing }
}

/// How long to rest after a clean: the user's setting, doubled for every clean that did not help.
/// Trimming the same apps every two minutes only makes the PC slower.
fn rest_after(cooldown_sec: u64, misses: u32) -> Duration {
    let base = Duration::from_secs(cooldown_sec.max(30));
    base.saturating_mul(1 << misses.min(6)).min(MAX_BACKOFF.max(base))
}

impl Pilot {
    fn beat(&mut self, shared: &Mutex<WatchShared>) {
        let quick = match memory::capture_quick_stats() {
            Ok(q) => q,
            Err(e) => return self.problem(shared, e),
        };
        let cfg = {
            let mut g = lock(shared);
            g.quick = Some(quick);
            let now = Utc::now().timestamp();
            if self.last_minute != Some(now / 60) {
                self.last_minute = Some(now / 60);
                g.day.add(DaySample { at: now, available: quick.available_physical_bytes });
            }
            g.config.clone()
        };

        self.watch_pressure(shared, &cfg, &quick);
        if self.last_growth.is_none_or(|t| t.elapsed() >= GROWTH_EVERY) {
            self.last_growth = Some(Instant::now());
            if let Ok(procs) = winapi::query_all_processes() {
                lock(shared).growing = self.growth.observe(&procs);
            }
        }

        // Efficiency mode.
        let eco = if cfg.watchdog_enabled { cfg.parsed_eco_targets() } else { Vec::new() };
        let due = self.last_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(cfg.interval_sec.max(5)));
        if due || eco != self.last_eco {
            if let Err(e) = efficiency::sync_list(&eco) {
                self.problem(shared, e);
            }
            self.last_eco = eco;
        } else {
            efficiency::release_foreground();
        }

        // Memory.
        if quick.available_physical_bytes as f64 >= cfg.min_free_gb as f64 * GB as f64 {
            self.misses = 0;
        }
        if !due {
            return;
        }
        self.last_check = Some(Instant::now());
        let rested = self.last_clean.is_none_or(|t| t.elapsed() >= rest_after(cfg.cooldown_sec, self.misses));
        match decide(&cfg, quick.available_physical_bytes, winapi::is_admin(), rested) {
            Step::Nothing => {}
            Step::Clean { trim_all, targets, kernel } => {
                let limit = cfg.min_free_gb as f64;
                let opts = TrimOptions {
                    shrink_background_apps: trim_all,
                    processes: if trim_all { Vec::new() } else { targets },
                    combine_pages: kernel,
                    flush_modified: false,
                    flush_file_cache: false,
                    standby: kernel,
                    low_priority_standby_only: true,
                    min_free_gb: Some(limit),
                    skip_foreground: true,
                };
                self.clean(shared, &opts, &format!("Under {limit:.1} GB"));
            }
            Step::CheckCache => match winapi::query_standby_breakdown() {
                Ok(lists) => {
                    let cache = lists.total_standby_bytes() / MB;
                    let free = lists.free_zero_bytes / MB;
                    if cache >= cfg.standby_guard_mb as u64 && free < cfg.standby_min_free_mb as u64 {
                        self.clean(shared, &TrimOptions::cache_only(), "Cache guard");
                    }
                }
                Err(e) => self.problem(shared, e),
            },
        }
    }

    fn clean(&mut self, shared: &Mutex<WatchShared>, opts: &TrimOptions, why: &str) {
        let result = trim::run_trim(opts);
        // The rest period starts after any attempt. A clean that fails would otherwise be
        // repeated at every single check.
        self.last_clean = Some(Instant::now());
        self.misses += 1; // back to zero at the first beat with enough memory
        match result {
            Ok(out) if out.skipped_healthy => {}
            Ok(out) => {
                let mut g = lock(shared);
                g.day.cleans.push_back(Utc::now().timestamp());
                g.push_log(format!("{why}: {}", out.summary()));
            }
            Err(e) => self.problem(shared, format!("{why}: {e}")),
        }
    }

    /// Logs a problem once an hour at most, however often it happens.
    fn problem(&mut self, shared: &Mutex<WatchShared>, text: String) {
        let known = self
            .last_problem
            .as_ref()
            .is_some_and(|(last, at)| *last == text && at.elapsed() < Duration::from_secs(3600));
        if !known {
            lock(shared).push_log(text.clone());
            self.last_problem = Some((text, Instant::now()));
        }
    }

    fn watch_pressure(&mut self, shared: &Mutex<WatchShared>, cfg: &AppConfig, quick: &QuickMemoryStats) {
        let low = quick.pressure() == Pressure::Low;
        let news = low && !self.was_low;
        self.was_low = low;
        let quiet = self.last_notice.is_some_and(|t| t.elapsed() < NOTIFY_EVERY);
        if !news || !cfg.notify_low_memory || quiet {
            return;
        }
        self.last_notice = Some(Instant::now());
        let mut g = lock(shared);
        g.notice = Some(low_memory_text(quick, memory::scan_process_groups().ok().as_deref()));
        g.poke_tray();
    }
}

fn low_memory_text(quick: &QuickMemoryStats, groups: Option<&[memory::ProcessGroup]>) -> String {
    let left = format!("{} available.", format::fmt_bytes(quick.available_physical_bytes));
    let biggest = groups
        .and_then(|g| g.iter().find(|g| !g.is_compression_store() && !crate::apps::is_protected_name(&g.name)));
    match biggest {
        Some(g) => format!(
            "{left} The biggest app is {} with {}.",
            g.name.strip_suffix(".exe").unwrap_or(&g.name),
            format::fmt_bytes(g.ram_bytes)
        ),
        None => left,
    }
}

/// Follows every process for hours to find those that only grow.
#[derive(Default)]
struct GrowthBook {
    /// Private memory of each process every five minutes, oldest first.
    series: HashMap<(u32, i64), (String, VecDeque<u64>)>,
}

/// Two hours of samples before anything is called a leak; six hours are kept.
const GROWTH_MIN: usize = 25;
const GROWTH_MAX: usize = 73;

impl GrowthBook {
    fn observe(&mut self, procs: &[KernelProcessMem]) -> Vec<Growth> {
        let mut next = HashMap::with_capacity(procs.len());
        let mut by_app: HashMap<String, Growth> = HashMap::new();
        for p in procs {
            let id = (p.pid, p.created);
            let (key, mut values) =
                self.series.remove(&id).unwrap_or_else(|| (p.name.to_lowercase(), VecDeque::new()));
            values.push_back(p.private_bytes);
            if values.len() > GROWTH_MAX {
                values.pop_front();
            }
            if is_leaking(&values) {
                let minutes = (values.len() as u32 - 1) * 5;
                let g = by_app.entry(key.clone()).or_insert(Growth { key: key.clone(), from_bytes: 0, to_bytes: 0, minutes });
                g.from_bytes += values[0];
                g.to_bytes += p.private_bytes;
                g.minutes = g.minutes.min(minutes);
            }
            next.insert(id, (key, values));
        }
        self.series = next; // processes that ended are dropped with the old map
        let mut out: Vec<Growth> = by_app.into_values().collect();
        out.sort_by_key(|g| std::cmp::Reverse(g.to_bytes - g.from_bytes));
        out
    }
}

/// At least 500 MB and half as much again as at the start, and hardly ever going down.
fn is_leaking(values: &VecDeque<u64>) -> bool {
    if values.len() < GROWTH_MIN {
        return false;
    }
    let (first, last) = (values[0], values[values.len() - 1]);
    if last < first + 500 * MB || last < first + first / 2 {
        return false;
    }
    // A leak never gives memory back. Dips over 3% mean the app does clean up after itself.
    let dips = values.iter().zip(values.iter().skip(1)).filter(|(a, b)| **b < **a - **a / 33).count();
    let half = values[values.len() / 2];
    dips * 20 <= values.len() && last > half + (last - first) / 5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> AppConfig {
        AppConfig { min_free_gb: 2.0, purge_standby: true, ..AppConfig::default() }
    }

    #[test]
    fn auto_pilot_leaves_a_healthy_pc_alone() {
        assert_eq!(decide(&cfg(), 3 * GB, true, true), Step::Nothing);
        assert_eq!(decide(&cfg(), GB, false, true), Step::Nothing, "no admin and nothing to trim");
        assert_eq!(decide(&cfg(), GB, true, false), Step::Nothing, "still resting");
        let off = AppConfig { watchdog_enabled: false, auto_shrink_background: true, ..cfg() };
        assert_eq!(decide(&off, GB, true, true), Step::Nothing);
    }

    #[test]
    fn page_merging_follows_the_cache_switch() {
        assert_eq!(
            decide(&cfg(), GB, true, true),
            Step::Clean { trim_all: false, targets: vec![], kernel: true }
        );
        let trim_only = AppConfig { purge_standby: false, trim_targets_csv: "Discord".into(), ..cfg() };
        assert_eq!(
            decide(&trim_only, GB, true, true),
            Step::Clean { trim_all: false, targets: vec!["Discord".into()], kernel: false }
        );
    }

    #[test]
    fn the_cache_guard_only_runs_while_memory_is_fine() {
        let guard = AppConfig { standby_guard_enabled: true, ..cfg() };
        assert_eq!(decide(&guard, 3 * GB, true, true), Step::CheckCache);
        assert_eq!(decide(&guard, 3 * GB, false, true), Step::Nothing);
    }

    #[test]
    fn cleans_that_do_not_help_get_rarer() {
        assert_eq!(rest_after(120, 0), Duration::from_secs(120));
        assert_eq!(rest_after(120, 2), Duration::from_secs(480));
        assert_eq!(rest_after(120, 40), MAX_BACKOFF);
        assert_eq!(rest_after(7200, 3), Duration::from_secs(7200), "a longer setting is respected");
        assert_eq!(rest_after(1, 0), Duration::from_secs(30));
    }

    #[test]
    fn a_leak_is_steady_growth_and_not_a_big_app() {
        let leak: VecDeque<u64> = (0..30).map(|i| 400 * MB + i * 25 * MB).collect();
        assert!(is_leaking(&leak));
        let short: VecDeque<u64> = leak.iter().take(10).copied().collect();
        assert!(!is_leaking(&short), "too early to tell");
        let steady: VecDeque<u64> = (0..30).map(|i| 3 * GB + (i % 3) * 40 * MB).collect();
        assert!(!is_leaking(&steady));
        // Opened a big file once and then stayed level.
        let jump: VecDeque<u64> = (0..30).map(|i| if i < 3 { 400 * MB } else { 1400 * MB }).collect();
        assert!(!is_leaking(&jump));
        // Goes up and down, like a browser.
        let saw: VecDeque<u64> = (0..30).map(|i| 400 * MB + i * 25 * MB - (i % 4) * 90 * MB.min(80 * MB)).collect();
        assert!(!is_leaking(&saw));
    }

    #[test]
    fn growth_is_added_up_per_app_and_forgets_ended_processes() {
        let mut book = GrowthBook::default();
        let proc = |pid, i: u64| KernelProcessMem {
            pid,
            name: "Leaky.exe".into(),
            working_set_bytes: 0,
            private_working_set_bytes: 0,
            private_bytes: 300 * MB + i * 30 * MB,
            created: 1,
        };
        let mut found = Vec::new();
        for i in 0..30 {
            found = book.observe(&[proc(1, i), proc(2, i)]);
        }
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].key.as_str(), found[0].from_bytes), ("leaky.exe", 600 * MB));
        assert!(book.observe(&[]).is_empty() && book.series.is_empty());
    }

    #[test]
    fn the_day_keeps_exactly_24_hours() {
        let mut day = Day::default();
        day.cleans.push_back(0);
        for m in 0..2000i64 {
            day.add(DaySample { at: m * 60, available: 1 });
        }
        assert_eq!(day.samples.len(), DAY_MINUTES + 1);
        assert!(day.cleans.is_empty());
    }

    #[test]
    fn log_lines_from_old_versions_still_show() {
        assert_eq!(LogLine::parse("[10:11:12] Hello").at, None);
        let new = LogLine::parse("2026-12-25 10:11:12  Hello");
        assert_eq!(new.text, "Hello");
        assert!(new.at.is_some());
        assert_eq!(LogLine::parse("\u{0C95}\u{0CA8}\u{0CCD}\u{0CA8}\u{0CA1}\u{0C95}\u{0CA8}\u{0CCD}").at, None);
    }

    #[test]
    fn a_long_log_is_shortened_from_the_front() {
        let path = store::test_dir("watch").join("watch.log");
        let line = "x".repeat(1000);
        let text: String = (0..400).map(|i| format!("{i} {line}\n")).collect();
        fs::write(&path, text).unwrap();
        shorten_log(&path).unwrap();
        let left = fs::read_to_string(&path).unwrap();
        assert!(left.starts_with("300 ") && left.lines().count() == 100);
    }
}
