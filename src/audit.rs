//! The full scan and the findings drawn from it.
//!
//! [`Scan`] holds everything about how the PC is set up: startup apps, services, drivers, page
//! file, history. It takes about a second, so it runs on a worker thread when the window opens
//! and after every change. [`findings`] turns it, together with the live figures, into the few
//! things worth telling the user. A source that cannot be read is reported and never replaced by
//! an empty list, because "no services found" and "could not look" are different answers.

use std::path::{Component, Path};

use windows_sys::Win32::System::Services::SERVICE_AUTO_START;

use crate::autostart::{self, Autostart};
use crate::memory::{self, Breakdown, MemorySnapshot, GB, MB};
use crate::pagefile::{self, PagefileReport};
use crate::services::{self, ServiceInfo};
use crate::startup::{self, StartupItem};
use crate::undo::{self, UndoEntry};
use crate::watch::Growth;
use crate::format;

/// A startup app the user switched off whose Windows service still starts by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ghost {
    pub startup_name: String,
    pub service_name: String,
}

pub struct Scan {
    pub startup: Vec<StartupItem>,
    pub services: Vec<ServiceInfo>,
    pub drivers: Vec<ServiceInfo>,
    pub ghosts: Vec<Ghost>,
    pub overlaps: Vec<Overlap>,
    pub pagefile: Option<PagefileReport>,
    pub history: Vec<UndoEntry>,
    pub autostart: Autostart,
    /// What could not be read, in words.
    pub errors: Vec<String>,
}

/// Reads everything. Blocking: call it from a worker thread.
pub fn scan() -> Scan {
    let mut errors = Vec::new();
    // Keeps going when one source fails and remembers which one it was.
    fn or_note<T>(errors: &mut Vec<String>, what: &str, result: Result<Vec<T>, String>) -> Vec<T> {
        result.unwrap_or_else(|e| {
            errors.push(format!("{what}: {e}"));
            Vec::new()
        })
    }
    let startup = startup::list_startup_items();
    let services = or_note(&mut errors, "Services", services::list_services(true));
    let drivers = or_note(&mut errors, "Drivers", services::list_active_third_party_drivers());
    let history = or_note(&mut errors, "History", undo::load_history());
    let pagefile = match memory::capture_quick_stats() {
        Ok(quick) => Some(pagefile::inspect_pagefile(&quick)),
        Err(e) => {
            errors.push(format!("Page file: {e}"));
            None
        }
    };
    if let Some(p) = &pagefile {
        errors.extend(p.errors.iter().cloned());
    }
    Scan {
        ghosts: find_ghosts(&startup, &services),
        overlaps: find_overlaps(&services, &drivers),
        startup,
        services,
        drivers,
        pagefile,
        history,
        autostart: autostart::state(),
        errors,
    }
}

// ------------------------------------------------------------------------------------------------
// Ghost services
// ------------------------------------------------------------------------------------------------

/// Words that say nothing about which product something belongs to.
const EMPTY_WORDS: &[&str] = &[
    "microsoft", "google", "adobe", "nvidia", "intel", "realtek", "logitech", "samsung", "dell",
    "lenovo", "asus", "acer", "update", "updater", "service", "services", "helper", "application",
    "tray", "launcher", "desktop", "agent", "client", "windows", "background", "manager", "software",
    "startup", "task", "system", "assistant", "monitor", "server", "engine", "host",
];

/// Splits "CloudflareWARP Service" into its words: whole tokens first, then their camel-case
/// parts. Short and meaningless words are left out.
fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut keep = |word: &str| {
        let word = word.to_lowercase();
        if word.chars().count() >= 4 && !EMPTY_WORDS.contains(&word.as_str()) && !out.contains(&word) {
            out.push(word);
        }
    };
    for token in text.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()) {
        keep(token);
        let mut part = String::new();
        let mut previous_lower = false;
        for c in token.chars() {
            // A capital after a small letter, or the first digit, starts a new word.
            if (c.is_uppercase() && previous_lower) || (c.is_ascii_digit() && !part.ends_with(|p: char| p.is_ascii_digit())) {
                keep(&std::mem::take(&mut part));
            }
            previous_lower = c.is_lowercase();
            part.push(c);
        }
        keep(&part);
    }
    out
}

