//! Windows Services & Kernel Drivers auditor and safe `Manual` switcher.
//!
//! Why this matters for idle RAM:
//! Disabling an app in Task Manager's Startup tab does NOT stop its Windows Service!
//! Many apps (VPNs, OEM suites like Armoury Crate, updaters, remote desktop, secondary AVs)
//! install `Automatic` services that boot silently every time Windows starts — and their
//! kernel drivers lock memory permanently in the Non-Paged Pool.
//!
//! Safety rails:
//! 1. Strict deny-list prevents touching Windows core, security, network, audio, or GPU services.
//! 2. `ramiq` switches optional third-party services to `Manual` (`SERVICE_DEMAND_START`)
//!    instead of `Disabled`, so the app still works when you actually open it.
//! 3. `SysMain` (Superfetch) is managed only via its dedicated SSD-tuning helper.
//! 4. Every change records its prior state in `undo.rs` so it is 100% reversible.

use std::ptr::{null, null_mut};

use serde::Serialize;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_DEPENDENT_SERVICES_RUNNING, ERROR_MORE_DATA, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_NOT_ACTIVE,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, EnumServicesStatusExW,
    OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatusEx, StartServiceW,
    ENUM_SERVICE_STATUS_PROCESSW, QUERY_SERVICE_CONFIGW, SC_ENUM_PROCESS_INFO,
    SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_ACTIVE,
    SERVICE_AUTO_START, SERVICE_BOOT_START, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP,
    SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_DRIVER, SERVICE_NO_CHANGE,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_STATE_ALL,
    SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOPPED, SERVICE_SYSTEM_START, SERVICE_WIN32,
};

use crate::undo::{self, UndoAction};
use crate::winapi;

/// Services that `ramiq` will NEVER modify, even if explicitly requested.
/// Protects core OS stability, Defender/security, display/audio, and networking.
const PROTECTED_SERVICE_KEYWORDS: &[&str] = &[
    "windefend",
    "msmpeng",
    "securityhealth",
    "mpssvc",
    "bfe",
    "wscsvc",
    "audiosrv",
    "audioendpointbuilder",
    "dhcp",
    "dnscache",
    "nlasvc",
    "netman",
    "wlansvc",
    "lanman",
    "rpcss",
    "dcomlaunch",
    "plugplay",
    "power",
    "eventlog",
    "cryptsvc",
    "samss",
    "lsm",
    "trustedinstaller",
    "wuauserv",
    "bits",
    "nvdisplay",
    "amdfendr",
    "igfx",
    "realtek",
];

/// Install folders of third-party antivirus and endpoint-security suites. Their services are
/// protected the same way Defender is: switching an AV engine to Manual can silently leave the
/// PC unprotected, which no amount of saved RAM is worth. Matched against the binary path as
/// whole folder names (with slashes) so short vendor names cannot false-positive.
const THIRD_PARTY_SECURITY_DIRS: &[&str] = &[
    r"\bitdefender",
    r"\kaspersky",
    r"\eset\",
    r"\mcafee",
    r"\norton",
    r"\symantec",
    r"\avast",
    r"\avg\",
    r"\malwarebytes",
    r"\sophos",
    r"\crowdstrike",
    r"\sentinelone",
    r"\trend micro",
    r"\webroot",
    r"\f-secure",
    r"\quick heal",
];

