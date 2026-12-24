//! A made-up PC for tests and for the pictures in the README.
//!
//! `cargo run --features demo` opens the window with this data. That build has no tray, no
//! Auto-Pilot and no way to change anything.
//!
//! `RAMIQ_DEMO` picks what to show: `page=system theme=light size=1180x780 out=C:\shot.rgba`.
//! With `out` it saves a picture (width, height, then RGBA bytes) and quits. `data=real` shows
//! this PC instead of the made-up one, still without being able to change it. Keep such pictures
//! private: they name what is installed.

use std::sync::{atomic::AtomicBool, Arc, Mutex};

use chrono::{Duration as Days, Local, Utc};
use eframe::egui;

use crate::apps::AppInfo;
use crate::audit::{Ghost, Kind, Overlap, Scan};
use crate::autostart::Autostart;
use crate::config::AppConfig;
use crate::memory::{CacheLists, MemorySnapshot, ProcessGroup, QuickMemoryStats, GB, MB};
use crate::pagefile::{DriveSummary, PagefileEntry, PagefileReport};
use crate::services::{ServiceInfo, SysMainStatus};
use crate::startup::StartupItem;
use crate::undo::{UndoAction, UndoEntry};
use crate::watch::{Day, DaySample, Growth, LogLine, WatchShared};
use crate::winapi::IconPixels;

use super::theme::ThemeMode;
use super::{make_face, App, TRAIL_LEN};

/// (file, title, maker, MB, processes, icon colour)
type Sample = (&'static str, &'static str, &'static str, u64, usize, [u8; 3]);

const APPS: &[Sample] = &[
    ("browser.exe", "Harbor Browser", "Harbor", 2350, 24, [236, 98, 52]),
    ("editor.exe", "Codeleaf", "Codeleaf", 1120, 11, [44, 132, 220]),
    ("studio.exe", "Photo Studio", "Northlight", 980, 3, [150, 74, 190]),
    ("chat.exe", "Teamline", "Teamline", 610, 7, [214, 52, 96]),
    ("voice.exe", "Lobby", "Lobby", 540, 6, [92, 104, 228]),
    ("board.exe", "Whiteboard", "Drafted", 460, 4, [240, 176, 44]),
    ("music.exe", "Tonearm", "Tonearm", 380, 5, [38, 180, 96]),
    ("messenger.exe", "Pigeon", "Pigeon", 340, 3, [30, 170, 150]),
    ("notes.exe", "Marginalia", "Marginalia", 290, 4, [122, 96, 200]),
    ("games.exe", "Arcade Launcher", "Arcade", 260, 5, [36, 74, 120]),
    ("cloud.exe", "Cloudnest Sync", "Cloudnest", 130, 1, [60, 150, 230]),
    ("pdf.exe", "Folio Reader", "Folio", 118, 2, [200, 46, 40]),
    ("mouse.exe", "Mouse Settings", "Glide", 92, 2, [90, 100, 110]),
    ("vpnui.exe", "Burrow Panel", "Tunnel", 78, 1, [226, 190, 60]),
    ("clip.exe", "Clipboard Manager", "Scrap", 54, 1, [80, 160, 120]),
    ("update.exe", "Harbor Update", "Harbor", 32, 1, [236, 98, 52]),
    ("BurrowSvc.exe", "Burrow Service", "Tunnel", 64, 1, [226, 190, 60]),
    ("FolioLicense.exe", "Folio License Check", "Folio", 41, 1, [200, 46, 40]),
    ("RgbLight.exe", "Keyboard Lighting", "Glide", 87, 1, [90, 100, 110]),
];

const WINDOWS: &[Sample] = &[
    ("svchost.exe", "Windows services", "Microsoft Corporation", 720, 86, [0, 120, 212]),
    ("MsMpEng.exe", "Defender antivirus", "Microsoft Corporation", 290, 1, [0, 120, 212]),
    ("explorer.exe", "File Explorer", "Microsoft Corporation", 250, 2, [240, 190, 70]),
    ("dwm.exe", "Desktop window manager", "Microsoft Corporation", 190, 1, [0, 120, 212]),
    ("SearchHost.exe", "Search", "Microsoft Corporation", 160, 1, [0, 120, 212]),
    ("System", "Windows kernel", "Microsoft Corporation", 40, 1, [0, 120, 212]),
];

/// A simple app icon: a coloured tile with one of four white shapes on it.
fn icon(color: [u8; 3], shape: usize) -> IconPixels {
    const SIZE: usize = 48;
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (u, v) = ((x as f32 + 0.5) / 24.0 - 1.0, (y as f32 + 0.5) / 24.0 - 1.0);
            let (cx, cy) = ((u.abs() - 0.66).max(0.0), (v.abs() - 0.66).max(0.0));
            let edge = ((0.30 - (cx * cx + cy * cy).sqrt()) * 24.0).clamp(0.0, 1.0);
            let r = (u * u + v * v).sqrt();
            let white = match shape % 4 {
                0 => r < 0.55 && r > 0.30,
                1 => u.abs() + v.abs() < 0.58,
                2 => v.abs() < 0.5 && u > -0.42 && u - 0.1 < 0.45 - v.abs(),
                _ => u.abs() < 0.5 && (v.abs() < 0.1 || (v - 0.34).abs() < 0.1 || (v + 0.34).abs() < 0.1),
            };
            let c = if white { [255; 3] } else { color };
            rgba.extend([c[0], c[1], c[2], (edge * 255.0) as u8]);
        }
    }
    IconPixels { width: SIZE, height: SIZE, rgba }
}

