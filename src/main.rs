//! RamIQ — Lightweight Native Windows GUI & System Tray Memory Optimizer.
//!
//! `#![windows_subsystem = "windows"]` in release builds suppresses the black console
//! window when double-clicking `ramiq.exe` or starting at Windows logon.
//!
//! Architecture:
//! - `ui/`         : Sleek two-theme (`Dark` & `Paper`) `eframe`/`egui` desktop UI
//! - `tray.rs`     : Dedicated Win32 message-loop System Tray icon + live RAM gauge + right-click menu
//! - `watch.rs`    : Background threshold & standby-guard memory watchdog + Windows logon task installer
//! - `config.rs`   : Persistent user settings (`%LOCALAPPDATA%\ramiq\config.json`)
//! - `winapi.rs`   : Safe wrappers around Win32, NTDLL, PDH, EcoQoS, and UAC elevation (`ShellExecuteW`)
//! - `memory.rs`   : Live RAM, commit charge, pools, standby cache, and per-app aggregation
//! - `startup.rs`  : Classic Run + Startup folder + Microsoft Store (UWP) startup apps & reversible toggle
//! - `services.rs` : Third-party services, SysMain, & active kernel drivers audit + safe Manual switcher
//! - `pagefile.rs` : Pagefile studio, kernel memory flags, compression check, & WSL2 `.wslconfig` tuner
//! - `audit.rs`    : Unified root-cause audit (ghost services, overlapping VPN/AV stacks)
//! - `trim.rs`     : Multi-stage smart RAM cleaning (background working set trim, page combine, standby purge) + EcoQoS
//! - `undo.rs`     : Reversible JSON history log (`%LOCALAPPDATA%\ramiq\history.json`)

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audit;
mod config;
mod format;
mod memory;
mod pagefile;
mod services;
mod startup;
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

use eframe::egui;

fn main() -> eframe::Result<()> {
    // Hidden internal flags:
    // - `--tray` / `--minimized`: used by the Windows logon Scheduled Task to boot quietly in tray.
    // - `--elevated`: passed by `relaunch_as_admin()` so the elevated child waits briefly for the
    //   non-admin parent to release the single-instance mutex before taking over.
    let args: Vec<String> = std::env::args().collect();
    let start_in_tray = args.iter().any(|a| a == "--tray" || a == "--minimized");
    let elevated_handoff = args.iter().any(|a| a == "--elevated");

    // Enforce single-instance execution so launching RamIQ again wakes the existing window
    // instead of spawning duplicate tray icons or conflicting background watchdogs.
    let _single_instance_guard = match winapi::acquire_single_instance(elevated_handoff) {
        Some(guard) => guard,
        None => {
            // Another RamIQ instance is already running: ask it to show its window and exit.
            winapi::signal_existing_instance_show();
            return Ok(());
        }
    };

    // Named auto-reset event polled by the tray thread so new launches can wake our window.
    let wake_event = winapi::create_wake_event();

    let cfg = config::load_config();
    let shared = Arc::new(Mutex::new(watch::WatchShared::new(cfg)));
    let quit_flag = Arc::new(AtomicBool::new(false));
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let link = Arc::new(tray::WindowLink { ctx: Mutex::new(None), wake: wake_tx });

    // 1. Lightweight background threshold + standby-guard watchdog.
    watch::spawn_watchdog_thread(Arc::clone(&shared), Arc::clone(&quit_flag));

    // 2. Dedicated Win32 System Tray thread (stays responsive whether or not a window exists).
    tray::spawn_tray_thread(Arc::clone(&link), Arc::clone(&shared), Arc::clone(&quit_flag), wake_event);

    // 3. Window lifecycle. The window exists only while it is open: closing it to the tray
    //    returns from `run_native`, which frees the GL context, fonts and UI threads, so the
    //    tray-resident footprint is just the tray and watchdog threads. eframe keeps one
    //    winit event loop per thread (`run_and_return`), so opening it again is supported.
    //    This also avoids an eframe 0.29 bug where a *hidden* window spins the event loop
    //    at 100% of a core (a repaint that can never be delivered switches winit to Poll).
    let mut open_now = !start_in_tray;
    loop {
        if !open_now {
            // Park until the tray (or a second launch) asks for the window, or for quit.
            if wake_rx.recv().is_err() {
                break;
            }
            while wake_rx.try_recv().is_ok() {}
        }
        if quit_flag.load(Ordering::SeqCst) {
            break;
        }

        run_window(&shared, &quit_flag, &link)?;
        if let Ok(mut slot) = link.ctx.lock() {
            *slot = None;
        }
        if quit_flag.load(Ordering::SeqCst) {
            break;
        }
        // Return the pages the UI touched to Windows while we sit in the tray.
        winapi::trim_current_process_working_set();
        open_now = false;
    }

    // Signal background threads to exit cleanly when the app terminates.
    quit_flag.store(true, Ordering::SeqCst);
    Ok(())
}

/// Opens the window and blocks until it closes (to the tray or for good).
fn run_window(
    shared: &Arc<Mutex<watch::WatchShared>>,
    quit_flag: &Arc<AtomicBool>,
    link: &Arc<tray::WindowLink>,
) -> eframe::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("RamIQ")
        .with_decorations(false)
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([880.0, 580.0])
        .with_icon(tray::build_window_icon());
    let options = eframe::NativeOptions { viewport, ..Default::default() };

    let shared = Arc::clone(shared);
    let quit_flag = Arc::clone(quit_flag);
    let link = Arc::clone(link);
    eframe::run_native(
        "RamIQ",
        options,
        Box::new(move |cc| {
            if let Ok(mut slot) = link.ctx.lock() {
                *slot = Some(cc.egui_ctx.clone());
            }
            Ok(Box::new(ui::RamIQApp::new(cc, shared, quit_flag)))
        }),
    )
}
