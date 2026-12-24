//! Who is who: turns a process name into the app a person knows, with its real name and icon.
//!
//! The memory snapshot only has file names (`msedgewebview2.exe`). This module asks each program
//! file for its own description, maker and icon, decides whether it belongs to Windows, and keeps
//! the answer, because a program does not change its name while it runs.
//!
//! It is also the one place that decides which programs RamIQ must leave alone.

use std::collections::HashMap;

use crate::winapi::{self, DriveMap, IconPixels};
use crate::{memory::ProcessGroup, services};

/// Edge length, in pixels, of the icons loaded for the window.
const ICON_SIZE: i32 = 48;

/// Programs that must never be trimmed, slowed down or closed: the Windows core and shell,
/// Defender, audio, display drivers, and the background half of VPN and security products.
/// Names are lowercase. Folder rules in [`is_off_limits`] cover the ones nobody listed.
const PROTECTED: &[&str] = &[
    // Windows core
    "system", "secure system", "registry", "memcompression", "memory compression", "csrss.exe",
    "smss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "lsaiso.exe", "svchost.exe",
    "fontdrvhost.exe", "wudfhost.exe", "dllhost.exe", "taskhostw.exe", "conhost.exe", "spoolsv.exe",
    "wmiprvse.exe", "vmmem", "vmmemwsl", "vmcompute.exe",
    // Shell
    "dwm.exe", "explorer.exe", "searchhost.exe", "searchindexer.exe", "startmenuexperiencehost.exe",
    "shellexperiencehost.exe", "shellhost.exe", "textinputhost.exe", "runtimebroker.exe", "sihost.exe",
    "ctfmon.exe", "applicationframehost.exe", "systemsettings.exe", "taskmgr.exe", "lockapp.exe",
    // Defender
    "msmpeng.exe", "nissrv.exe", "mpdefendercoreservice.exe", "mpcmdrun.exe", "smartscreen.exe",
    "securityhealthservice.exe", "securityhealthsystray.exe",
    // Audio
    "audiodg.exe", "rtkauduservice64.exe", "rtkaudioservice64.exe", "ravbg64.exe", "nahimicservice.exe",
    "dolbydaxapi.exe", "waveslocalserver.exe",
    // Display drivers
    "nvdisplay.container.exe", "nvcontainer.exe", "atiesrxx.exe", "atieclxx.exe", "amdfendrsr.exe",
    "igfxem.exe", "igfxcuiservice.exe", "igfxemn.exe", "intelcphdcpsvc.exe", "intelcphecisvc.exe",
    // Security products
    "bdservicehost.exe", "bdagent.exe", "bdntwrk.exe", "bdredline.exe", "vsserv.exe", "avp.exe",
    "ekrn.exe", "egui.exe", "mbamservice.exe", "mcshield.exe", "mfemms.exe", "ccsvchst.exe",
    "nortonsecurity.exe", "avastsvc.exe", "avgsvc.exe", "sophoshealth.exe", "savservice.exe",
    "csfalconservice.exe", "sentinelagent.exe",
    // VPN and network
    "warp-svc.exe", "mullvad-daemon.exe", "tailscaled.exe", "wireguard.exe", "openvpn.exe",
    "openvpnserv.exe", "openvpnserv2.exe", "nordvpn-service.exe", "expressvpnd.exe",
    "protonvpnservice.exe", "protonvpn.wireguardservice.exe", "zerotier-one_x64.exe",
    // RamIQ itself
    "ramiq.exe",
];

/// True for a name on the fixed list. Accepts names with or without `.exe`.
pub fn is_protected_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    PROTECTED.iter().any(|p| *p == lower || p.strip_suffix(".exe") == Some(lower.as_str()))
}

/// The full rule for acting on a program: not on the list, not part of Windows, and not in the
/// folder of a security product. A program whose file cannot be found is off limits too, because
/// "unknown" must never mean "safe".
pub fn is_off_limits(name: &str, path: Option<&str>) -> bool {
    if is_protected_name(name) {
        return true;
    }
    let Some(path) = path else { return true };
    let lower = path.to_lowercase();
    is_windows_path(&lower) || services::is_security_path(&lower)
}