fn snapshot() -> MemorySnapshot {
    let mut pid = 1000;
    let mut groups: Vec<ProcessGroup> = APPS
        .iter()
        .chain(WINDOWS)
        .map(|(file, _, _, mb, n, _)| {
            let pids = (0..*n as u32).map(|i| pid + i * 4).collect();
            pid += *n as u32 * 4;
            ProcessGroup::for_test(file, pids, mb * MB)
        })
        .collect();
    groups.push(ProcessGroup::for_test("MemCompression", vec![900], 640 * MB));
    groups.sort_by_key(|g| std::cmp::Reverse(g.ram_bytes));
    let (total, available) = (15770 * MB, 4720 * MB);
    MemorySnapshot {
        quick: QuickMemoryStats {
            page_size: 4096,
            total_physical_bytes: total,
            available_physical_bytes: available,
            used_physical_bytes: total - available,
            commit_total_bytes: 17 * GB,
            commit_limit_bytes: 24 * GB,
        },
        kernel_nonpaged_bytes: 380 * MB,
        lists: Ok(CacheLists { standby_bytes: 3700 * MB, modified_bytes: 90 * MB, free_bytes: 1020 * MB }),
        compressed_bytes: 640 * MB,
        groups,
    }
}

fn service(name: &str, display: &str, company: &str, auto: bool, running: bool, protected: bool) -> ServiceInfo {
    ServiceInfo {
        name: name.into(),
        display_name: display.into(),
        binary_path: format!(r"C:\Program Files\Demo\{name}.exe"),
        is_running: running,
        start_type: if auto { 2 } else { 3 },
        start_type_label: if auto { "Automatic" } else { "Manual" }.into(),
        is_third_party: true,
        protected,
        note: None,
        company: Some(company.into()),
    }
}

