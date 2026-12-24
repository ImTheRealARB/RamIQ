//! The window.
//!
//! Who does what:
//! - This thread only draws. It never lists processes, reads files or waits for Windows.
//! - The **live** thread takes a snapshot every two seconds while the window is open, and looks
//!   up names and icons of programs it has not seen before.
//! - Scans and every change to the PC run on short **worker** threads and answer over a channel,
//!   so a slow call can never freeze the window.
//!
//! Closing the window drops all of this. Only the tray and Auto-Pilot stay.

#[cfg(any(test, feature = "demo"))]
pub mod demo;
mod icons;
mod shell;
mod stick;
mod theme;
mod views;
mod widgets;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender, SyncSender, TrySendError},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Key, TextureHandle, ViewportCommand};

use crate::apps::{self, AppBook, AppInfo};
use crate::audit::{self, Finding, Scan};
use crate::config::{self, AppConfig, WindowSize};
use crate::memory::{self, Breakdown, MemorySnapshot, ProcessGroup};
use crate::trim::{self, TrimOptions};
use crate::watch::{self, WatchShared};
use crate::{efficiency, undo, winapi};

use theme::{Palette, ThemeMode};
use views::{memory::MemoryView, startup::StartupView, system::SystemView};

/// Time between two live snapshots.
const LIVE_EVERY: Duration = Duration::from_secs(2);
/// Points in an app's small chart: two minutes.
pub const TRAIL_LEN: usize = 60;
const TOAST_TIME: Duration = Duration::from_secs(7);

const MIN_SIZE: [f32; 2] = [880.0, 600.0];
const START_SIZE: [f32; 2] = [1180.0, 780.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Memory,
    Startup,
    AutoPilot,
    System,
    History,
}

impl Page {
    pub const ALL: [Page; 5] = [Page::Memory, Page::Startup, Page::AutoPilot, Page::System, Page::History];

    pub fn title(self) -> &'static str {
        match self {
            Page::Memory => "Memory",
            Page::Startup => "Startup",
            Page::AutoPilot => "Auto-Pilot",
            Page::System => "System",
            Page::History => "History",
        }
    }
}

/// A program as the window shows it.
pub struct Face {
    pub info: AppInfo,
    pub icon: Option<TextureHandle>,
    /// The main colour of the icon, or grey.
    pub color: Color32,
}

/// A short message at the bottom of the window.
struct Toast {
    text: String,
    is_error: bool,
    /// Offers to undo the change it reports.
    undo: bool,
    at: Instant,
}

/// Answers of worker threads.
enum Reply {
    Scan(Box<Scan>),
    /// Names and icons of program files, by path.
    Files(Vec<(String, AppInfo)>),
    Done { result: Result<String, String>, undo: bool, rescan: bool },
}

/// Answers of the live thread.
enum Live {
    Snapshot(Result<Box<MemorySnapshot>, String>, HashSet<String>),
    Faces(Vec<(String, AppInfo)>),
}

struct Sampler {
    ask: SyncSender<()>,
    answers: Receiver<Live>,
    waiting: bool,
}

impl Sampler {
    fn spawn(ctx: egui::Context) -> Self {
        // Room for one request, so a slow snapshot can never pile up work.
        let (ask, asked) = mpsc::sync_channel::<()>(1);
        let (tell, answers) = mpsc::channel();
        thread::Builder::new()
            .name("ramiq-live".into())
            .spawn(move || {
                let mut book = AppBook::default();
                // Ends when the window closes, because `ask` is dropped with it.
                while asked.recv().is_ok() {
                    let snap = memory::capture_snapshot();
                    let groups = snap.as_ref().map(|s| s.groups.clone()).unwrap_or_default();
                    let eco = groups.iter().filter(|g| efficiency::is_on(&g.pids)).map(|g| g.key.clone()).collect();
                    if tell.send(Live::Snapshot(snap.map(Box::new), eco)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    // Icons come from disk. In small steps, biggest apps first, they appear as
                    // they are read instead of all at once a second later.
                    for part in groups.chunks(12) {
                        let faces = book.learn(part);
                        if !faces.is_empty() {
                            if tell.send(Live::Faces(faces)).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        }
                    }
                }
            })
            .expect("Windows can start a thread");
        Self { ask, answers, waiting: false }
    }
}

pub struct App {
    page: Page,
    theme: ThemeMode,
    is_admin: bool,
    /// Made-up data: every action only says that it did nothing.
    demo: bool,
    shared: Arc<Mutex<WatchShared>>,
    quit: Arc<AtomicBool>,

