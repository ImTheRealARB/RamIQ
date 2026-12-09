//! RamIQ desktop UI (`eframe`/`egui`).
//!
//! Threading model:
//! - The UI thread only draws. It never enumerates processes or touches the registry.
//! - A **live sampler** thread takes a `MemorySnapshot` when the UI asks (every 2 s while the
//!   window exists) and wakes the UI with `request_repaint`. When the window is closed to the
//!   tray, the whole app (and this thread) is dropped, so nothing samples in the background
//!   except the lightweight watchdog in `watch.rs`.
//! - Heavy scans and every system mutation run on one-shot **worker** threads and report back
//!   over an `mpsc` channel (`BgResult`), so a slow Win32 call can never freeze a frame.

mod chrome;
mod icons;
mod theme;
mod views;
mod widgets;

use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender, SyncSender, TrySendError},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Margin, ViewportCommand};

use crate::audit::AuditReport;
use crate::config::{self, AppConfig};
use crate::memory::MemorySnapshot;
use crate::services::ServiceInfo;
use crate::startup::StartupItem;
use crate::trim::{self, TrimOptions, TrimOutcome};
use crate::undo::UndoEntry;
use crate::watch::WatchShared;
use crate::{audit, memory, services, startup, undo, watch, winapi};

use icons::Icon;
use theme::{sp, ThemeMode};