fn scan() -> Scan {
    let item = |name: &str, file: &str, source: &str, enabled, protected| StartupItem {
        name: name.into(),
        command: format!(r#""C:\Program Files\Demo\{file}" --background"#),
        scope: "HKCU".into(),
        source_label: source.into(),
        approved_subkey: String::new(),
        enabled,
        protected,
    };
    let change = |id, hours: i64, text: &str, reverted, action| UndoEntry {
        id,
        timestamp_utc: (Utc::now() - Days::hours(hours)).to_rfc3339(),
        description: text.into(),
        action,
        reverted,
    };
    let toggled = |name: &str| UndoAction::StartupToggle {
        scope: "HKCU".into(),
        subkey: r"StartupApproved\Run".into(),
        value_name: name.into(),
        previous_bytes: None,
    };
    Scan {
        startup: vec![
            item("Teamline", "chat.exe", "HKCU\\Run", true, false),
            item("Tonearm", "music.exe", "HKCU\\Run", true, false),
            item("Lobby", "voice.exe", "HKCU\\Run", true, false),
            item("Cloudnest Sync", "cloud.exe", "HKCU\\Run", true, false),
            item("Security tray", "tray.exe", "HKLM\\Run", true, true),
            item("Burrow Panel", "vpnui.exe", "HKLM\\Run", false, false),
            item("Arcade Launcher", "games.exe", "HKCU\\Run", false, false),
            item("Harbor Update", "update.exe", "HKLM\\Run", false, false),
        ],
        services: vec![
            service("BurrowSvc", "Burrow Service", "Tunnel", true, true, false),
            service("HarborUpdate", "Harbor Update Service", "Harbor", true, false, false),
            service("ArcadeClient", "Arcade Client Service", "Arcade", true, true, false),
            service("RgbLight", "Keyboard Lighting", "Glide", true, true, false),
            service("FolioLicense", "Folio License Check", "Folio", true, true, false),
            service("GuardCore", "Guard Protection", "Guard", true, true, true),
            service("PhoneSync", "Phone Sync", "Pigeon", false, false, false),
            service("StudioGpu", "Studio Graphics Helper", "Northlight", false, true, false),
        ],
        drivers: [("tbtun", "Burrow network adapter", "Tunnel"), ("mvwg", "Molehill network adapter", "Molehill"),
            ("guardflt", "Guard file filter", "Guard"), ("glidehid", "Glide mouse filter", "Glide"),
            ("audfx", "Audio effects", "Tonearm"), ("vmbox", "Virtual machine monitor", "Boxed")]
            .map(|(n, d, c)| service(n, d, c, true, true, true))
            .to_vec(),
        ghosts: vec![Ghost { startup_name: "Burrow Panel".into(), service_name: "BurrowSvc".into() }],
        overlaps: vec![Overlap { kind: Kind::Vpn, vendors: vec!["Burrow".into(), "Molehill".into()] }],
        pagefile: Some(PagefileReport {
            auto_managed: true,
            configured_entries: vec![r"?:\pagefile.sys".into()],
            live_files: vec![PagefileEntry {
                path: r"C:\pagefile.sys".into(),
                allocated_bytes: 9 * GB,
                in_use_bytes: 1900 * MB,
                peak_bytes: 4300 * MB,
            }],
            drives: vec![
                DriveSummary { letter: "C:".into(), total_bytes: 476 * GB, free_bytes: 138 * GB },
                DriveSummary { letter: "D:".into(), total_bytes: 931 * GB, free_bytes: 512 * GB },
            ],
            total_physical_bytes: 15770 * MB,
            sysmain: SysMainStatus { exists: true, is_running: true, start_type: 2, start_type_label: "Automatic".into() },
            advice: vec!["Windows manages the page file size. This is the right default for most PCs.".into()],
            ..Default::default()
        }),
        history: vec![
            change(1, 74, "Set service `ArcadeUpdate` (Arcade Update) from Automatic to Manual", true,
                UndoAction::ServiceStartType { service_name: "x".into(), previous_start_type: 2, was_running: true }),
            change(2, 51, "Turned off `Arcade Launcher` at startup", false, toggled("a")),
            change(3, 50, "Set the page file to 4096 to 16384 MB on `C:`", false,
                UndoAction::PagefileConfig { previous_paging_files: vec![] }),
            change(4, 3, "Turned off `Burrow Panel` at startup", false, toggled("b")),
            change(5, 2, "Turned off `Harbor Update` at startup", false, toggled("c")),
        ],
        autostart: Autostart::Admin,
        errors: vec![],
    }
}

/// A working day: quiet morning, a break with the PC asleep, a busy evening.
fn day() -> Day {
    let now = Utc::now().timestamp();
    let mut day = Day::default();
    for minute in (0..24 * 60).rev() {
        let h = 24.0 - minute as f64 / 60.0;
        if (8.2..12.4).contains(&h) {
            continue; // asleep
        }
        let wave = (h * 0.9).sin() * 1.1 + (h * 2.7).sin() * 0.45 + (h * 11.0).sin() * 0.12;
        let work = if h > 12.0 { 1.6 } else { 0.0 };
        let gb = (6.2 - work + wave).max(2.2);
        day.samples.push_back(DaySample { at: now - minute * 60, available: (gb * GB as f64) as u64 });
    }
    day.cleans = [now - 6 * 3600 - 700, now - 3 * 3600 - 1500].into();
    day
}

/// The window's state with all of the above in it.
pub fn app(ctx: &egui::Context, theme: ThemeMode, is_admin: bool) -> App {
    let config = AppConfig {
        theme: theme.key().into(),
        auto_eco_apps_csv: "voice.exe, music.exe, games.exe".into(),
        trim_targets_csv: "chat.exe".into(),
        ..Default::default()
    };
    let mut shared = WatchShared::new(config);
    shared.day = day();
    shared.growing =
        vec![Growth { key: "editor.exe".into(), from_bytes: 480 * MB, to_bytes: 1120 * MB, minutes: 190 }];
    let now = Local::now().naive_local();
    for (hours, text) in [
        (27, "Auto-Pilot is on."),
        (6, "Below 2.5 GB. 412 MB more is available after merging identical pages and emptying the oldest cache."),
        (3, "Below 2.5 GB. 268 MB more is available after merging identical pages and emptying the oldest cache."),
    ] {
        shared.logs.push_back(LogLine { at: Some(now - Days::hours(hours)), text: text.into() });
    }

    let mut app = App::with_state(Arc::new(Mutex::new(shared)), Arc::new(AtomicBool::new(false)), is_admin);
    app.demo = true;
    app.dress(ctx);
    for (n, (file, title, maker, _, _, color)) in APPS.iter().chain(WINDOWS).enumerate() {
        let windows = n >= APPS.len();
        let path = format!(r"C:\Program Files\Demo\{file}");
        let info = |icon| AppInfo {
            title: title.to_string(),
            company: Some(maker.to_string()),
            path: Some(path.clone()),
            is_windows: windows,
            off_limits: windows,
            icon: Some(icon),
        };
        app.faces.insert(file.to_lowercase(), make_face(ctx, info(icon(*color, n))));
        app.files.insert(path.clone(), make_face(ctx, info(icon(*color, n))));
    }
    app.eco = ["voice.exe".to_string(), "music.exe".to_string()].into();
    let snap = snapshot();
    for g in &snap.groups {
        let trail = (0..TRAIL_LEN - 1).map(|i| {
            let wobble = (i as f64 * 0.31).sin() * 0.03 + (i as f64 * 0.11).cos() * 0.05;
            let slope = if g.key == "editor.exe" { (i as f64 / TRAIL_LEN as f64 - 1.0) * 0.18 } else { 0.0 };
            (g.ram_bytes as f64 * (1.0 + wobble + slope)) as u64
        });
        app.trails.insert(g.key.clone(), trail.collect());
    }
    app.accept_snapshot(snap);
    app.accept_scan(scan());
    app
}

#[cfg(feature = "demo")]
pub use window::run;

#[cfg(feature = "demo")]
mod window {
    use super::*;
    use crate::ui::{views::startup::Tab, Page};
    use std::collections::HashMap;

    /// Shows the demo, and saves one picture of it when asked to.
    struct Demo {
        app: App,
        out: Option<String>,
        frames: u32,
    }

    pub fn run() -> eframe::Result<()> {
        let wishes = std::env::var("RAMIQ_DEMO").unwrap_or_default();
        let wish: HashMap<String, String> =
            wishes.split_whitespace().filter_map(|w| w.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
        let get = |key: &str| wish.get(key).map(String::as_str).unwrap_or("");
        let theme = ThemeMode::from_key(get("theme"));
        let page = Page::ALL.into_iter().find(|p| p.title().eq_ignore_ascii_case(get("page"))).unwrap_or(Page::Memory);
        let mut viewport = crate::ui::window(None);
        if let Some((w, h)) = get("size").split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
            viewport = viewport.with_inner_size([w, h]);
        }
        let real = get("data") == "real";
        let (out, select, services, locked) = (
            wish.get("out").cloned(),
            wish.get("select").cloned(),
            get("tab") == "services",
            get("admin") == "no",
        );
        // `open=size` shows the page file fields, `toast=undo` and `toast=error` the two messages.
        let (own_size, toast) = (get("open") == "size", get("toast").to_string());
        let options = eframe::NativeOptions { viewport, ..Default::default() };
        eframe::run_native(
            "RamIQ demo",
            options,
            Box::new(move |cc| {
                let mut app = if real { real_pc(&cc.egui_ctx, theme) } else { app(&cc.egui_ctx, theme, !locked) };
                app.page = page;
                app.memory_view.selected = select;
                if services {
                    app.startup_view.tab = Tab::Services;
                }
                app.system_view.custom_open |= own_size;
                match toast.as_str() {
                    "undo" => app.say("Harbor Update no longer starts when you sign in."),
                    "error" => app.say_error("Windows refused to change this service: access denied. Click Unlock at the top right."),
                    _ => {}
                }
                if let (Some(t), "undo") = (&mut app.toast, toast.as_str()) {
                    t.undo = true;
                }
                Ok(Box::new(Demo { app, out, frames: 0 }))
            }),
        )
    }

    /// The real figures, read once, in a window that cannot act on them.
    fn real_pc(ctx: &egui::Context, theme: ThemeMode) -> App {
        let shared = Arc::new(Mutex::new(WatchShared::new(AppConfig::default())));
        let mut app = App::with_state(shared, Arc::new(AtomicBool::new(false)), true);
        app.demo = true;
        app.theme = theme;
        app.dress(ctx);
        let snap = crate::memory::capture_snapshot().expect("memory can be read");
        for (key, info) in crate::apps::AppBook::default().learn(&snap.groups) {
            app.faces.insert(key, make_face(ctx, info));
        }
        let scan = crate::audit::scan();
        let commands = scan.startup.iter().map(|i| &i.command).chain(scan.services.iter().map(|s| &s.binary_path));
        for path in commands.filter_map(|c| crate::apps::program_of(c)) {
            let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
            app.files.insert(path.clone(), make_face(ctx, crate::apps::describe(&name, Some(path))));
        }
        app.accept_snapshot(snap);
        app.accept_scan(scan);
        app
    }

    impl eframe::App for Demo {
        fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
            self.app.update(ctx, frame);
            let Some(out) = &self.out else { return };
            self.frames += 1;
            ctx.request_repaint(); // run through the opening animations
            if self.frames == 60 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
            }
            let shot = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(image) = shot {
                let mut bytes = Vec::new();
                bytes.extend((image.size[0] as u32).to_le_bytes());
                bytes.extend((image.size[1] as u32).to_le_bytes());
                bytes.extend(image.pixels.iter().flat_map(|c| c.to_array()));
                std::fs::write(out, bytes).expect("the picture can be written");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}