    /// This frame's copy of the settings. The original is in `shared`; `change` edits both.
    cfg: AppConfig,
    unsaved: bool,

    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    /// What a worker is doing right now. Buttons that change the PC are off meanwhile.
    busy: Option<String>,
    scanning: bool,
    scan_again: bool,
    sampler: Option<Sampler>,
    last_ask: Option<Instant>,

    // The PC as last read. Behind `Arc` so a page can hold them while it calls methods of `App`.
    snap: Option<Arc<MemorySnapshot>>,
    scan: Option<Arc<Scan>>,
    parts: Breakdown,
    findings: Vec<Finding>,
    /// Programs by lowercase file name, and program files by path.
    faces: HashMap<String, Face>,
    files: HashMap<String, Face>,
    trails: HashMap<String, VecDeque<u64>>,
    eco: HashSet<String>,

    toast: Option<Toast>,
    focus_search: bool,
    memory_view: MemoryView,
    startup_view: StartupView,
    system_view: SystemView,
}

/// The window's size, icon and frame.
pub fn window(last: Option<WindowSize>) -> egui::ViewportBuilder {
    let (size, maximized) = match last {
        Some(w) if w.width.is_finite() && w.height.is_finite() => {
            ([w.width.max(MIN_SIZE[0]), w.height.max(MIN_SIZE[1])], w.maximized)
        }
        _ => (START_SIZE, false),
    };
    egui::ViewportBuilder::default()
        .with_title("RamIQ")
        .with_decorations(false)
        .with_inner_size(size)
        .with_min_inner_size(MIN_SIZE)
        .with_maximized(maximized)
        .with_icon(crate::tray::window_icon())
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Mutex<WatchShared>>, quit: Arc<AtomicBool>) -> Self {
        let mut app = Self::with_state(shared, quit, winapi::is_admin());
        app.dress(&cc.egui_ctx);
        app.sampler = Some(Sampler::spawn(cc.egui_ctx.clone()));
        app.start_scan(&cc.egui_ctx);
        app
    }

    fn with_state(shared: Arc<Mutex<WatchShared>>, quit: Arc<AtomicBool>, is_admin: bool) -> Self {
        let cfg = watch::lock(&shared).config.clone();
        let (tx, rx) = mpsc::channel();
        Self {
            page: Page::Memory,
            theme: ThemeMode::from_key(&cfg.theme),
            is_admin,
            demo: false,
            shared,
            quit,
            cfg,
            unsaved: false,
            tx,
            rx,
            busy: None,
            scanning: false,
            scan_again: false,
            sampler: None,
            last_ask: None,
            snap: None,
            scan: None,
            parts: Breakdown::default(),
            findings: Vec::new(),
            faces: HashMap::new(),
            files: HashMap::new(),
            trails: HashMap::new(),
            eco: HashSet::new(),
            toast: None,
            focus_search: false,
            memory_view: MemoryView::default(),
            startup_view: StartupView::default(),
            system_view: SystemView::default(),
        }
    }

    fn dress(&self, ctx: &egui::Context) {
        theme::install_fonts(ctx);
        theme::apply(ctx, &self.theme.palette());
    }

    fn palette(&self) -> Palette {
        self.theme.palette()
    }

    // --------------------------------------------------------------------------------------------
    // Settings
    // --------------------------------------------------------------------------------------------

    /// Changes the settings. Takes effect at once and is written to disk when the mouse button
    /// is up, so dragging a slider does not write a hundred files.
    fn change(&mut self, edit: impl FnOnce(&mut AppConfig)) {
        let mut g = watch::lock(&self.shared);
        edit(&mut g.config);
        self.cfg = g.config.clone();
        g.poke_tray();
        self.unsaved = true;
    }

    fn save_settings(&mut self) {
        self.unsaved = false;
        if self.demo {
            return;
        }
        if let Err(e) = config::save_config(&self.cfg) {
            self.say_error(e);
        }
    }

    fn set_theme(&mut self, ctx: &egui::Context, theme: ThemeMode) {
        self.theme = theme;
        theme::apply(ctx, &theme.palette());
        self.change(|c| c.theme = theme.key().to_string());
    }