/// How often the open window refreshes live memory figures.
pub(crate) const LIVE_INTERVAL: Duration = Duration::from_secs(2);
/// Samples kept for the Home chart (60 x 2 s = 2 minutes).
pub(crate) const HISTORY_LEN: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Home,
    Startup,
    Services,
    AutoPilot,
    Tuning,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessSort {
    Ram,
    Commit,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupFilter {
    All,
    AutoStarting,
    StoreApps,
}

pub(crate) struct Toast {
    pub message: String,
    pub is_error: bool,
    pub created: Instant,
}

/// Messages sent from one-shot worker threads back to the UI thread.
pub(crate) enum BgResult {
    FullScan {
        snapshot: Result<MemorySnapshot, String>,
        audit_report: Option<AuditReport>,
        startup_items: Vec<StartupItem>,
        third_party_services: Result<Vec<ServiceInfo>, String>,
        undo_entries: Result<Vec<UndoEntry>, String>,
        startup_task_installed: bool,
        toast_on_done: Option<String>,
    },
    QuickClean(Result<TrimOutcome, String>),
    ActionDone {
        result: Result<String, String>,
        refresh_full: bool,
        refresh_memory_only: bool,
    },
}

/// The result of the last clean, kept briefly so Home can show before/after.
pub(crate) struct CleanResult {
    pub outcome: TrimOutcome,
    pub at: Instant,
}

/// Handle to the live sampler thread.
struct LiveSampler {
    request: SyncSender<()>,
    results: Receiver<Result<MemorySnapshot, String>>,
    in_flight: bool,
}

impl LiveSampler {
    fn spawn(ctx: egui::Context) -> Self {
        // Capacity 1: at most one request is queued, so a slow scan can never pile up work.
        let (req_tx, req_rx) = mpsc::sync_channel::<()>(1);
        let (res_tx, res_rx) = mpsc::channel();
        thread::Builder::new()
            .name("ramiq-live".into())
            .spawn(move || {
                // Ends when the UI drops `request` (window closed): recv() then returns Err.
                while req_rx.recv().is_ok() {
                    let snap = memory::capture_snapshot(HISTORY_LEN);
                    if res_tx.send(snap).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("spawning the live sampler thread");
        Self { request: req_tx, results: res_rx, in_flight: false }
    }
}

pub struct RamIQApp {
    pub(crate) tab: Tab,
    pub(crate) is_admin: bool,
    pub(crate) shared: Arc<Mutex<WatchShared>>,
    pub(crate) quit_flag: Arc<AtomicBool>,
    /// Set by the hide button so the next close parks the app in the tray instead of quitting.
    hide_requested: bool,

    bg_tx: Sender<BgResult>,
    bg_rx: Receiver<BgResult>,
    pub(crate) busy_label: Option<String>,
    live: Option<LiveSampler>,

    // Data shown by the views. The snapshot sits behind `Arc` so a frame can hold it while
    // calling `&mut self` methods, without cloning 60 process groups every frame.
    pub(crate) snapshot: Option<Arc<MemorySnapshot>>,
    pub(crate) audit_report: Option<AuditReport>,
    pub(crate) startup_items: Vec<StartupItem>,
    pub(crate) third_party_services: Vec<ServiceInfo>,
    pub(crate) undo_entries: Vec<UndoEntry>,
    pub(crate) startup_task_installed: bool,
    last_live_request: Option<Instant>,
    /// "In use" bytes over the last two minutes, oldest first.
    pub(crate) in_use_history: VecDeque<u64>,
    pub(crate) last_clean: Option<CleanResult>,

    // Editable UI state.
    pub(crate) active_theme: ThemeMode,
    pub(crate) config_draft: AppConfig,
    pub(crate) proc_search: String,
    pub(crate) proc_sort: ProcessSort,
    pub(crate) startup_search: String,
    pub(crate) startup_filter: StartupFilter,
    pub(crate) service_search: String,
    pub(crate) service_running_only: bool,
    pub(crate) pf_drive: String,
    pub(crate) pf_initial_mb: u32,
    pub(crate) pf_max_mb: u32,
    pub(crate) wsl_cap_gb: u32,
    pub(crate) show_all_findings: bool,
    pub(crate) show_advanced_autopilot: bool,
    pub(crate) toast: Option<Toast>,
}

impl RamIQApp {
    /// Builds the app for a freshly opened window and starts the first scan.
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Mutex<WatchShared>>, quit_flag: Arc<AtomicBool>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let mut app = Self::with_state(shared, quit_flag, winapi::is_admin());
        theme::apply_theme(&cc.egui_ctx, &app.active_theme.palette());
        app.live = Some(LiveSampler::spawn(cc.egui_ctx.clone()));
        app.spawn_full_scan(false);
        app
    }

    fn with_state(shared: Arc<Mutex<WatchShared>>, quit_flag: Arc<AtomicBool>, is_admin: bool) -> Self {
        let config_draft = shared.lock().map(|g| g.config.clone()).unwrap_or_default();
        let active_theme = ThemeMode::from_key(&config_draft.theme);
        let (bg_tx, bg_rx) = mpsc::channel();
        Self {
            tab: Tab::Home,
            is_admin,
            shared,
            quit_flag,
            hide_requested: false,
            bg_tx,
            bg_rx,
            busy_label: None,
            live: None,
            snapshot: None,
            audit_report: None,
            startup_items: Vec::new(),
            third_party_services: Vec::new(),
            undo_entries: Vec::new(),
            startup_task_installed: false,
            last_live_request: None,
            in_use_history: VecDeque::with_capacity(HISTORY_LEN),
            last_clean: None,
            active_theme,
            config_draft,
            proc_search: String::new(),
            proc_sort: ProcessSort::Ram,
            startup_search: String::new(),
            startup_filter: StartupFilter::All,
            service_search: String::new(),
            service_running_only: true,
            pf_drive: "C:".to_string(),
            pf_initial_mb: 4096,
            pf_max_mb: 16384,
            wsl_cap_gb: 4,
            show_all_findings: false,
            show_advanced_autopilot: false,
            toast: None,
        }
    }

    /// Headless constructor for tests: a real snapshot, no threads.
    #[cfg(test)]
    pub(crate) fn new_for_test(theme: ThemeMode, is_admin: bool, compact: bool) -> Self {
        let mut cfg = AppConfig::default();
        cfg.theme = theme.key().to_string();
        cfg.sidebar_compact = compact;
        let shared = Arc::new(Mutex::new(WatchShared::new(cfg)));
        let mut app = Self::with_state(shared, Arc::new(AtomicBool::new(false)), is_admin);
        let snap = memory::capture_snapshot(HISTORY_LEN).expect("snapshot in test");
        let base = snap.used_physical_bytes;
        for i in 0..HISTORY_LEN as u64 {
            app.in_use_history.push_back(base - (i % 7) * 40 * 1024 * 1024);
        }
        app.snapshot = Some(Arc::new(snap));
        app
    }

    pub(crate) fn set_theme(&mut self, theme: ThemeMode, ctx: &egui::Context) {
        self.active_theme = theme;
        self.config_draft.theme = theme.key().to_string();
        theme::apply_theme(ctx, &theme.palette());
        if let Ok(mut g) = self.shared.lock() {
            g.config.theme = self.config_draft.theme.clone();
        }
        if let Err(e) = config::save_config(&self.config_draft) {
            self.set_toast(e, true);
        }
    }

    pub(crate) fn set_toast(&mut self, msg: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast { message: msg.into(), is_error, created: Instant::now() });
    }

    /// Closes the window but keeps RamIQ running in the tray. `main` sees the closed window,
    /// drops this app (GL context, fonts, sampler thread) and waits for the tray to reopen it.
    pub(crate) fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.hide_requested = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn accept_snapshot(&mut self, snap: MemorySnapshot) {
        if let Ok(mut g) = self.shared.lock() {
            g.last_used_pct = snap.used_pct;
            g.last_avail_bytes = snap.available_physical_bytes;
            g.last_total_bytes = snap.total_physical_bytes;
        }
        if self.in_use_history.len() >= HISTORY_LEN {
            self.in_use_history.pop_front();
        }
        self.in_use_history.push_back(snap.used_physical_bytes);
        self.snapshot = Some(Arc::new(snap));
    }

    /// Asks the sampler for a fresh snapshot (no-op while one is being taken).
    pub(crate) fn request_live_refresh(&mut self) {
        let Some(live) = self.live.as_mut() else { return };
        if live.in_flight {
            return;
        }
        match live.request.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => live.in_flight = true,
            Err(TrySendError::Disconnected(())) => {
                self.live = None;
                self.set_toast("The live memory sampler stopped unexpectedly. Reopen RamIQ.", true);
            }
        }
        self.last_live_request = Some(Instant::now());
    }

    fn drain_live(&mut self) {
        let mut received = Vec::new();
        if let Some(live) = self.live.as_mut() {
            while let Ok(r) = live.results.try_recv() {
                live.in_flight = false;
                received.push(r);
            }
        }
        for r in received {
            match r {
                Ok(snap) => self.accept_snapshot(snap),
                Err(e) => self.set_toast(format!("Could not read memory counters: {e}"), true),
            }
        }
    }

    /// Full startup, services, pagefile and memory scan on a worker thread.
    pub(crate) fn spawn_full_scan(&mut self, show_toast: bool) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some("Scanning".to_string());
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let startup_items = startup::list_startup_items();
            let third_party_services = services::list_services(true);
            let undo_entries = undo::load_history();
            let startup_task_installed = watch::is_startup_task_installed();
            let snapshot = memory::capture_snapshot(0);
            let audit_report = match (&snapshot, &third_party_services) {
                (Ok(s), Ok(svcs)) => audit::build_audit(s.clone(), &startup_items, svcs).ok(),
                _ => None,
            };
            let snapshot = snapshot.map(|mut s| {
                s.top_processes.truncate(HISTORY_LEN);
                s
            });
            let _ = tx.send(BgResult::FullScan {
                snapshot,
                audit_report,
                startup_items,
                third_party_services,
                undo_entries,
                startup_task_installed,
                toast_on_done: show_toast.then(|| "Scan complete.".to_string()),
            });
        });
    }

    /// Runs Smart Quick Clean on a worker thread.
    pub(crate) fn trigger_quick_clean(&mut self) {
        self.spawn_trim_job("Cleaning", TrimOptions::smart_quick_clean());
    }

    pub(crate) fn spawn_trim_job(&mut self, label: &str, opts: TrimOptions) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some(label.to_string());
        let tx = self.bg_tx.clone();
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || {
            let res = trim::run_trim(&opts);
            if let Ok(ref out) = res {
                if let Ok(mut g) = shared.lock() {
                    let s = out.summary();
                    g.last_trigger_summary = Some(s.clone());
                    g.push_log(format!("Manual Clean: {s}"));
                }
            }
            let _ = tx.send(BgResult::QuickClean(res));
        });
    }

    /// Runs any blocking Win32 mutation off the UI thread.
    pub(crate) fn spawn_bg_action(
        &mut self,
        label: &str,
        refresh_full: bool,
        refresh_memory_only: bool,
        task: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.busy_label.is_some() {
            return;
        }
        self.busy_label = Some(label.to_string());
        let tx = self.bg_tx.clone();
        thread::spawn(move || {
            let result = task();
            let _ = tx.send(BgResult::ActionDone { result, refresh_full, refresh_memory_only });
        });
    }

    pub(crate) fn save_and_sync_config(&mut self, toast_msg: &str) {
        if let Ok(mut g) = self.shared.lock() {
            g.config = self.config_draft.clone();
        }
        match config::save_config(&self.config_draft) {
            Ok(()) => self.set_toast(toast_msg, false),
            Err(e) => self.set_toast(e, true),
        }
    }

    fn drain_bg_results(&mut self) {
        while let Ok(msg) = self.bg_rx.try_recv() {
            self.busy_label = None;
            match msg {
                BgResult::FullScan {
                    snapshot,
                    audit_report,
                    startup_items,
                    third_party_services,
                    undo_entries,
                    startup_task_installed,
                    toast_on_done,
                } => {
                    // A failed source is reported, never replaced with an empty list.
                    let mut errors = Vec::new();
                    match snapshot {
                        Ok(s) => self.accept_snapshot(s),
                        Err(e) => errors.push(format!("memory: {e}")),
                    }
                    match third_party_services {
                        Ok(s) => self.third_party_services = s,
                        Err(e) => errors.push(format!("services: {e}")),
                    }
                    match undo_entries {
                        Ok(u) => self.undo_entries = u,
                        Err(e) => errors.push(format!("history: {e}")),
                    }
                    if let Some(rep) = audit_report {
                        self.audit_report = Some(rep);
                    }
                    self.startup_items = startup_items;
                    self.startup_task_installed = startup_task_installed;
                    if !errors.is_empty() {
                        self.set_toast(format!("Scan incomplete. {}", errors.join("; ")), true);
                    } else if let Some(t) = toast_on_done {
                        self.set_toast(t, false);
                    }
                }
                BgResult::QuickClean(res) => match res {
                    Ok(out) => {
                        self.set_toast(out.summary(), false);
                        self.last_clean = Some(CleanResult { outcome: out, at: Instant::now() });
                        self.request_live_refresh();
                    }
                    Err(e) => self.set_toast(e, true),
                },
                BgResult::ActionDone { result, refresh_full, refresh_memory_only } => {
                    match result {
                        Ok(msg) => self.set_toast(msg, false),
                        Err(e) => self.set_toast(e, true),
                    }
                    if refresh_full {
                        self.spawn_full_scan(false);
                    } else if refresh_memory_only {
                        self.request_live_refresh();
                    }
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let tabs = [Tab::Home, Tab::Startup, Tab::Services, Tab::AutoPilot, Tab::Tuning, Tab::History];
        let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6];
        let (rescan, clean, theme_toggle, sidebar, tab) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            (
                i.key_pressed(Key::F5) || (cmd && i.key_pressed(Key::R)),
                cmd && i.modifiers.shift && i.key_pressed(Key::C),
                cmd && i.key_pressed(Key::T),
                cmd && i.key_pressed(Key::B),
                keys.iter().position(|k| cmd && i.key_pressed(*k)),
            )
        });
        if rescan {
            self.spawn_full_scan(true);
        } else if clean {
            self.trigger_quick_clean();
        } else if theme_toggle {
            self.set_theme(self.active_theme.toggled(), ctx);
        } else if sidebar {
            self.config_draft.sidebar_compact = !self.config_draft.sidebar_compact;
            if let Err(e) = config::save_config(&self.config_draft) {
                self.set_toast(e, true);
            }
        } else if let Some(i) = tab {
            self.tab = tabs[i];
        }
    }

    /// Draws the whole window (shared by the live app and the headless tests).
    pub(crate) fn render_shell(&mut self, ctx: &egui::Context) {
        let p = self.active_theme.palette();
        let compact_t = ctx.animate_bool_with_time_and_easing(
            egui::Id::new("sidebar_compact"),
            self.config_draft.sidebar_compact,
            0.18,
            egui::emath::easing::cubic_out,
        );
        let sidebar_w = egui::lerp(chrome::SIDEBAR_W..=chrome::SIDEBAR_W_COMPACT, compact_t);
        // Labels hide as soon as the rail is narrower than they need.
        let compact = compact_t > 0.5;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(p.bg))
            .show(ctx, |ui| {
                let layout = chrome::shell_layout(ui.max_rect(), sidebar_w);
                chrome::render_sidebar(self, ui, ctx, &p, layout.sidebar, compact);
                chrome::render_title_bar(self, ui, ctx, &p, layout.title_bar);

                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(layout.content), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(("page", self.tab as u8))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::none()
                                .inner_margin(Margin { left: sp::XXL, right: sp::XXL, top: sp::SM, bottom: sp::XXL })
                                .show(ui, |ui| {
                                    // Cap line length on very wide windows so content stays readable.
                                    let max_w = 1120.0_f32.min(ui.available_width());
                                    ui.set_max_width(max_w);
                                    self.render_toast(ui, &p);
                                    match self.tab {
                                        Tab::Home => views::home::render(self, ui, &p),
                                        Tab::Startup => views::startup::render(self, ui, &p),
                                        Tab::Services => views::services::render(self, ui, &p),
                                        Tab::AutoPilot => views::autopilot::render(self, ui, &p),
                                        Tab::Tuning => views::tuning::render(self, ui, &p),
                                        Tab::History => views::history::render(self, ui, &p),
                                    }
                                });
                        });
                });
            });
    }

    fn render_toast(&mut self, ui: &mut egui::Ui, p: &theme::ThemePalette) {
        let Some(toast) = &self.toast else { return };
        let (color, icon) = if toast.is_error { (p.crit, Icon::Alert) } else { (p.good, Icon::Check) };
        let message = toast.message.clone();
        if widgets::banner(ui, p, color, icon, &message) {
            self.toast = None;
        }
        ui.add_space(sp::LG);
    }
}

