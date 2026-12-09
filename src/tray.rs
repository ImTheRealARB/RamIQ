//! Native Windows System Tray icon, live color-coded gauge icon renderer, and tray menu.
//!
//! Why the tray runs on its own dedicated Win32 message-loop thread:
//! When the main `eframe` GUI window is hidden to the System Tray (`Visible(false)`),
//! `eframe` stops running its per-frame `update()` loop to save CPU.
//! Running the tray icon on its own thread with a lightweight Win32 `GetMessageW` +
//! 250ms `SetTimer` loop guarantees:
//! 1. Tray clicks and right-click menu items respond instantaneously even when hidden.
//! 2. Tooltip and color-coded RAM icon update automatically in the background.
//! 3. Clicking "Open RamIQ" (or launching a second `ramiq.exe`) immediately wakes the window.

use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc, Mutex,
};
use std::thread;

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, SetTimer, TranslateMessage, MSG, WM_TIMER,
};

use crate::trim::{self, TrimOptions};
use crate::watch::WatchShared;
use crate::{config, winapi};

/// Renders a crisp 32x32 RGBA rounded badge with a color-coded RAM pressure ring.
/// - Emerald green: < 65% used
/// - Warm amber   : 65% - 84% used
/// - Coral red    : >= 85% used
pub fn render_gauge_rgba(used_pct: f64) -> Vec<u8> {
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    let (ar, ag, ab): (u8, u8, u8) = if used_pct >= 85.0 {
        (239, 68, 68) // Coral red (#EF4444)
    } else if used_pct >= 65.0 {
        (245, 158, 11) // Warm amber (#F59E0B)
    } else {
        (34, 197, 94) // Emerald green (#22C55E)
    };

    let cx = 15.5_f32;
    let cy = 15.5_f32;
    let fill_frac = (used_pct as f32 / 100.0).clamp(0.05, 1.0);

    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = (y * SIZE + x) * 4;
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let dist = (dx * dx + dy * dy).sqrt();

            // Outer circular dark-carbon badge (radius 15px)
            if dist <= 15.0 {
                let alpha = if dist > 14.0 {
                    ((15.0 - dist) * 255.0).clamp(0.0, 255.0) as u8
                } else {
                    255
                };

                // Neutral dark carbon #16181D (zero purple)
                let mut r = 22u8;
                let mut g = 24u8;
                let mut b = 29u8;

                // Circular progress ring between radius 9.5 and 13.5
                if (9.5..=13.5).contains(&dist) {
                    let mut angle = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
                    if angle < 0.0 {
                        angle += std::f32::consts::TAU;
                    }
                    let frac = angle / std::f32::consts::TAU;
                    if frac <= fill_frac {
                        r = ar;
                        g = ag;
                        b = ab;
                    } else {
                        r = 45;
                        g = 52;
                        b = 64;
                    }
                } else if dist <= 5.5 {
                    r = ar;
                    g = ag;
                    b = ab;
                }

                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = alpha;
            }
        }
    }
    rgba
}

/// Builds an `egui::IconData` for the main window taskbar/titlebar icon.
pub fn build_window_icon() -> egui::IconData {
    egui::IconData {
        rgba: render_gauge_rgba(45.0),
        width: 32,
        height: 32,
    }
}