    // --------------------------------------------------------------------------------------------
    // Messages
    // --------------------------------------------------------------------------------------------

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), is_error: false, undo: false, at: Instant::now() });
    }

    fn say_error(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), is_error: true, undo: false, at: Instant::now() });
    }

    // --------------------------------------------------------------------------------------------
    // Work on other threads
    // --------------------------------------------------------------------------------------------

    /// Runs something that acts on the PC. Ignored while another one runs; the buttons that lead
    /// here are disabled then. `undo` offers an Undo button with the result.
    fn act(
        &mut self,
        ctx: &egui::Context,
        label: impl Into<String>,
        undo: bool,
        rescan: bool,
        work: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        if self.demo {
            return self.say("This is the demo with made-up data. Nothing was changed.");
        }
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label.into());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        thread::spawn(move || {
            let result = work();
            // Fails only when the window has been closed; the change itself is done either way.
            let _ = tx.send(Reply::Done { result, undo, rescan });
            ctx.request_repaint();
        });
    }

    fn clean(&mut self, ctx: &egui::Context, label: &str, opts: TrimOptions) {
        let shared = Arc::clone(&self.shared);
        self.act(ctx, label, false, false, move || {
            let result = trim::run_trim(&opts).map(|out| out.summary());
            let text = result.as_ref().unwrap_or_else(|e| e).clone();
            watch::lock(&shared).push_log(format!("By hand: {text}"));
            result
        });
    }

    fn undo(&mut self, ctx: &egui::Context, target: String) {
        self.act(ctx, "Undoing", false, true, move || undo::revert(&target));
    }

    fn close_app(&mut self, ctx: &egui::Context, group: &ProcessGroup, title: String) {
        let name = group.name.clone();
        self.act(ctx, format!("Closing {title}"), false, false, move || apps::ask_to_close(&name, &title));
    }

    /// Restarts with admin rights, after Windows has asked the user.
    fn unlock(&mut self, ctx: &egui::Context) {
        if self.demo {
            return self.say("This is the demo with made-up data. Nothing was changed.");
        }
        match winapi::relaunch_as_admin() {
            Ok(()) => {
                self.quit.store(true, Ordering::SeqCst);
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Err(e) => self.say_error(e),
        }
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if self.demo {
            return;
        }
        if self.scanning {
            // The running scan may have read a setting before it changed, so look once more.
            self.scan_again = true;
            return;
        }
        self.scanning = true;
        let known: HashSet<String> = self.files.keys().cloned().collect();
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        thread::spawn(move || {
            let scan = audit::scan();
            let mut paths: Vec<String> = scan
                .startup
                .iter()
                .map(|i| &i.command)
                .chain(scan.services.iter().map(|s| &s.binary_path))
                .filter_map(|c| apps::program_of(c))
                .filter(|p| !known.contains(p))
                .collect();
            paths.sort();
            paths.dedup();
            if tx.send(Reply::Scan(Box::new(scan))).is_err() {
                return;
            }
            ctx.request_repaint();
            for part in paths.chunks(12) {
                let files = part
                    .iter()
                    .map(|p| {
                        let name = p.rsplit('\\').next().unwrap_or(p);
                        (p.clone(), apps::describe(name, Some(p.clone())))
                    })
                    .collect();
                if tx.send(Reply::Files(files)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(reply) = self.rx.try_recv() {
            match reply {
                Reply::Scan(scan) => {
                    self.scanning = false;
                    if !scan.errors.is_empty() {
                        self.say_error(format!("Some things could not be read. {}", scan.errors.join(". ")));
                    }
                    self.accept_scan(*scan);
                    if std::mem::take(&mut self.scan_again) {
                        self.start_scan(ctx);
                    }
                }
                Reply::Files(files) => {
                    for (path, info) in files {
                        let face = make_face(ctx, info);
                        self.files.insert(path, face);
                    }
                }
                Reply::Done { result, undo, rescan } => {
                    self.busy = None;
                    match result {
                        Ok(text) => {
                            self.say(text);
                            if let Some(t) = &mut self.toast {
                                t.undo = undo;
                            }
                        }
                        Err(e) => self.say_error(e),
                    }
                    if rescan {
                        self.start_scan(ctx);
                    }
                    self.last_ask = None; // take a fresh snapshot now
                }
            }
        }
        let mut news = Vec::new();
        if let Some(s) = &mut self.sampler {
            while let Ok(live) = s.answers.try_recv() {
                s.waiting &= !matches!(live, Live::Snapshot(..));
                news.push(live);
            }
        }
        for live in news {
            match live {
                Live::Snapshot(Ok(snap), eco) => {
                    self.eco = eco;
                    self.accept_snapshot(*snap);
                }
                Live::Snapshot(Err(e), _) => self.say_error(e),
                Live::Faces(faces) => {
                    for (key, info) in faces {
                        let face = make_face(ctx, info);
                        self.faces.insert(key, face);
                    }
                    self.recount();
                }
            }
        }
    }

    fn accept_scan(&mut self, scan: Scan) {
        self.startup_view.keep_order(&scan, self.snap.as_deref());
        self.system_view.adopt(&scan);
        self.scan = Some(Arc::new(scan));
        self.recount();
    }

    fn accept_snapshot(&mut self, snap: MemorySnapshot) {
        for g in &snap.groups {
            let trail = self.trails.entry(g.key.clone()).or_default();
            trail.push_back(g.ram_bytes);
            if trail.len() > TRAIL_LEN {
                trail.pop_front();
            }
        }
        // Programs that ended leave the list and give up their selection.
        let running: HashSet<&str> = snap.groups.iter().map(|g| g.key.as_str()).collect();
        self.trails.retain(|key, _| running.contains(key.as_str()));
        if self.memory_view.selected.as_ref().is_some_and(|s| !running.contains(s.as_str())) {
            self.memory_view.selected = None;
        }
        self.snap = Some(Arc::new(snap));
        self.recount();
    }

    /// Works out everything that depends on more than one source.
    fn recount(&mut self) {
        let Some(snap) = self.snap.clone() else { return };
        self.parts = Breakdown::of(&snap, |g| self.is_windows(&g.key));
        let growing = watch::lock(&self.shared).growing.clone();
        self.findings = audit::findings(&snap, self.scan.as_deref(), &growing, |key| self.title(key));
    }

    fn is_windows(&self, key: &str) -> bool {
        self.faces.get(key).map_or_else(|| apps::is_protected_name(key), |f| f.info.is_windows)
    }

    /// The name people know a program by.
    fn title(&self, key: &str) -> String {
        match self.faces.get(key) {
            Some(f) => f.info.title.clone(),
            None => crate::format::sentence(key.strip_suffix(".exe").unwrap_or(key)),
        }
    }

    /// Running apps the user may act on, as (file name, title), for the app pickers.
    fn running_apps(&self) -> Vec<(String, String)> {
        let Some(snap) = &self.snap else { return Vec::new() };
        snap.groups
            .iter()
            .filter(|g| self.faces.get(&g.key).is_some_and(|f| !f.info.off_limits))
            .map(|g| (g.name.clone(), self.title(&g.key)))
            .collect()
    }

    // --------------------------------------------------------------------------------------------
    // Frame
    // --------------------------------------------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let (page, rescan, clean, theme, find, escape) = ctx.input(|i| {
            let ctrl = i.modifiers.command;
            let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5];
            (
                digits.iter().position(|k| ctrl && i.key_pressed(*k)).map(|n| Page::ALL[n]),
                i.key_pressed(Key::F5) || (ctrl && i.key_pressed(Key::R)),
                // egui turns every Ctrl+C, with Shift too, into a copy event without a key.
                i.modifiers.shift && i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                ctrl && i.key_pressed(Key::T),
                ctrl && i.key_pressed(Key::F),
                i.key_pressed(Key::Escape),
            )
        });
        if let Some(page) = page {
            self.page = page;
        }
        if rescan {
            self.last_ask = None;
            self.start_scan(ctx);
        }
        if clean && !ctx.wants_keyboard_input() {
            self.clean(ctx, "Cleaning", TrimOptions::smart_quick_clean());
        }
        if theme {
            self.set_theme(ctx, self.theme.toggled());
        }
        self.focus_search = find;
        if escape && !ctx.wants_keyboard_input() && !ctx.memory(|m| m.any_popup_open()) {
            self.memory_view.selected = None;
        }
    }

    /// Remembers the window for next time.
    fn note_window(&mut self, ctx: &egui::Context) {
        let (rect, maximized) = ctx.input(|i| (i.screen_rect(), i.viewport().maximized.unwrap_or(false)));
        let last = self.cfg.window;
        // A maximized window keeps the size it will return to.
        let (width, height) = match last {
            Some(w) if maximized => (w.width, w.height),
            _ if maximized => (START_SIZE[0], START_SIZE[1]),
            _ => (rect.width(), rect.height()),
        };
        self.change(|c| c.window = Some(WindowSize { width, height, maximized }));
        self.save_settings();
    }
}