/// Expects a lowercase path.
fn is_windows_path(lower: &str) -> bool {
    lower.get(1..).is_some_and(|rest| rest.starts_with(r":\windows\"))
}

/// The folders of running programs, for one round of checks.
pub struct Paths(DriveMap);

impl Paths {
    pub fn new() -> Self {
        Self(DriveMap::read())
    }

    pub fn of(&self, pid: u32) -> Option<String> {
        self.0.to_dos_path(&winapi::process_image_path(pid)?)
    }

    /// [`is_off_limits`] for a running process.
    pub fn off_limits(&self, name: &str, pid: u32) -> bool {
        is_protected_name(name) || is_off_limits(name, self.of(pid).as_deref())
    }
}

/// What RamIQ shows for one program.
#[derive(Clone)]
pub struct AppInfo {
    /// The name the maker gave it ("Visual Studio Code"), or a tidied file name.
    pub title: String,
    pub company: Option<String>,
    pub path: Option<String>,
    /// Part of Windows, so it is counted under Windows and not under your apps.
    pub is_windows: bool,
    pub off_limits: bool,
    pub icon: Option<IconPixels>,
}

/// Answers "who is this?" once per program and remembers it.
#[derive(Default)]
pub struct AppBook {
    known: HashMap<String, AppInfo>,
}

impl AppBook {
    /// Looks up every program not seen before. Returns the new ones, keyed by lowercase file name.
    pub fn learn(&mut self, groups: &[ProcessGroup]) -> Vec<(String, AppInfo)> {
        let mut paths: Option<Paths> = None;
        let mut fresh = Vec::new();
        for g in groups {
            if self.known.contains_key(&g.key) {
                continue;
            }
            // Read the drive letters only when there is something to look up.
            let paths = paths.get_or_insert_with(Paths::new);
            let info = describe(&g.name, g.pids.first().and_then(|pid| paths.of(*pid)));
            self.known.insert(g.key.clone(), info.clone());
            fresh.push((g.key.clone(), info));
        }
        fresh
    }
}

/// Reads name, maker and icon from a program file.
pub fn describe(name: &str, path: Option<String>) -> AppInfo {
    let file = path.as_deref();
    let description = file.and_then(|p| winapi::version_string(p, "FileDescription"));
    let lower = file.map(str::to_lowercase);
    AppInfo {
        title: title_for(name, description.as_deref()),
        company: file.and_then(|p| winapi::version_string(p, "CompanyName")),
        is_windows: match &lower {
            Some(p) => is_windows_path(p) || p.contains(r"\windows defender\"),
            // WSL's virtual machine has no file. It is off limits, but it is the user's own work.
            None => is_protected_name(name) && !name.to_lowercase().starts_with("vmmem"),
        },
        off_limits: is_off_limits(name, file),
        icon: file.and_then(|p| winapi::file_icon(p, ICON_SIZE)),
        path,
    }
}

/// The program inside a command line: `"C:\A b\c.exe" --tray` gives `C:\A b\c.exe`. `None` when
/// there is no full path in it, as with Store apps.
pub fn program_of(command: &str) -> Option<String> {
    let command = command.trim();
    let path = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        // Without quotes the path may hold spaces, so it ends after ".exe" and not at a space.
        None => match command.to_ascii_lowercase().find(".exe") {
            Some(end) => &command[..end + 4],
            None => return None,
        },
    };
    (path.get(1..3) == Some(":\\")).then(|| path.to_string())
}

/// Asks a program to close, the way its own X button does, so it can still offer to save.
pub fn ask_to_close(name: &str, title: &str) -> Result<String, String> {
    let paths = Paths::new();
    let pids: Vec<u32> = winapi::query_all_processes()?
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .map(|p| p.pid)
        .collect();
    if pids.is_empty() {
        return Err(format!("{title} is no longer running."));
    }
    if pids.iter().any(|pid| paths.off_limits(name, *pid)) {
        return Err(format!("{title} is part of Windows or a security tool, so RamIQ leaves it alone."));
    }
    match winapi::ask_windows_to_close(&pids) {
        0 => Err(format!("{title} has no open window to close. Quit it from its icon in the taskbar corner.")),
        _ => Ok(format!("Asked {title} to close. If it has unsaved work, it will ask you first.")),
    }
}

/// Picks the friendlier of the maker's description and the file name.
fn title_for(name: &str, description: Option<&str>) -> String {
    // Windows' own helpers describe themselves at length, and these names are asked about most.
    let known = match name.to_lowercase().as_str() {
        "system" => Some("Windows kernel"),
        "memcompression" | "memory compression" => Some("Compressed memory"),
        "registry" => Some("Windows registry"),
        "secure system" => Some("Secure kernel"),
        "vmmem" | "vmmemwsl" => Some("WSL and virtual machines"),
        "ramiq.exe" => Some("RamIQ"),
        "svchost.exe" => Some("Windows services"),
        "explorer.exe" => Some("File Explorer"),
        "dwm.exe" => Some("Desktop window manager"),
        "msmpeng.exe" => Some("Defender antivirus"),
        "msedgewebview2.exe" => Some("Edge WebView (inside other apps)"),
        _ => None,
    };
    if let Some(known) = known {
        return known.to_string();
    }
    let stem = name.strip_suffix(".exe").or(name.strip_suffix(".EXE")).unwrap_or(name);
    match description.map(str::trim) {
        // Frameworks leave their own name in the description, which says nothing about the app.
        Some(d) if !d.is_empty() && d.chars().count() <= 44 && !is_framework_name(d) => {
            d.strip_suffix(".exe").unwrap_or(d).to_string()
        }
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => name.to_string(),
            }
        }
    }
}

