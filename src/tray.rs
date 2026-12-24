//! The tray icon: a small memory chip that fills up, its menu, and Windows notifications.
//!
//! It runs on its own thread with a Windows message loop, so clicks answer at once no matter what
//! the window or Auto-Pilot is doing. Anything slow (a clean) goes to a worker thread. The thread
//! sleeps until Windows, another thread or a second launch wants something, and looks at the
//! memory figures every five seconds.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::memory::{Pressure, QuickMemoryStats};
use crate::trim::{self, TrimOptions};
use crate::watch::{self, WatchShared};
use crate::winapi::SendHandle;
use crate::{config, format, winapi};

/// How often the icon looks at the figures. Auto-Pilot refreshes them at the same pace.
const REFRESH: Duration = Duration::from_secs(5);
/// Windows may need a while at sign-in before it accepts tray icons. After this long without
/// one, the window opens instead, because RamIQ would otherwise run where nobody can reach it.
const GIVE_UP_AFTER: Duration = Duration::from_secs(90);

/// Draws the chip: a dark body with gold contacts and a window that fills from the bottom with
/// the share of memory in use. Every pixel is averaged from 16 samples, which gives clean edges
/// at any size without a graphics library.
pub fn chip_icon(size: usize, used_pct: f64, pressure: Pressure) -> Vec<u8> {
    const GRID: usize = 4;
    let level = (used_pct as f32 / 100.0).clamp(0.0, 1.0);
    let fill = match pressure {
        Pressure::Fine => [0x4F, 0xB8, 0x8A],
        Pressure::Tight => [0xE8, 0xB0, 0x4A],
        Pressure::Low => [0xEE, 0x5A, 0x47],
    };
    // Colour at a point of the unit square, or None outside the chip.
    let sample = |x: f32, y: f32| -> Option<[u8; 3]> {
        if (0.13..=0.87).contains(&x) && (0.03..=0.97).contains(&y) {
            // Rounded corners: outside the corner circle there is nothing.
            let (dx, dy) = ((x - 0.5).abs() - 0.27, (y - 0.5).abs() - 0.37);
            if dx > 0.0 && dy > 0.0 && dx * dx + dy * dy > 0.01 {
                return None;
            }
            if (0.27..=0.73).contains(&x) && (0.17..=0.83).contains(&y) {
                let filled = (0.83 - y) / 0.66 <= level;
                return Some(if filled { fill } else { [0x3A, 0x42, 0x47] });
            }
            return Some([0x17, 0x1B, 0x1E]);
        }
        let contact = [0.24, 0.5, 0.76].iter().any(|c| (y - c).abs() <= 0.065);
        contact.then_some([0xD9, 0xAE, 0x5B])
    };
    let mut rgba = Vec::with_capacity(size * size * 4);
    for py in 0..size {
        for px in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0u32);
            for i in 0..GRID * GRID {
                let at = |p: usize, s: usize| (p as f32 + (s as f32 + 0.5) / GRID as f32) / size as f32;
                if let Some(c) = sample(at(px, i % GRID), at(py, i / GRID)) {
                    hits += 1;
                    for (s, v) in sum.iter_mut().zip(c) {
                        *s += v as u32;
                    }
                }
            }
            let mean = |s: u32| (s / hits.max(1)) as u8;
            let alpha = (hits * 255 / (GRID * GRID) as u32) as u8;
            rgba.extend([mean(sum[0]), mean(sum[1]), mean(sum[2]), alpha]);
        }
    }
    rgba
}