/// Uploads the icon and finds its main colour.
fn make_face(ctx: &egui::Context, info: AppInfo) -> Face {
    let mut color = Color32::from_gray(120);
    let icon = info.icon.as_ref().map(|px| {
        color = main_color(&px.rgba);
        let image = egui::ColorImage::from_rgba_unmultiplied([px.width, px.height], &px.rgba);
        // Mipmaps keep a 48 px icon clean when it is drawn at 18.
        let options = egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..egui::TextureOptions::LINEAR
        };
        ctx.load_texture(&info.title, image, options)
    });
    Face { info, icon, color }
}

/// The average colour, with vivid pixels counting far more than grey ones: a white icon with a
/// small red mark should read as red.
fn main_color(rgba: &[u8]) -> Color32 {
    let (mut sum, mut weight) = ([0.0f32; 3], 0.0f32);
    for px in rgba.chunks_exact(4).filter(|px| px[3] > 128) {
        let (hi, lo) = (px[..3].iter().max().unwrap_or(&0), px[..3].iter().min().unwrap_or(&0));
        let vivid = (hi - lo) as f32 / 255.0;
        let w = 0.02 + vivid * vivid;
        for (s, v) in sum.iter_mut().zip(px) {
            *s += *v as f32 * w;
        }
        weight += w;
    }
    if weight <= 0.0 {
        return Color32::from_gray(120);
    }
    Color32::from_rgb((sum[0] / weight) as u8, (sum[1] / weight) as u8, (sum[2] / weight) as u8)
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.note_window(ctx);
            if !self.cfg.minimize_to_tray_on_close {
                self.quit.store(true, Ordering::SeqCst);
            }
            return; // `main` decides what happens after the window is gone
        }
        self.receive(ctx);
        {
            // The tray can switch Auto-Pilot, and other threads leave warnings here.
            let mut g = watch::lock(&self.shared);
            if !self.unsaved {
                self.cfg = g.config.clone();
            }
            if let Some(text) = g.warning.take() {
                drop(g);
                self.say_error(text);
            }
        }
        self.shortcuts(ctx);
        shell::resize_edges(ctx);
        self.render(ctx);

        if self.unsaved && !ctx.input(|i| i.pointer.any_down()) {
            self.save_settings();
        }
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if !minimized && self.last_ask.is_none_or(|t| t.elapsed() >= LIVE_EVERY) {
            self.ask_for_snapshot();
        }
        ctx.request_repaint_after(LIVE_EVERY);
    }
}