fn is_framework_name(description: &str) -> bool {
    matches!(description.to_lowercase().as_str(), "electron" | "application" | "app" | "python" | "nw.js" | "java(tm) platform se binary")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_of_windows_is_always_off_limits() {
        for name in ["csrss", "lsass.exe", "MsMpEng.exe", "SearchHost.exe", "dwm.exe", "NisSrv.exe",
            "MpDefenderCoreService.exe", "NVDisplay.Container.exe", "warp-svc.exe", "ramiq.exe"]
        {
            assert!(is_off_limits(name, Some(r"C:\Program Files\X\x.exe")), "{name}");
        }
    }

    #[test]
    fn folders_protect_programs_nobody_listed() {
        assert!(is_off_limits("new.exe", Some(r"C:\Windows\System32\new.exe")));
        assert!(is_off_limits("new.exe", Some(r"C:\Program Files\Bitdefender\Agent\new.exe")));
        assert!(is_off_limits("new.exe", None), "unknown is not safe");
        assert!(!is_off_limits("brave.exe", Some(r"C:\Program Files\BraveSoftware\brave.exe")));
        assert!(!is_off_limits("mygame.exe", Some(r"D:\Games\WindowsLike\mygame.exe")));
    }

    #[test]
    fn titles_prefer_the_makers_name_unless_it_says_nothing() {
        assert_eq!(title_for("Code.exe", Some("Visual Studio Code")), "Visual Studio Code");
        assert_eq!(title_for("obsidian.exe", Some("Electron")), "Obsidian");
        assert_eq!(title_for("foo.exe", None), "Foo");
        assert_eq!(title_for("svchost.exe", Some("Host Process for Windows Services")), "Windows services");
    }

    #[test]
    fn programs_are_found_in_command_lines() {
        assert_eq!(program_of(r#""C:\A b\c.exe" --tray"#).as_deref(), Some(r"C:\A b\c.exe"));
        assert_eq!(program_of(r"C:\Program Files\X\y.EXE -s").as_deref(), Some(r"C:\Program Files\X\y.EXE"));
        assert_eq!(program_of("Claude_pzs8sxrjxfjjc (ClaudeStartup)"), None);
        assert_eq!(program_of(""), None);
    }

    #[test]
    fn the_book_learns_each_program_once() {
        let me = ProcessGroup::for_test("tester.exe", vec![std::process::id()], 1);
        let mut book = AppBook::default();
        assert_eq!(book.learn(std::slice::from_ref(&me)).len(), 1);
        assert!(book.learn(std::slice::from_ref(&me)).is_empty());
        assert!(book.known["tester.exe"].path.is_some());
    }
}