/// Keywords for third-party driver/service categories known to inflate Non-Paged Pool or idle RAM.
/// Kept specific so generic Windows drivers like `kbdclass` never false-positive.
const HEAVY_DRIVER_HINTS: &[(&str, &str)] = &[
    ("wintun", "VPN virtual network adapter (Non-Paged Pool)"),
    ("wireguard", "VPN kernel driver (Non-Paged Pool)"),
    ("cloudflare", "Cloudflare WARP / VPN service"),
    ("mullvad", "Mullvad VPN"),
    ("proton", "Proton VPN / Drive"),
    ("bdagent", "Bitdefender security agent (check for duplicate AV/VPN)"),
    ("bdvpn", "Bitdefender VPN stack"),
    ("bdredline", "Bitdefender Redline service"),
    ("bdfwfpf", "Bitdefender firewall driver"),
    ("bitdefender", "Bitdefender security suite"),
    ("wondershare", "Wondershare background helper"),
    ("ccleaner", "CCleaner background monitor"),
    ("armoury", "ASUS Armoury Crate OEM suite"),
    ("asus", "ASUS OEM background service/driver"),
    ("gamesdk", "ASUS/OEM RGB GameSDK"),
    ("lightingservice", "ASUS AURA RGB lighting service"),
    ("bluestacks", "Android emulator hypervisor/service"),
    ("vbox", "VirtualBox kernel driver"),
    ("vmx", "VMware kernel driver"),
    ("vmmem", "WSL2 / Hyper-V VM"),
    ("coworkvm", "VM / Sandbox helper service"),
    ("codexsandbox", "Sandbox helper service"),
    ("chromoting", "Chrome Remote Desktop always-on host"),
    ("bonjour", "Apple Bonjour network discovery"),
    ("apple mobile", "Apple iTunes/iPhone USB daemon"),
    ("dsaservice", "Intel Driver & Support Assistant"),
    ("dsaupdate", "Intel Driver & Support Updater"),
];

#[derive(Debug, Clone, Serialize)]
pub struct ServiceInfo {
    pub name: String,
    pub display_name: String,
    pub binary_path: String,
    pub is_running: bool,
    pub start_type: u32,
    pub start_type_label: String,
    pub is_third_party: bool,
    pub protected: bool,
    pub note: Option<String>,
    /// Who made it, from the file's version details. Only filled in for drivers.
    pub company: Option<String>,
}

/// Live status of Windows `SysMain` (Superfetch) service for SSD idle-RAM tuning.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SysMainStatus {
    pub exists: bool,
    pub is_running: bool,
    pub start_type: u32,
    pub start_type_label: String,
}

pub fn start_type_name(st: u32) -> &'static str {
    match st {
        SERVICE_BOOT_START => "Boot",
        SERVICE_SYSTEM_START => "System",
        SERVICE_AUTO_START => "Automatic",
        SERVICE_DEMAND_START => "Manual",
        SERVICE_DISABLED => "Disabled",
        _ => "Unknown",
    }
}

/// Lists Windows Win32 services (`third_party_only = true` filters out built-in `C:\Windows\` OS services).
pub fn list_services(third_party_only: bool) -> Result<Vec<ServiceInfo>, String> {
    enum_scm_entries(SERVICE_WIN32, SERVICE_STATE_ALL, third_party_only)
}

/// Lists currently ACTIVE (running) third-party kernel drivers — helpful for investigating high Non-Paged Pool!
pub fn list_active_third_party_drivers() -> Result<Vec<ServiceInfo>, String> {
    let drivers = enum_scm_entries(SERVICE_DRIVER, SERVICE_ACTIVE, false)?;
    // Windows keeps its own and everyone else's drivers in the same folder, so the location says
    // nothing. The company name inside the driver file does.
    let mut found: Vec<ServiceInfo> = drivers
        .into_iter()
        .filter_map(|mut d| {
            let path = driver_file(&d.name, &d.binary_path);
            let company = winapi::version_string(&path, "CompanyName");
            if company.as_deref().is_some_and(|c| c.to_lowercase().contains("microsoft")) {
                return None;
            }
            d.company = company;
            d.binary_path = path;
            Some(d)
        })
        .collect();
    // Grouped by maker; files that name nobody go last.
    found.sort_by_key(|d| {
        (d.company.is_none(), d.company.clone().unwrap_or_default().to_lowercase(), d.name.to_lowercase())
    });
    Ok(found)
}