/// The product folder of a program: `C:\Program Files\Mullvad VPN\...` gives `mullvad vpn`.
fn product_folder(command: &str) -> Option<String> {
    let path = command.trim().trim_start_matches('"');
    let parts: Vec<String> = Path::new(path)
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect();
    // Only folders under Program Files name a product; anything else would match by accident.
    (parts.len() > 2 && parts[0].starts_with("program files") && !EMPTY_WORDS.contains(&parts[1].as_str())
        && parts[1] != "common files" && parts[1] != "windowsapps")
        .then(|| parts[1].clone())
}

fn find_ghosts(startup: &[StartupItem], services: &[ServiceInfo]) -> Vec<Ghost> {
    let mut out: Vec<Ghost> = Vec::new();
    for item in startup.iter().filter(|i| !i.enabled) {
        // The same app can have a second entry that is still on; then nothing was switched off.
        let item_words = words(&item.name);
        let Some(product) = item_words.first() else { continue };
        let folder = product_folder(&item.command);
        for svc in services {
            // Manual services are already dealt with, and protected ones are never offered.
            if !svc.is_running || svc.start_type != SERVICE_AUTO_START || svc.protected {
                continue;
            }
            let svc_words = words(&format!("{} {}", svc.name, svc.display_name));
            // The whole name or its first part: "WarpTray" belongs to "CloudflareWARP".
            let camel = item_words.iter().skip(1).find(|w| product.starts_with(w.as_str()));
            let same_name = svc_words.contains(product) || camel.is_some_and(|w| svc_words.contains(w));
            let same_folder = folder.is_some() && folder == product_folder(&svc.binary_path);
            if (same_name || same_folder) && !out.iter().any(|g| g.service_name == svc.name) {
                out.push(Ghost { startup_name: item.name.clone(), service_name: svc.name.clone() });
            }
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// Overlapping network and security software
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Vpn,
    Antivirus,
}

/// Two or more products of one kind running side by side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    pub kind: Kind,
    pub vendors: Vec<String>,
}

/// (text in a service or driver name, vendor, kind). The first match wins, so a vendor's VPN
/// stands before its antivirus.
const VENDORS: &[(&str, &str, Kind)] = &[
    ("mullvad", "Mullvad", Kind::Vpn),
    ("cloudflarewarp", "Cloudflare WARP", Kind::Vpn),
    ("cloudflare warp", "Cloudflare WARP", Kind::Vpn),
    ("protonvpn", "Proton VPN", Kind::Vpn),
    ("proton vpn", "Proton VPN", Kind::Vpn),
    ("nordvpn", "NordVPN", Kind::Vpn),
    ("expressvpn", "ExpressVPN", Kind::Vpn),
    ("tailscale", "Tailscale", Kind::Vpn),
    ("zerotier", "ZeroTier", Kind::Vpn),
    ("bdvpn", "Bitdefender VPN", Kind::Vpn),
    ("bitdefender vpn", "Bitdefender VPN", Kind::Vpn),
    ("bitdefender", "Bitdefender", Kind::Antivirus),
    ("kaspersky", "Kaspersky", Kind::Antivirus),
    ("eset", "ESET", Kind::Antivirus),
    ("mcafee", "McAfee", Kind::Antivirus),
    ("norton", "Norton", Kind::Antivirus),
    ("avast", "Avast", Kind::Antivirus),
    ("malwarebytes", "Malwarebytes", Kind::Antivirus),
    ("sophos", "Sophos", Kind::Antivirus),
];

fn find_overlaps(services: &[ServiceInfo], drivers: &[ServiceInfo]) -> Vec<Overlap> {
    // Only what is running counts: an installed VPN that is switched off costs nothing.
    let texts = services.iter().filter(|s| s.is_running).chain(drivers).map(|s| {
        format!("{} {} {}", s.name, s.display_name, s.company.as_deref().unwrap_or("")).to_lowercase()
    });
    let mut found: Vec<(Kind, &str)> = Vec::new();
    for text in texts {
        let hit = VENDORS.iter().find(|(mark, ..)| {
            text.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(mark)) || (mark.contains(' ') && text.contains(mark))
        });
        if let Some((_, vendor, kind)) = hit {
            if !found.contains(&(*kind, vendor)) {
                found.push((*kind, vendor));
            }
        }
    }
    [Kind::Vpn, Kind::Antivirus]
        .into_iter()
        .filter_map(|kind| {
            let vendors: Vec<String> =
                found.iter().filter(|(k, _)| *k == kind).map(|(_, v)| v.to_string()).collect();
            (vendors.len() >= 2).then_some(Overlap { kind, vendors })
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------
// Findings
// ------------------------------------------------------------------------------------------------

/// Where a finding leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lead {
    /// Select this program (lowercase name) on the Memory page.
    App(String),
    Services,
    System,
}

/// One thing worth knowing, in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub title: String,
    pub detail: String,
    /// True when ignoring it can make apps fail.
    pub urgent: bool,
    pub lead: Lead,
}

/// Everything worth telling, most important first. `title_of` turns a program name into the name
/// people know it by.
pub fn findings(
    snap: &MemorySnapshot,
    scan: Option<&Scan>,
    growing: &[Growth],
    title_of: impl Fn(&str) -> String,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let q = &snap.quick;
    if q.commit_limit_bytes > 0 && q.commit_total_bytes * 100 / q.commit_limit_bytes >= 90 {
        out.push(Finding {
            title: "Apps may soon fail to open".into(),
            detail: format!(
                "Windows has promised apps {} of the {} that memory and page file can hold together. Close something large, or let Windows manage the page file.",
                format::fmt_bytes(q.commit_total_bytes),
                format::fmt_bytes(q.commit_limit_bytes)
            ),
            urgent: true,
            lead: Lead::System,
        });
    }
    for g in growing.iter().take(2) {
        out.push(Finding {
            title: format!("{} keeps growing", title_of(&g.key)),
            detail: format!(
                "From {} to {} in {}, without ever giving any back. Restarting it frees the difference.",
                format::fmt_bytes(g.from_bytes),
                format::fmt_bytes(g.to_bytes),
                format::duration(g.minutes as i64 * 60)
            ),
            urgent: false,
            lead: Lead::App(g.key.clone()),
        });
    }
    if snap.kernel_nonpaged_bytes >= GB {
        out.push(Finding {
            title: format!("Drivers and Windows itself hold {}", format::fmt_bytes(snap.kernel_nonpaged_bytes)),
            detail: "This memory can never move to disk. A few hundred MB is usual; more often points to a VPN, antivirus or network driver.".into(),
            urgent: false,
            lead: Lead::System,
        });
    }
    let Some(scan) = scan else { return out };
    if !scan.ghosts.is_empty() {
        let first = &scan.ghosts[0].startup_name;
        out.push(Finding {
            title: if scan.ghosts.len() == 1 {
                format!("{first} is off, but its service still starts")
            } else {
                format!("{} apps are off, but their services still start", scan.ghosts.len())
            },
            detail: "You switched the app off at startup. A part of it still starts with Windows and stays in memory.".into(),
            urgent: false,
            lead: Lead::Services,
        });
    }
    for o in &scan.overlaps {
        out.push(Finding {
            title: format!("{} run at the same time", format::list(&o.vendors)),
            detail: match o.kind {
                Kind::Vpn => "Every VPN loads its own network driver. Running one at a time saves memory and avoids connection trouble.".into(),
                Kind::Antivirus => "Two security products check every file twice and can block each other. One is enough.".into(),
            },
            urgent: false,
            lead: Lead::Services,
        });
    }
    let wsl = snap.groups.iter().find(|g| g.key == "vmmemwsl" || g.key == "vmmem").map_or(0, |g| g.ram_bytes);
    if wsl >= 2 * GB && scan.pagefile.as_ref().is_some_and(|p| p.wsl_current_memory.is_none()) {
        out.push(Finding {
            title: format!("WSL holds {} and has no limit", format::fmt_bytes(wsl)),
            detail: "Without a limit it may take up to half of this PC's memory.".into(),
            urgent: false,
            lead: Lead::System,
        });
    }
    if let Some(p) = &scan.pagefile {
        if p.errors.is_empty() && p.live_files.is_empty() {
            out.push(Finding {
                title: "There is no page file".into(),
                detail: "When memory runs out, apps close without warning instead of slowing down.".into(),
                urgent: true,
                lead: Lead::System,
            });
        }
    }
    out.sort_by_key(|f| !f.urgent); // stable: keeps the order above within each group
    out
}

/// One sentence under the big number: where most of the memory went.
pub fn verdict(snap: &MemorySnapshot, parts: &Breakdown, biggest: Option<(&str, u64)>) -> String {
    use memory::Pressure::*;
    let total = format::fmt_bytes(snap.quick.total_physical_bytes);
    match (snap.quick.pressure(), biggest) {
        (Low, Some((name, bytes))) => format!("Memory is nearly full. {name} alone uses {} of {total}.", format::fmt_bytes(bytes)),
        (Low, None) => format!("Memory is nearly full: apps and Windows use most of the {total}."),
        (Tight, Some((name, bytes))) => format!("Getting tight. The biggest app is {name} with {}.", format::fmt_bytes(bytes)),
        (Tight, None) => "Getting tight.".to_string(),
        (Fine, _) if parts.cache > 512 * MB => format!(
            "Plenty for more apps. {} of it holds files Windows keeps ready and gives up at once.",
            format::fmt_bytes(parts.cache)
        ),
        (Fine, _) => "Plenty for more apps.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, command: &str, enabled: bool) -> StartupItem {
        StartupItem {
            name: name.into(),
            command: command.into(),
            scope: "HKCU".into(),
            source_label: "HKCU\\Run".into(),
            approved_subkey: String::new(),
            enabled,
            protected: false,
        }
    }

    fn service(name: &str, display: &str, path: &str) -> ServiceInfo {
        ServiceInfo {
            name: name.into(),
            display_name: display.into(),
            binary_path: path.into(),
            is_running: true,
            start_type: SERVICE_AUTO_START,
            start_type_label: "Automatic".into(),
            is_third_party: true,
            protected: false,
            note: None,
            company: None,
        }
    }

    #[test]
    fn a_ghost_needs_a_matching_word_and_not_just_shared_letters() {
        let services = [
            service("CloudflareWARP", "Cloudflare WARP", r"C:\Program Files\Cloudflare\Cloudflare WARP\warp-svc.exe"),
            service("OneSyncSvc", "Sync Host", r"D:\x\sync.exe"),
            service("DiscoveryAgent", "Network Discovery", r"D:\y\d.exe"),
        ];
        let off = [item("WarpTray", "", false), item("OneDrive", "", false), item("Discord", "", false)];
        let found = find_ghosts(&off, &services);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].service_name, "CloudflareWARP");
        assert!(find_ghosts(&[item("WarpTray", "", true)], &services).is_empty(), "still on: no ghost");
    }

    #[test]
    fn a_shared_program_folder_also_counts() {
        let services = [service("mvd", "Tunnel daemon", r#""C:\Program Files\Mullvad VPN\resources\d.exe" --run"#)];
        let off = [item("net.app", r#""C:\Program Files\Mullvad VPN\gui.exe""#, false)];
        assert!(find_ghosts(&off, &services).is_empty(), "a name without a usable word is skipped");
        let off = [item("Tunnelapp", r#""C:\Program Files\Mullvad VPN\gui.exe""#, false)];
        assert_eq!(find_ghosts(&off, &services).len(), 1);
    }

    #[test]
    fn one_vendor_is_never_an_overlap() {
        let bitdefender = [
            service("bdredline", "Bitdefender RedLine Service", ""),
            service("VSSERV", "Bitdefender Virus Shield", ""),
            service("BDVpnService", "Bitdefender VPN", ""),
        ];
        assert!(find_overlaps(&bitdefender, &[]).is_empty());
        let mut two = bitdefender.to_vec();
        two.push(service("MullvadVPN", "Mullvad VPN Service", ""));
        let found = find_overlaps(&two, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].vendors, ["Bitdefender VPN", "Mullvad"]);
        two[3].is_running = false;
        assert!(find_overlaps(&two, &[]).is_empty(), "installed but not running");
    }

    #[test]
    fn a_real_scan_finishes() {
        let s = scan();
        assert!(!s.services.is_empty() || !s.errors.is_empty());
    }
}