/// Spawns the dedicated Windows System Tray thread.
pub fn spawn_tray_thread(
    link: Arc<WindowLink>,
    shared: Arc<Mutex<WatchShared>>,
    quit_flag: Arc<AtomicBool>,
    wake_event: Option<winapi::SendHandle>,
) {
    thread::spawn(move || {
        // Build right-click context menu
        let menu = Menu::new();
        let item_open = MenuItem::new("Open RamIQ", true, None);
        let item_status = MenuItem::new("RAM: Loading...", false, None);
        // Quick Clean is admin-only now (it no longer trims apps), and elevation is fixed for the
        // life of the process, so a standard-user tray shows the item disabled with the reason.
        let item_purge = if winapi::is_admin() {
            MenuItem::new("Quick Clean", true, None)
        } else {
            MenuItem::new("Quick Clean (needs admin)", false, None)
        };
        let item_toggle_watch = MenuItem::new("Toggle Auto-Pilot", true, None);
        let item_quit = MenuItem::new("Quit RamIQ", true, None);

        let _ = menu.append(&item_open);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_status);
        let _ = menu.append(&item_purge);
        let _ = menu.append(&item_toggle_watch);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let initial_icon = Icon::from_rgba(render_gauge_rgba(45.0), 32, 32)
            .expect("32x32 RGBA icon must be valid");

        let tray = match TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("RamIQ — Smart Windows RAM Optimizer")
            .with_icon(initial_icon)
            .build()
        {
            Ok(t) => t,
            Err(e) => {
                if let Ok(mut g) = shared.lock() {
                    g.push_log(format!("System tray init failed: {e}"));
                }
                if let Some(ev) = wake_event {
                    winapi::close_send_handle(ev);
                }
                return;
            }
        };

        let open_id = item_open.id().clone();
        let purge_id = item_purge.id().clone();
        let toggle_id = item_toggle_watch.id().clone();
        let quit_id = item_quit.id().clone();

        let menu_rx = MenuEvent::receiver();
        let tray_rx = TrayIconEvent::receiver();

        let mut last_bucket: i32 = -1;
        let mut last_tooltip = String::new();
        let mut last_watch_on: Option<bool> = None;
        let clean_in_flight = Arc::new(AtomicBool::new(false));

        // Set a 250ms Win32 timer so GetMessageW wakes periodically with 0% busy-wait CPU
        let timer_id = unsafe { SetTimer(null_mut(), 0, 250, None) };
        let mut msg: MSG = unsafe { std::mem::zeroed() };

        loop {
            if quit_flag.load(Ordering::Relaxed) {
                break;
            }

            let ret = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
            if ret <= 0 {
                break;
            }
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            // Drain left-click / double-click tray icon events
            while let Ok(ev) = tray_rx.try_recv() {
                let should_show = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if should_show {
                    link.show();
                }
            }

            // Drain right-click menu selections
            while let Ok(ev) = menu_rx.try_recv() {
                if ev.id == open_id {
                    link.show();
                } else if ev.id == purge_id {
                    // Run Quick Clean on a worker thread so the Win32 tray loop never freezes
                    if !clean_in_flight.swap(true, Ordering::SeqCst) {
                        let shared_bg = Arc::clone(&shared);
                        let link_bg = Arc::clone(&link);
                        let flag_bg = Arc::clone(&clean_in_flight);
                        thread::spawn(move || {
                            let res = trim::run_trim(&TrimOptions::smart_quick_clean());
                            if let Ok(mut g) = shared_bg.lock() {
                                match res {
                                    Ok(out) => {
                                        let summary = out.summary();
                                        g.last_trigger_summary = Some(summary.clone());
                                        g.push_log(format!("Tray Quick Clean: {summary}"));
                                    }
                                    Err(e) => g.push_log(format!("Tray Quick Clean failed: {e}")),
                                }
                            }
                            flag_bg.store(false, Ordering::SeqCst);
                            link_bg.repaint();
                        });
                    }
                } else if ev.id == toggle_id {
                    if let Ok(mut g) = shared.lock() {
                        g.config.watchdog_enabled = !g.config.watchdog_enabled;
                        let state = if g.config.watchdog_enabled { "ON" } else { "OFF" };
                        let _ = config::save_config(&g.config);
                        g.push_log(format!("Tray toggled Auto-Pilot -> {state}"));
                    }
                    link.repaint();
                } else if ev.id == quit_id {
                    quit_flag.store(true, Ordering::SeqCst);
                    link.quit();
                    break;
                }
            }

            // On timer tick, check single-instance wake event + refresh tooltip/icon/menu
            if msg.message == WM_TIMER {
                if let Some(ev) = wake_event {
                    if winapi::poll_wake_event(ev) {
                        link.show();
                    }
                }

                let (summary, used_pct, watch_on) = if let Ok(g) = shared.lock() {
                    (g.tray_summary(), g.last_used_pct, g.config.watchdog_enabled)
                } else {
                    continue;
                };

                if summary != last_tooltip {
                    let _ = tray.set_tooltip(Some(&summary));
                    item_status.set_text(&summary);
                    last_tooltip = summary;
                }

                // Update Auto-Pilot label independently so toggling always reflects immediately
                if last_watch_on != Some(watch_on) {
                    item_toggle_watch.set_text(if watch_on {
                        "Auto-Pilot: ON (Click to Pause)"
                    } else {
                        "Auto-Pilot: OFF (Click to Resume)"
                    });
                    last_watch_on = Some(watch_on);
                }

                let bucket = (used_pct / 5.0).round() as i32;
                if bucket != last_bucket && used_pct > 0.0 {
                    if let Ok(new_icon) = Icon::from_rgba(render_gauge_rgba(used_pct), 32, 32) {
                        let _ = tray.set_icon(Some(new_icon));
                        last_bucket = bucket;
                    }
                }
            }
        }

        if timer_id != 0 {
            unsafe { KillTimer(null_mut(), timer_id) };
        }
        if let Some(ev) = wake_event {
            winapi::close_send_handle(ev);
        }
        drop(tray);
    });
}

/// How the tray thread reaches the UI. The window only exists while it is open: closing it to
/// the tray drops the whole eframe app, and `main` waits on `wake` to build it again.
pub struct WindowLink {
    /// The open window's egui context, or `None` while RamIQ lives only in the tray.
    pub ctx: Mutex<Option<egui::Context>>,
    /// Wakes `main` to open the window (or to notice `quit_flag` and exit).
    pub wake: Sender<()>,
}

impl WindowLink {
    fn open_ctx(&self) -> Option<egui::Context> {
        self.ctx.lock().ok().and_then(|slot| slot.clone())
    }

    /// Brings the window to the front, or asks `main` to open it.
    pub fn show(&self) {
        match self.open_ctx() {
            Some(ctx) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ctx.request_repaint();
            }
            None => {
                // `main` holds the receiver for the life of the process; a send can only fail
                // during shutdown, when there is nothing left to open.
                let _ = self.wake.send(());
            }
        }
    }

    /// Repaints the open window (no-op while in the tray).
    pub fn repaint(&self) {
        if let Some(ctx) = self.open_ctx() {
            ctx.request_repaint();
        }
    }

    /// Closes the window if open and wakes `main`, which sees `quit_flag` and exits.
    pub fn quit(&self) {
        if let Some(ctx) = self.open_ctx() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
        }
        let _ = self.wake.send(());
    }
}