/// Turns the way the service manager writes a driver path (`\SystemRoot\...`, `System32\...`,
/// `\??\C:\...`, or nothing at all) into a normal file path.
fn driver_file(name: &str, raw: &str) -> String {
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let raw = raw.trim().trim_matches('"');
    if raw.is_empty() {
        // No path means the default place, which Windows documents as drivers\<name>.sys.
        return format!(r"{windir}\System32\drivers\{name}.sys");
    }
    // ASCII only, so the lowercase copy has the same length and its offsets fit `raw`.
    let lower = raw.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix(r"\systemroot\") {
        return format!(r"{windir}\{}", &raw[raw.len() - rest.len()..]);
    }
    if lower.starts_with(r"system32\") {
        return format!(r"{windir}\{raw}");
    }
    raw.strip_prefix(r"\??\").unwrap_or(raw).to_string()
}

fn enum_scm_entries(
    service_type: u32,
    service_state: u32,
    third_party_only: bool,
) -> Result<Vec<ServiceInfo>, String> {
    unsafe {
        let scm = OpenSCManagerW(
            null(),
            null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        );
        if scm.is_null() {
            return Err(format!(
                "OpenSCManagerW failed (Win32 error {})",
                GetLastError()
            ));
        }

        let mut bytes_needed: u32 = 0;
        let mut services_returned: u32 = 0;
        let mut resume_handle: u32 = 0;

        // First call determines required buffer size
        EnumServicesStatusExW(
            scm,
            SC_ENUM_PROCESS_INFO,
            service_type,
            service_state,
            null_mut(),
            0,
            &mut bytes_needed,
            &mut services_returned,
            &mut resume_handle,
            null(),
        );

        let mut buf: Vec<u64>;
        loop {
            let alloc_bytes = (bytes_needed as usize).max(4096) + 4096;
            buf = vec![0u64; alloc_bytes.div_ceil(8)];
            resume_handle = 0;
            services_returned = 0;

            let ok = EnumServicesStatusExW(
                scm,
                SC_ENUM_PROCESS_INFO,
                service_type,
                service_state,
                buf.as_mut_ptr().cast::<u8>(),
                (buf.len() * 8) as u32,
                &mut bytes_needed,
                &mut services_returned,
                &mut resume_handle,
                null(),
            );

            if ok != 0 {
                break;
            }
            let err = GetLastError();
            if err == ERROR_MORE_DATA && bytes_needed > 0 {
                continue;
            }
            CloseServiceHandle(scm);
            return Err(format!("EnumServicesStatusExW failed (Win32 error {err})"));
        }

        let entries = std::slice::from_raw_parts(
            buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW,
            services_returned as usize,
        );

        let mut out = Vec::new();
        for e in entries {
            let name = ptr_to_string(e.lpServiceName);
            let display_name = ptr_to_string(e.lpDisplayName);
            let is_running = e.ServiceStatusProcess.dwCurrentState == SERVICE_RUNNING;

            let (start_type, binary_path) =
                query_config(scm, &name).unwrap_or((u32::MAX, String::new()));
            let is_third_party = classify_third_party(&binary_path);

            if third_party_only && !is_third_party {
                continue;
            }

            let protected = is_protected_service(&name, &binary_path);
            let note = match_heavy_hint(&name, &display_name, &binary_path);

            out.push(ServiceInfo {
                name,
                display_name,
                binary_path,
                is_running,
                start_type,
                start_type_label: start_type_name(start_type).to_string(),
                is_third_party,
                protected,
                note,
                company: None,
            });
        }

        CloseServiceHandle(scm);
        // Sort running + Automatic services to the top
        out.sort_by(|a, b| {
            b.is_running
                .cmp(&a.is_running)
                .then_with(|| {
                    (a.start_type != SERVICE_AUTO_START).cmp(&(b.start_type != SERVICE_AUTO_START))
                })
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(out)
    }
}

unsafe fn ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

unsafe fn query_config(scm: *mut core::ffi::c_void, name: &str) -> Option<(u32, String)> {
    let wide = winapi::to_wide(name);
    let svc = OpenServiceW(scm, wide.as_ptr(), SERVICE_QUERY_CONFIG);
    if svc.is_null() {
        return None;
    }
    let mut needed: u32 = 0;
    QueryServiceConfigW(svc, null_mut(), 0, &mut needed);
    if needed == 0 {
        CloseServiceHandle(svc);
        return None;
    }
    // Use 8-byte aligned u64 buffer for QUERY_SERVICE_CONFIGW pointer safety
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    let ok = QueryServiceConfigW(
        svc,
        buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW,
        (buf.len() * 8) as u32,
        &mut needed,
    );
    CloseServiceHandle(svc);
    if ok == 0 {
        return None;
    }
    let cfg = &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW);
    let path = ptr_to_string(cfg.lpBinaryPathName);
    Some((cfg.dwStartType, path))
}

/// Fast single-service lookup (avoids scanning all 250+ services when mutating one helper).
fn query_single_service(service_name: &str) -> Result<ServiceInfo, String> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Err(format!("OpenSCManagerW failed (error {})", GetLastError()));
        }
        let wide = winapi::to_wide(service_name);
        let svc = OpenServiceW(
            scm,
            wide.as_ptr(),
            SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS,
        );
        if svc.is_null() {
            let err = GetLastError();
            CloseServiceHandle(scm);
            return Err(format!("Service `{service_name}` not found (error {err})."));
        }

        // Status
        let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut status_needed: u32 = 0;
        let is_running = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            (&mut status as *mut SERVICE_STATUS_PROCESS).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut status_needed,
        ) != 0
            && status.dwCurrentState == SERVICE_RUNNING;

        // Config
        let mut cfg_needed: u32 = 0;
        QueryServiceConfigW(svc, null_mut(), 0, &mut cfg_needed);
        let mut start_type = u32::MAX;
        let mut binary_path = String::new();
        let mut display_name = service_name.to_string();
        if cfg_needed > 0 {
            let mut buf = vec![0u64; (cfg_needed as usize).div_ceil(8)];
            if QueryServiceConfigW(
                svc,
                buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW,
                (buf.len() * 8) as u32,
                &mut cfg_needed,
            ) != 0
            {
                let cfg = &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW);
                start_type = cfg.dwStartType;
                binary_path = ptr_to_string(cfg.lpBinaryPathName);
                let disp = ptr_to_string(cfg.lpDisplayName);
                if !disp.is_empty() {
                    display_name = disp;
                }
            }
        }

        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        let is_third_party = classify_third_party(&binary_path);
        let protected = is_protected_service(service_name, &binary_path);
        let note = match_heavy_hint(service_name, &display_name, &binary_path);

        Ok(ServiceInfo {
            name: service_name.to_string(),
            display_name,
            binary_path,
            is_running,
            start_type,
            start_type_label: start_type_name(start_type).to_string(),
            is_third_party,
            protected,
            note,
            company: None,
        })
    }
}