impl App {
    fn ask_for_snapshot(&mut self) {
        self.last_ask = Some(Instant::now());
        let Some(s) = &mut self.sampler else { return };
        if s.waiting {
            return;
        }
        match s.ask.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => s.waiting = true,
            Err(TrySendError::Disconnected(())) => {
                self.sampler = None;
                self.say_error("Reading memory stopped unexpectedly. Close and open RamIQ to start it again.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};

    #[test]
    fn every_page_draws_in_both_themes_at_every_size() {
        for theme in [ThemeMode::Dark, ThemeMode::Light] {
            for size in [Vec2::from(MIN_SIZE), Vec2::from(START_SIZE), Vec2::new(2560.0, 1440.0)] {
                let ctx = egui::Context::default();
                let mut app = demo::app(&ctx, theme, true);
                app.say("A message that is long enough to need more than one line in a narrow window");
                for page in Page::ALL {
                    app.page = page;
                    // Twice, because egui sizes some things from the frame before.
                    for _ in 0..2 {
                        let input = egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                            ..Default::default()
                        };
                        let _ = ctx.run(input, |ctx| app.render(ctx));
                    }
                }
            }
        }
    }

    #[test]
    fn an_empty_window_draws_before_any_data_arrives() {
        let ctx = egui::Context::default();
        let shared = Arc::new(Mutex::new(WatchShared::new(AppConfig::default())));
        let mut app = App::with_state(shared, Arc::new(AtomicBool::new(false)), false);
        app.dress(&ctx);
        for page in Page::ALL {
            app.page = page;
            let _ = ctx.run(egui::RawInput::default(), |ctx| app.render(ctx));
        }
    }

    #[test]
    fn a_small_vivid_mark_decides_the_colour() {
        let mut icon = [250u8, 250, 250, 255].repeat(90);
        icon.extend([220u8, 20, 30, 255].repeat(10));
        let c = main_color(&icon);
        assert!(c.r() > 180 && c.g() < 110, "{c:?}");
        assert_eq!(main_color(&[0; 16]), Color32::from_gray(120), "fully transparent");
    }
}
