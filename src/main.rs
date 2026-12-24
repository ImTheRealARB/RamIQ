//! RamIQ: a small native memory tool for Windows, with a window and a tray icon.
//!
//! In release builds `windows_subsystem = "windows"` keeps the black console window away.
//!
//! Where things are:
//! - `ui/`          the window (`eframe`/`egui`); only draws, never touches Windows directly
//! - `tray.rs`      tray icon, menu and notifications, on their own thread
//! - `watch.rs`     Auto-Pilot, the 24 hour chart and leak detection, on their own thread
//! - `memory.rs`    who uses how much memory
//! - `apps.rs`      real names and icons of programs, and which ones are off limits
//! - `trim.rs`      cleaning; `efficiency.rs` Efficiency mode
//! - `startup.rs`, `services.rs`, `pagefile.rs`  what the user can change, always with undo
//! - `audit.rs`     the full scan and the findings drawn from it
//! - `undo.rs`      the journal that makes every change reversible
//! - `winapi/`      the only place with `unsafe` calls into Windows

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The demo build leaves out everything that acts on the PC, so much of the code is unused there.
#![cfg_attr(feature = "demo", allow(dead_code, unused_imports))]

mod apps;
mod audit;
mod autostart;
mod config;
mod efficiency;
mod format;
mod memory;
mod pagefile;
mod services;
mod startup;
mod store;
mod tray;
mod trim;
mod ui;
mod undo;
mod watch;
mod winapi;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};


#[cfg(feature = "demo")]
fn main() -> eframe::Result<()> {
    ui::demo::run()
}

#[cfg(not(feature = "demo"))]
fn main() -> eframe::Result<()> {
    // Internal flags: `--tray` (or `--minimized`) starts without a window, `--elevated` marks the
    // restart as administrator, which waits for the old process to let go first.
    let args: Vec<String> = std::env::args().collect();
    let start_in_tray = args.iter().any(|a| a == "--tray" || a == "--minimized");
    let elevated_handoff = args.iter().any(|a| a == "--elevated");

    let Some(_single_instance) = winapi::acquire_single_instance(elevated_handoff) else {
        // Already running: ask that one to show its window.
        winapi::signal_existing_instance_show();
        return Ok(());
    };

    let (cfg, mut warning) = config::load_config();
    let mut state = watch::WatchShared::new(cfg);
    if let Err(e) = state.open_files() {
        warning.get_or_insert(e);
    }
    state.nudge = winapi::create_nudge_event();
    if let Some(text) = &warning {
        state.push_log(text.clone());
    }
    state.warning = warning;
    let shared = Arc::new(Mutex::new(state));
    let quit = Arc::new(AtomicBool::new(false));
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let link = Arc::new(tray::WindowLink { ctx: Mutex::new(None), wake: wake_tx, main_thread: winapi::current_thread_id() });

    let watchdog = watch::spawn_watchdog_thread(Arc::clone(&shared), Arc::clone(&quit));
    let tray = tray::spawn_tray_thread(tray::TrayJob {
        link: Arc::clone(&link),
        shared: Arc::clone(&shared),
        quit: Arc::clone(&quit),
        wake_event: winapi::create_wake_event(),
    });

    // The window exists only while it is open. Closing it to the tray returns from `run_native`,
    // which frees the graphics context, fonts and interface threads. It also avoids an eframe
    // 0.29 bug where a hidden window keeps one processor core busy.
    let mut result = Ok(());
    let mut open_now = !start_in_tray;
    loop {
        if !open_now {
            wait_in_tray(&wake_rx);
        }
        if quit.load(Ordering::SeqCst) {
            break;
        }
        result = run_window(&shared, &quit, &link);
        // Clicks on the tray icon that were meant for the window that just closed. Emptied before
        // `ctx` is cleared, so a click after that point still opens a new window.
        while wake_rx.try_recv().is_ok() {}
        *link.ctx.lock().unwrap_or_else(|p| p.into_inner()) = None;
        // Without a tray icon there would be no way back to a closed window.
        if result.is_err() || quit.load(Ordering::SeqCst) || !watch::lock(&shared).tray_ready {
            break;
        }
        winapi::trim_current_process_working_set();
        open_now = false;
    }

    // Both threads have something to put back: the tray its icon, Auto-Pilot the speed of the
    // apps it slowed down. So wait for them before ending.
    quit.store(true, Ordering::SeqCst);
    watchdog.thread().unpark();
    watch::lock(&shared).poke_tray();
    let _ = watchdog.join();
    let _ = tray.join();
    result
}

/// Sleeps until the window is wanted again, while still answering window messages.
///
/// Not a plain `recv()`: closing the window only posts a "destroy yourself" message, so without
/// this loop the closed window would stay on screen, frozen. Windows also sends messages to every
/// program (a new theme, for example) and calls one that never answers "not responding".
fn wait_in_tray(wake: &mpsc::Receiver<()>) {
    loop {
        winapi::pump_messages();
        if wake.try_recv().is_ok() {
            return;
        }
        winapi::wait_for_events_or_messages(&[], u32::MAX);
    }
}

/// Opens the window and returns when it closes, to the tray or for good.
fn run_window(
    shared: &Arc<Mutex<watch::WatchShared>>,
    quit: &Arc<AtomicBool>,
    link: &Arc<tray::WindowLink>,
) -> eframe::Result<()> {
    let size = watch::lock(shared).config.window;
    let options = eframe::NativeOptions { viewport: ui::window(size), ..Default::default() };
    let (shared, quit, link) = (Arc::clone(shared), Arc::clone(quit), Arc::clone(link));
    eframe::run_native(
        "RamIQ",
        options,
        Box::new(move |cc| {
            *link.ctx.lock().unwrap_or_else(|p| p.into_inner()) = Some(cc.egui_ctx.clone());
            Ok(Box::new(ui::App::new(cc, shared, quit)))
        }),
    )
}