/// Returns true if the service executable is outside `C:\Windows\` (and not `svchost.exe`).
fn classify_third_party(binary_path: &str) -> bool {
    if binary_path.is_empty() {
        return false;
    }
    let lower = binary_path.to_lowercase();
    !lower.contains(r"\windows\")
        && !lower.contains("%systemroot%")
        && !lower.contains(r"\systemroot\")
        && !lower.contains("svchost.exe")
        && !lower.contains("windows defender")
}

fn is_protected_service(name: &str, binary_path: &str) -> bool {
    let n = name.to_lowercase();
    let p = binary_path.to_lowercase();
    !classify_third_party(binary_path)
        || PROTECTED_SERVICE_KEYWORDS
            .iter()
            .any(|kw| n.contains(kw) || p.contains(kw))
        || is_security_path(&p)
}

/// True when a program lives in the folder of an antivirus or endpoint-security product.
/// Shared with the memory trimmer, so both follow the same rule. Expects a lowercase path.
pub fn is_security_path(lower_path: &str) -> bool {
    THIRD_PARTY_SECURITY_DIRS.iter().any(|dir| lower_path.contains(dir))
}

fn match_heavy_hint(name: &str, display: &str, _path: &str) -> Option<String> {
    let hay = format!("{} {}", name, display).to_lowercase();
    for (kw, note) in HEAVY_DRIVER_HINTS {
        if hay.contains(kw) {
            return Some((*note).to_string());
        }
    }
    None
}

/// Switches a non-protected third-party service to `Manual` (`SERVICE_DEMAND_START`)
/// and optionally stops it now. Requires Administrator privileges.
pub fn set_service_manual(service_name: &str, stop_now: bool) -> Result<String, String> {
    let target = query_single_service(service_name)?;

    if target.protected {
        return Err(format!(
            "Refusing to modify protected/Windows service `{}` ({}).",
            target.name, target.display_name
        ));
    }

    if !winapi::is_admin() {
        return Err(
            "Changing Windows services requires Administrator privileges. Click Unlock at the top right."
                .to_string(),
        );
    }

    // Already Manual: nothing to change, so nothing to journal. Recording a no-op would put a
    // misleading "Manual to Manual" entry in History that "undoes" nothing.
    if target.start_type == SERVICE_DEMAND_START {
        return Ok(format!("`{}` is already set to Manual. Nothing changed.", target.name));
    }

    let (_, note) = undo::journaled(
        format!(
            "Set service `{}` ({}) from {} to Manual",
            target.name, target.display_name, target.start_type_label
        ),
        UndoAction::ServiceStartType {
            service_name: target.name.clone(),
            previous_start_type: target.start_type,
            was_running: target.is_running,
        },
        || change_start_type_win32(&target.name, SERVICE_DEMAND_START, stop_now, false),
    )?;

    Ok(match note {
        Some(problem) => format!("{} no longer starts with Windows. {problem}", target.display_name),
        None if stop_now && target.is_running => {
            format!("{} is stopped and no longer starts with Windows.", target.display_name)
        }
        None => format!("{} no longer starts with Windows.", target.display_name),
    })
}

/// Inspects Windows `SysMain` (Superfetch) status directly from SCM.
pub fn inspect_sysmain() -> SysMainStatus {
    match query_single_service("SysMain") {
        Ok(info) => SysMainStatus {
            exists: true,
            is_running: info.is_running,
            start_type: info.start_type,
            start_type_label: info.start_type_label,
        },
        Err(_) => SysMainStatus {
            exists: false,
            is_running: false,
            start_type: u32::MAX,
            start_type_label: "Not installed".to_string(),
        },
    }
}

/// Safely switches `SysMain` (Superfetch) between `Manual` + Stopped (for modern SSDs to cut
/// idle preload RAM) and `Automatic` + Running. 100% Undo-tracked.
pub fn set_sysmain_manual_stopped(pause_on_ssd: bool) -> Result<String, String> {
    if !winapi::is_admin() {
        return Err(
            "Changing SysMain requires Administrator privileges. Click Unlock at the top right."
                .to_string(),
        );
    }
    let current = query_single_service("SysMain")?;
    let (new_start, stop_now, start_now, label) = if pause_on_ssd {
        (SERVICE_DEMAND_START, true, false, "manual and stopped")
    } else {
        (SERVICE_AUTO_START, false, true, "automatic and running")
    };

    let (_, note) = undo::journaled(
        format!(
            "Set SysMain (Superfetch) from {} to {}",
            current.start_type_label, label
        ),
        UndoAction::ServiceStartType {
            service_name: "SysMain".to_string(),
            previous_start_type: current.start_type,
            was_running: current.is_running,
        },
        || change_start_type_win32("SysMain", new_start, stop_now, start_now),
    )?;

    Ok(match note {
        Some(problem) => format!("SysMain was changed, but {problem}"),
        None => format!("SysMain is now {label}."),
    })
}

/// Restores a service's previous start type (used by `ramiq` undo).
pub fn restore_service_start_type(
    service_name: &str,
    previous_start_type: u32,
    restart: bool,
) -> Result<(), String> {
    if !winapi::is_admin() {
        return Err("Restoring a Windows service requires Administrator privileges.".to_string());
    }
    // The start type is what the journal recorded; a service that then refuses to start is
    // reported by the next scan as "stopped", so it does not block the undo.
    change_start_type_win32(service_name, previous_start_type, false, restart).map(|_| ())
}

/// Changes a service's start type, then optionally stops or starts it.
///
/// `Err` means nothing changed. `Ok(Some(text))` means the start type changed but the stop or
/// start did not go through, with the reason in words.
fn change_start_type_win32(
    service_name: &str,
    new_start_type: u32,
    stop_now: bool,
    start_now: bool,
) -> Result<Option<String>, String> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Err(format!("OpenSCManagerW failed (error {})", GetLastError()));
        }

        let access = SERVICE_CHANGE_CONFIG | SERVICE_STOP | SERVICE_START | SERVICE_QUERY_STATUS;
        let wide = winapi::to_wide(service_name);
        let svc = OpenServiceW(scm, wide.as_ptr(), access);
        if svc.is_null() {
            let err = GetLastError();
            CloseServiceHandle(scm);
            return Err(format!(
                "OpenServiceW(`{service_name}`) failed (Win32 error {err}). Ensure you are Administrator."
            ));
        }

        let ok = ChangeServiceConfigW(
            svc,
            SERVICE_NO_CHANGE,
            new_start_type,
            SERVICE_NO_CHANGE,
            null(),
            null(),
            null_mut(),
            null(),
            null(),
            null(),
            null(),
        );
        if ok == 0 {
            let err = GetLastError();
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            return Err(format!(
                "ChangeServiceConfigW(`{service_name}`) failed (Win32 error {err})"
            ));
        }

        let mut note = None;
        if stop_now {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            if ControlService(svc, SERVICE_CONTROL_STOP, &mut status) == 0 {
                note = match GetLastError() {
                    ERROR_SERVICE_NOT_ACTIVE => None, // it was not running: nothing to stop
                    ERROR_DEPENDENT_SERVICES_RUNNING => {
                        Some("It keeps running until the next restart, because another service is using it.".to_string())
                    }
                    err => Some(format!("It would not stop now (error {err}), so it runs until the next restart.")),
                };
            } else if !wait_until_stopped(svc) {
                note = Some("It is still shutting down.".to_string());
            }
        }
        if start_now && StartServiceW(svc, 0, null()) == 0 {
            let err = GetLastError();
            if err != ERROR_SERVICE_ALREADY_RUNNING {
                note = Some(format!("it could not be started now (error {err}). It starts with Windows next time."));
            }
        }

        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        Ok(note)
    }
}