impl eframe::App for RamIQApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            let to_tray = self.hide_requested || self.config_draft.minimize_to_tray_on_close;
            if !to_tray {
                self.quit_flag.store(true, Ordering::SeqCst);
            }
            // Either way the window closes; `main` decides whether to park in the tray.
            return;
        }

        self.drain_bg_results();
        self.drain_live();
        self.handle_shortcuts(ctx);

        if self.last_live_request.map_or(true, |t| t.elapsed() >= LIVE_INTERVAL) {
            self.request_live_refresh();
        }

        // Errors stay until dismissed; confirmations fade after 8 s.
        if self.toast.as_ref().is_some_and(|t| !t.is_error && t.created.elapsed() >= Duration::from_secs(8)) {
            self.toast = None;
        }
        if self.last_clean.as_ref().is_some_and(|c| c.at.elapsed() >= Duration::from_secs(30)) {
            self.last_clean = None;
        }

        // The tray can flip Auto-Pilot while the window is open.
        if let Ok(g) = self.shared.lock() {
            self.config_draft.watchdog_enabled = g.config.watchdog_enabled;
        }

        chrome::handle_frameless_resize(ctx);
        self.render_shell(ctx);

        // Wake for the next live sample; the sampler also wakes us when data arrives.
        ctx.request_repaint_after(if self.busy_label.is_some() {
            Duration::from_millis(100)
        } else {
            LIVE_INTERVAL
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};

    #[test]
    fn headless_ui_renders_all_tabs_themes_and_sizes_without_panic() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            for compact in [false, true] {
                for size in [Vec2::new(1180.0, 760.0), Vec2::new(880.0, 580.0), Vec2::new(2560.0, 1440.0)] {
                    let ctx = egui::Context::default();
                    theme::install_fonts(&ctx);
                    theme::apply_theme(&ctx, &mode.palette());
                    let mut app = RamIQApp::new_for_test(mode, false, compact);
                    app.set_toast("Smoke toast message that wraps cleanly across narrow widths", false);
                    for tab in [Tab::Home, Tab::Startup, Tab::Services, Tab::AutoPilot, Tab::Tuning, Tab::History] {
                        app.tab = tab;
                        let raw_input = egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                            ..Default::default()
                        };
                        let _ = ctx.run(raw_input, |ctx| app.render_shell(ctx));
                    }
                }
            }
        }
    }
}
