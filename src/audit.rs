//! Deep root-cause memory audit (`audit.rs`).
//!
//! Combines all diagnostics into one prioritized report:
//! 1. Physical RAM, Virtual Commit, Standby Cache, Memory Compression, Non-Paged Pool
//! 2. Enabled Startup Apps (classic Run + Startup Folders + Microsoft Store UWP tasks)
//! 3. Third-Party Auto-Start Background Services
//! 4. "Ghost Services" (apps disabled in Startup whose Automatic Windows Service still runs on boot)
//! 5. Active Third-Party Kernel Drivers & Overlapping VPN/AV Stacks (Non-Paged Pool culprits)
//! 6. Pagefile Studio, SysMain, Kernel Flags, & WSL2 `.wslconfig` checks

use serde::Serialize;
use windows_sys::Win32::System::Services::SERVICE_AUTO_START;

use crate::memory::MemorySnapshot;
use crate::pagefile::PagefileReport;
use crate::services::ServiceInfo;
use crate::startup::StartupItem;
use crate::{memory, pagefile, services, startup};

#[derive(Debug, Clone, Serialize)]
pub struct AuditReport {
    pub memory: MemorySnapshot,
    pub enabled_startup: Vec<StartupItem>,
    pub disabled_startup_count: usize,
    pub running_third_party_services: Vec<ServiceInfo>,
    pub ghost_services: Vec<(String, String)>, // (startup_name, service_name)
    pub third_party_drivers: Vec<ServiceInfo>,
    pub overlapping_vpn_av: Vec<String>,
    pub pagefile: PagefileReport,
}

/// Builds an `AuditReport` reusing already-captured startup & service lists (avoids duplicate Win32 scans).
pub fn build_audit(
    mem: MemorySnapshot,
    all_startup: &[StartupItem],
    all_third_party_svcs: &[ServiceInfo],
) -> Result<AuditReport, String> {
    let enabled_startup: Vec<StartupItem> =
        all_startup.iter().filter(|i| i.enabled).cloned().collect();
    let disabled_startup: Vec<&StartupItem> =
        all_startup.iter().filter(|i| !i.enabled).collect();

    let running_third_party_services: Vec<ServiceInfo> = all_third_party_svcs
        .iter()
        .filter(|s| s.is_running)
        .cloned()
        .collect();

    // Detect "ghost services": apps the user disabled in Startup, but whose Windows Service
    // is STILL set to Automatic and running in the background.
    let mut ghost_services = Vec::new();
    for st in &disabled_startup {
        let st_key = normalize_token(&st.name);
        if st_key.len() < 4 {
            continue;
        }
        for svc in &running_third_party_services {
            // Only flag Automatic services that RamIQ is allowed to change. Manual ones were
            // already switched; protected ones (Windows, security suites) are never offered.
            if svc.start_type != SERVICE_AUTO_START || svc.protected {
                continue;
            }
            let svc_key = normalize_token(&svc.name);
            let disp_key = normalize_token(&svc.display_name);
            let name_match = svc_key.len() >= 4
                && (svc_key.contains(&st_key) || st_key.contains(&svc_key));
            let disp_match = disp_key.len() >= 4 && disp_key.contains(&st_key);

            if (name_match || disp_match)
                && !ghost_services
                    .iter()
                    .any(|(_, sn): &(String, String)| sn == &svc.name)
            {
                ghost_services.push((st.name.clone(), svc.name.clone()));
            }
        }
    }

    let third_party_drivers = services::list_active_third_party_drivers().unwrap_or_default();

    // Detect overlapping VPN / security stacks (a top cause of 1 GB+ Non-Paged Pool)
    let mut stacks: Vec<String> = Vec::new();
    let vpn_av_markers = [
        ("mullvad", "Mullvad VPN"),
        ("cloudflare", "Cloudflare WARP"),
        ("proton", "Proton VPN"),
        ("bdvpn", "Bitdefender VPN"),
        ("bdredline", "Bitdefender Agent"),
        ("bdagent", "Bitdefender Security"),
        ("nordvpn", "NordVPN"),
        ("expressvpn", "ExpressVPN"),
        ("tailscale", "Tailscale"),
        ("zerotier", "ZeroTier"),
    ];
    for (kw, label) in vpn_av_markers {
        let found_in_svc = running_third_party_services.iter().any(|s| {
            let h = format!("{} {}", s.name, s.display_name).to_lowercase();
            h.contains(kw)
        });
        let found_in_drv = third_party_drivers.iter().any(|d| {
            let h = format!("{} {}", d.name, d.display_name).to_lowercase();
            h.contains(kw)
        });
        let found_in_proc = mem
            .top_processes
            .iter()
            .any(|p| p.name.to_lowercase().contains(kw));
        let found_in_startup = enabled_startup
            .iter()
            .any(|i| i.name.to_lowercase().contains(kw));
        if found_in_svc || found_in_drv || found_in_proc || found_in_startup {
            stacks.push(label.to_string());
        }
    }

    let pf = pagefile::inspect_pagefile_with_snapshot(&mem);

    Ok(AuditReport {
        memory: mem,
        enabled_startup,
        disabled_startup_count: disabled_startup.len(),
        running_third_party_services,
        ghost_services,
        third_party_drivers,
        overlapping_vpn_av: stacks,
        pagefile: pf,
    })
}

/// Runs a standalone full read-only audit (captures fresh snapshot, startup list, and services).
#[allow(dead_code)]
pub fn run_audit() -> Result<AuditReport, String> {
    let mem = memory::capture_snapshot(0)?;
    let all_startup = startup::list_startup_items();
    let all_third_party_svcs = services::list_services(true)?;
    build_audit(mem, &all_startup, &all_third_party_svcs)
}

fn normalize_token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