/// Gives a stopping service up to three seconds, so "stopped" is only claimed when it is true.
unsafe fn wait_until_stopped(svc: *mut core::ffi::c_void) -> bool {
    for _ in 0..15 {
        let mut status: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut needed: u32 = 0;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            (&mut status as *mut SERVICE_STATUS_PROCESS).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        );
        if ok == 0 {
            return false;
        }
        if status.dwCurrentState == SERVICE_STOPPED {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_windows_vs_third_party_services() {
        assert!(!classify_third_party(r"C:\WINDOWS\system32\svchost.exe -k netsvcs"));
        assert!(!classify_third_party(r"%SystemRoot%\System32\lsass.exe"));
        assert!(classify_third_party(
            r"C:\Program Files\Cloudflare\Cloudflare WARP\warp-svc.exe"
        ));
    }

    #[test]
    fn protects_core_and_defender_services() {
        assert!(is_protected_service(
            "WinDefend",
            r"C:\ProgramData\Microsoft\Windows Defender\MsMpEng.exe"
        ));
        assert!(is_protected_service(
            "Dhcp",
            r"C:\WINDOWS\system32\svchost.exe"
        ));
        assert!(is_protected_service(
            "bdredline_agent",
            r"C:\Program Files\Bitdefender\Bitdefender Securitydredline.exe"
        ));
        assert!(is_protected_service("ekrn", r"C:\Program Files\ESET\ESET Security\ekrn.exe"));
        // "avg" as a bare substring must not catch unrelated vendors.
        assert!(!is_protected_service("SavgSync", r"C:\Program Files\Savgames\sync.exe"));
        assert!(!is_protected_service(
            "ArmouryCrateService",
            r"C:\Program Files\ASUS\ArmouryCrate.exe"
        ));
    }

    #[test]
    fn driver_paths_become_real_file_paths() {
        std::env::var("SystemRoot").expect("Windows always sets SystemRoot");
        let windir = std::env::var("SystemRoot").unwrap();
        assert_eq!(driver_file("foo", ""), format!(r"{windir}\System32\drivers\foo.sys"));
        assert_eq!(
            driver_file("a", r"\SystemRoot\System32\DRIVERS\A.sys"),
            format!(r"{windir}\System32\DRIVERS\A.sys")
        );
        assert_eq!(driver_file("b", r"System32\drivers\b.sys"), format!(r"{windir}\System32\drivers\b.sys"));
        assert_eq!(driver_file("c", r"\??\C:\Program Files\C\c.sys"), r"C:\Program Files\C\c.sys");
    }

    #[test]
    fn heavy_hints_avoid_kbdclass_false_positive() {
        assert!(match_heavy_hint("kbdclass", "Keyboard Class Driver", "").is_none());
        assert!(match_heavy_hint("bdvpn", "Bitdefender VPN", "").is_some());
        assert!(match_heavy_hint("wireguard", "WireGuard Tunnel", "").is_some());
    }
}