/// The icon in the taskbar and the window switcher.
pub fn window_icon() -> egui::IconData {
    const SIZE: usize = 128;
    egui::IconData {
        rgba: chip_icon(SIZE, 60.0, Pressure::Fine),
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

/// How the tray reaches the window. The window only exists while it is open: closing it drops
/// the whole interface, and `main` waits on `wake` to build it again.
pub struct WindowLink {
    /// The open window, or `None` while RamIQ lives only in the tray.
    pub ctx: Mutex<Option<egui::Context>>,
    pub wake: Sender<()>,
    /// The thread `main` runs on. It waits for window messages, so it needs one to look at `wake`.
    pub main_thread: u32,
}

impl WindowLink {
    fn open_ctx(&self) -> Option<egui::Context> {
        self.ctx.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Brings the window to the front, or asks `main` to open it.
    pub fn show(&self) {
        if let Some(ctx) = self.open_ctx() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        } else {
            self.wake_main();
        }
    }

    /// `main` holds the receiver as long as the program runs, so sending only fails during
    /// shutdown, when there is nothing left to open.
    fn wake_main(&self) {
        let _ = self.wake.send(());
        winapi::wake_thread(self.main_thread);
    }

    fn repaint(&self) {
        if let Some(ctx) = self.open_ctx() {
            ctx.request_repaint();
        }
    }

    /// Closes the window if open and wakes `main`, which sees the quit flag and ends.
    fn quit(&self) {
        if let Some(ctx) = self.open_ctx() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
        }
        self.wake_main();
    }
}

/// Everything the tray thread works with.
pub struct TrayJob {
    pub link: Arc<WindowLink>,
    pub shared: Arc<Mutex<WatchShared>>,
    pub quit: Arc<AtomicBool>,
    /// Set by a second launch of RamIQ: "show yourself".
    pub wake_event: Option<SendHandle>,
}

pub fn spawn_tray_thread(job: TrayJob) -> JoinHandle<()> {
    thread::Builder::new()
        .name("ramiq-tray".into())
        .spawn(move || run(&job))
        .expect("Windows can start a thread")
}

/// The icon with its menu, once Windows has accepted it.
struct Tray {
    icon: TrayIcon,
    open: MenuItem,
    status: MenuItem,
    clean: MenuItem,
    pilot: CheckMenuItem,
    quit: MenuItem,
    /// What is on screen now, so nothing is redrawn without a change.
    shown: Option<(u32, Pressure)>,
    tooltip: String,
}

impl Tray {
    fn new() -> Result<Self, String> {
        let open = MenuItem::new("Open RamIQ", true, None);
        let status = MenuItem::new("Reading memory", false, None);
        // Admin rights never change while a program runs, so this is decided once.
        let admin = winapi::is_admin();
        let clean = MenuItem::new(if admin { "Quick clean" } else { "Quick clean (needs admin)" }, admin, None);
        let pilot = CheckMenuItem::new("Auto-Pilot", true, false, None);
        let quit = MenuItem::new("Quit RamIQ", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &status,
            &clean,
            &pilot,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left click opens the window; the menu belongs to the right button.
            .with_menu_on_left_click(false)
            .with_tooltip("RamIQ")
            .with_icon(tray_picture(0, Pressure::Fine)?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { icon, open, status, clean, pilot, quit, shown: None, tooltip: String::new() })
    }

    fn refresh(&mut self, quick: Option<QuickMemoryStats>, pilot_on: bool) {
        self.pilot.set_checked(pilot_on);
        let Some(q) = quick else { return };
        let text = format!(
            "{} of {} available",
            format::fmt_bytes(q.available_physical_bytes),
            format::fmt_bytes(q.total_physical_bytes)
        );
        if text != self.tooltip {
            // A failed update shows an old number for five seconds; the next one corrects it.
            let _ = self.icon.set_tooltip(Some(format!("RamIQ: {text}")));
            self.status.set_text(&text);
            self.tooltip = text;
        }
        // Steps of 4%: about one pixel of the level, so the icon is not redrawn for nothing.
        let step = (q.used_pct() / 4.0).round() as u32;
        let next = (step, q.pressure());
        if self.shown != Some(next) {
            if let Ok(picture) = tray_picture(step * 4, next.1) {
                let _ = self.icon.set_icon(Some(picture));
                self.shown = Some(next);
            }
        }
    }
}

fn tray_picture(used_pct: u32, pressure: Pressure) -> Result<Icon, String> {
    // 32 px is what Windows asks for at 200%; it scales down cleanly to 16, 20 and 24.
    Icon::from_rgba(chip_icon(32, used_pct as f64, pressure), 32, 32).map_err(|e| e.to_string())
}

fn run(job: &TrayJob) {
    let nudge = watch::lock(&job.shared).nudge;
    let events: Vec<SendHandle> = job.wake_event.into_iter().chain(nudge).collect();
    let started = Instant::now();
    let mut tray: Option<Tray> = None;
    let mut next_try = started;
    let mut retry_in = Duration::from_secs(1);
    let mut gave_up = false;
    let cleaning = Arc::new(AtomicBool::new(false));

    while !job.quit.load(Ordering::SeqCst) {
        if tray.is_none() && Instant::now() >= next_try {
            match Tray::new() {
                Ok(t) => {
                    tray = Some(t);
                    winapi::open_on_notification_click(job.wake_event);
                    watch::lock(&job.shared).tray_ready = true;
                }
                Err(e) => {
                    next_try = Instant::now() + retry_in;
                    retry_in = (retry_in * 2).min(Duration::from_secs(30));
                    if !gave_up && started.elapsed() >= GIVE_UP_AFTER {
                        gave_up = true;
                        let mut g = watch::lock(&job.shared);
                        let text = format!("Windows did not accept the tray icon, so closing the window quits RamIQ. ({e})");
                        g.push_log(text.clone());
                        g.warning = Some(text);
                        drop(g);
                        job.link.show();
                    }
                }
            }
        }

        if let Some(t) = &mut tray {
            let (quick, pilot_on, notice) = {
                let mut g = watch::lock(&job.shared);
                (g.quick, g.config.watchdog_enabled, g.notice.take())
            };
            t.refresh(quick, pilot_on);
            if let Some(text) = notice {
                if !winapi::show_notification("RamIQ", &text) {
                    watch::lock(&job.shared).push_log(format!("Windows did not show this notification: {text}"));
                }
            }
        }

        let wait = if tray.is_some() { REFRESH } else { next_try.saturating_duration_since(Instant::now()).min(REFRESH) };
        let fired = winapi::wait_for_events_or_messages(&events, wait.as_millis() as u32);
        winapi::pump_messages();
        // Index 0 is the wake event, if there is one; the nudge only had to end the wait.
        if job.wake_event.is_some() && fired == Some(0) {
            job.link.show();
        }
        if let Some(t) = &tray {
            handle_events(job, t, &cleaning);
        }
    }
    // `tray` is dropped here, on its own thread, which takes the icon off the taskbar.
}

fn handle_events(job: &TrayJob, tray: &Tray, cleaning: &Arc<AtomicBool>) {
    while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            job.link.show();
        }
    }
    while let Ok(ev) = MenuEvent::receiver().try_recv() {
        if ev.id == *tray.open.id() {
            job.link.show();
        } else if ev.id == *tray.clean.id() {
            quick_clean(job, cleaning);
        } else if ev.id == *tray.pilot.id() {
            let mut g = watch::lock(&job.shared);
            g.config.watchdog_enabled = !g.config.watchdog_enabled;
            let state = if g.config.watchdog_enabled { "on" } else { "off" };
            g.push_log(format!("Auto-Pilot switched {state} from the tray."));
            if let Err(e) = config::save_config(&g.config) {
                g.notice = Some(e);
            }
            drop(g);
            job.link.repaint();
        } else if ev.id == *tray.quit.id() {
            job.quit.store(true, Ordering::SeqCst);
            job.link.quit();
        }
    }
}

/// Cleans on a worker thread and reports with a notification, since the window may be closed.
fn quick_clean(job: &TrayJob, cleaning: &Arc<AtomicBool>) {
    if cleaning.swap(true, Ordering::SeqCst) {
        return; // one at a time
    }
    let (shared, link, cleaning) = (Arc::clone(&job.shared), Arc::clone(&job.link), Arc::clone(cleaning));
    thread::spawn(move || {
        let text = match trim::run_trim(&TrimOptions::smart_quick_clean()) {
            Ok(out) => out.summary(),
            Err(e) => e,
        };
        let mut g = watch::lock(&shared);
        g.push_log(format!("Quick clean from the tray: {text}"));
        g.notice = Some(text);
        g.poke_tray();
        drop(g);
        cleaning.store(false, Ordering::SeqCst);
        link.repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chip_fills_up_and_turns_red() {
        let count = |rgba: &[u8], c: [u8; 3]| rgba.chunks_exact(4).filter(|p| p[..3] == c).count();
        let green = [0x4F, 0xB8, 0x8A];
        let low = chip_icon(32, 20.0, Pressure::Fine);
        let high = chip_icon(32, 80.0, Pressure::Fine);
        assert_eq!(low.len(), 32 * 32 * 4);
        assert!(count(&high, green) > 3 * count(&low, green));
        assert_eq!(count(&chip_icon(32, 80.0, Pressure::Low), green), 0);
        assert_eq!(low[3], 0, "the corner is transparent");
    }
}
