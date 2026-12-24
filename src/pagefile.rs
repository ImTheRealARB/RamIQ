//! Windows Pagefile Studio, Kernel Memory Flags, SysMain & WSL2 Configuration Tuner.
//!
//! Honest engineering notes:
//! - Disabling `pagefile.sys` completely does NOT lower idle physical RAM usage —
//!   it lowers your Commit Limit and triggers sudden Out-Of-Memory crashes.
//! - However, if Windows auto-expanded your pagefile to 25-32 GB during a past spike
//!   while your peak usage is only 3 GB, setting a **Compact Safe Cap (4096 - 16384 MB)**
//!   or a **Fixed Contiguous (1x - 1.5x RAM)** size prevents wasted SSD space and fragmentation.
//! - On NVMe/SATA SSDs, switching `SysMain` (Superfetch) to Manual stops unnecessary
//!   boot-time RAM preloading, while keeping **Memory Compression ON** preserves fast multitasking.

use std::path::PathBuf;
use std::ptr::null_mut;

use serde::Serialize;
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_MULTI_SZ,
};

use crate::services::{self, SysMainStatus};
use crate::undo::{self, UndoAction};
use crate::{format, memory, store, winapi};

const MEM_MGMT_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";
const PAGING_FILES_VALUE: &str = "PagingFiles";

/// Kernel Memory Management registry flags that can impact boot/shutdown speed or idle RAM.
#[derive(Debug, Clone, Default, Serialize)]
pub struct KernelMemoryFlags {
    pub clear_pagefile_at_shutdown: u32,
    pub disable_paging_executive: u32,
    pub large_system_cache: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PagefileReport {
    pub auto_managed: bool,
    pub configured_entries: Vec<String>,
    pub live_files: Vec<PagefileEntry>,
    pub drives: Vec<DriveSummary>,
    pub total_physical_bytes: u64,
    pub memory_flags: KernelMemoryFlags,
    pub sysmain: SysMainStatus,
    pub wsl_config_exists: bool,
    pub wsl_config_path: Option<String>,
    pub wsl_current_memory: Option<String>,
    pub wsl_auto_reclaim: Option<String>,
    pub advice: Vec<String>,
    /// Sources that could not be read, in words. The page shows them instead of guessing.
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DriveSummary {
    pub letter: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PagefileEntry {
    pub path: String,
    pub allocated_bytes: u64,
    pub in_use_bytes: u64,
    pub peak_bytes: u64,
}

/// Reads the `REG_MULTI_SZ` `PagingFiles` value from the Windows Registry.
pub fn read_paging_files_registry() -> Result<Vec<String>, String> {
    let wide_key = winapi::to_wide(MEM_MGMT_KEY);
    let wide_val = winapi::to_wide(PAGING_FILES_VALUE);

    unsafe {
        let mut hkey = null_mut();
        let s = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide_key.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        );
        if s != 0 {
            return Err(format!("Failed to open Memory Management key (error {s})"));
        }

        let mut val_type: u32 = 0;
        let mut len: u32 = 0;
        let s1 = RegQueryValueExW(
            hkey,
            wide_val.as_ptr(),
            null_mut(),
            &mut val_type,
            null_mut(),
            &mut len,
        );
        if s1 != 0 || len == 0 {
            RegCloseKey(hkey);
            return Ok(Vec::new());
        }

        let mut buf = vec![0u8; len as usize];
        let s2 = RegQueryValueExW(
            hkey,
            wide_val.as_ptr(),
            null_mut(),
            &mut val_type,
            buf.as_mut_ptr(),
            &mut len,
        );
        RegCloseKey(hkey);

        if s2 != 0 {
            return Err(format!("Failed to read PagingFiles (error {s2})"));
        }

        let u16s: Vec<u16> = buf
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();

        let mut entries = Vec::new();
        for slice in u16s.split(|&c| c == 0) {
            if !slice.is_empty() {
                entries.push(String::from_utf16_lossy(slice));
            }
        }
        Ok(entries)
    }
}

fn read_mem_mgmt_dword(value_name: &str) -> Option<u32> {
    let wide_key = winapi::to_wide(MEM_MGMT_KEY);
    let wide_val = winapi::to_wide(value_name);
    unsafe {
        let mut hkey = null_mut();
        if RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide_key.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        ) != 0
        {
            return None;
        }
        let mut val_type: u32 = 0;
        let mut data: u32 = 0;
        let mut len = std::mem::size_of::<u32>() as u32;
        let res = RegQueryValueExW(
            hkey,
            wide_val.as_ptr(),
            null_mut(),
            &mut val_type,
            (&mut data as *mut u32).cast::<u8>(),
            &mut len,
        );
        RegCloseKey(hkey);
        if res == 0 && val_type == REG_DWORD && len == 4 {
            Some(data)
        } else {
            None
        }
    }
}

/// Safely sets an allowlisted Memory Management DWORD (`ClearPageFileAtShutdown` or `DisablePagingExecutive`).
pub fn set_memory_mgmt_dword(
    value_name: &str,
    new_val: u32,
    friendly_label: &str,
) -> Result<String, String> {
    if value_name != "ClearPageFileAtShutdown" && value_name != "DisablePagingExecutive" {
        return Err(format!("Refusing to modify unsupported flag `{value_name}`."));
    }
    if !winapi::is_admin() {
        return Err(
            "Modifying kernel memory flags requires Administrator privileges. Click Unlock at the top right."
                .to_string(),
        );
    }

    let prev = read_mem_mgmt_dword(value_name);
    undo::journaled(
        format!("Set {friendly_label} ({value_name}) to {new_val}"),
        UndoAction::MemoryMgmtDword {
            value_name: value_name.to_string(),
            previous_value: prev,
        },
        || restore_memory_mgmt_dword(value_name, Some(new_val)),
    )?;

    Ok(format!("{friendly_label}: saved. Restart Windows to apply it."))
}

/// Restores an allowlisted Memory Management DWORD (used by Undo).
pub fn restore_memory_mgmt_dword(value_name: &str, previous: Option<u32>) -> Result<(), String> {
    if !winapi::is_admin() {
        return Err("Restoring kernel memory flags requires Administrator privileges.".to_string());
    }
    let wide_key = winapi::to_wide(MEM_MGMT_KEY);
    let wide_val = winapi::to_wide(value_name);
    unsafe {
        let mut hkey = null_mut();
        let s = RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide_key.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
        if s != 0 {
            return Err(format!("Failed to open Memory Management key (error {s})"));
        }
        let res = match previous {
            Some(val) => {
                let bytes = val.to_le_bytes();
                RegSetValueExW(
                    hkey,
                    wide_val.as_ptr(),
                    0,
                    REG_DWORD,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                )
            }
            None => RegDeleteValueW(hkey, wide_val.as_ptr()),
        };
        RegCloseKey(hkey);
        // Removing a value that is already gone is a success.
        if res != 0 && !(previous.is_none() && res == ERROR_FILE_NOT_FOUND) {
            return Err(format!("Registry update for `{value_name}` failed (error {res})"));
        }
    }
    Ok(())
}

/// Writes `PagingFiles` (`REG_MULTI_SZ`) to HKLM. Requires Administrator; takes effect on reboot.
pub fn restore_paging_files_registry(entries: &[String]) -> Result<(), String> {
    if !winapi::is_admin() {
        return Err("Modifying pagefile configuration requires Administrator privileges.".to_string());
    }

    let mut wide_multi: Vec<u16> = Vec::new();
    for entry in entries {
        wide_multi.extend(entry.encode_utf16());
        wide_multi.push(0);
    }
    wide_multi.push(0);
    if wide_multi.len() == 1 {
        wide_multi.push(0);
    }

    let raw_bytes: Vec<u8> = wide_multi.iter().flat_map(|w| w.to_le_bytes()).collect();

    let wide_key = winapi::to_wide(MEM_MGMT_KEY);
    let wide_val = winapi::to_wide(PAGING_FILES_VALUE);

    unsafe {
        let mut hkey = null_mut();
        let s = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide_key.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if s != 0 {
            return Err(format!(
                "Failed to open Memory Management key for writing (error {s})"
            ));
        }
        let res = RegSetValueExW(
            hkey,
            wide_val.as_ptr(),
            0,
            REG_MULTI_SZ,
            raw_bytes.as_ptr(),
            raw_bytes.len() as u32,
        );
        RegCloseKey(hkey);
        if res != 0 {
            return Err(format!("Failed to write PagingFiles (error {res})"));
        }
    }
    Ok(())
}

/// Builds a complete pagefile, SysMain, kernel flag, and WSL2 tuning report.
pub fn inspect_pagefile(snap: &memory::QuickMemoryStats) -> PagefileReport {
    let mut errors = Vec::new();
    let configured = read_paging_files_registry().unwrap_or_else(|e| {
        errors.push(e);
        Vec::new()
    });
    let live = winapi::query_live_pagefiles(snap.page_size).unwrap_or_else(|e| {
        errors.push(e);
        Vec::new()
    });
    // "No page file" is alarming advice, so it is only given when the reading itself worked.
    let read_ok = errors.is_empty();

    // Windows stores `?:\pagefile.sys` (all drives) OR `<drive>:\pagefile.sys 0 0` (system-managed on one drive)
    let auto_managed = configured.iter().any(|s| {
        let t = s.trim().to_lowercase();
        t.starts_with(r"?:\pagefile.sys")
            || t.starts_with(r"?\pagefile.sys")
            || t.ends_with(r"\pagefile.sys 0 0")
    });

    let live_files: Vec<PagefileEntry> = live
        .into_iter()
        .map(|f| PagefileEntry {
            path: f.path,
            allocated_bytes: f.total_bytes,
            in_use_bytes: f.in_use_bytes,
            peak_bytes: f.peak_bytes,
        })
        .collect();

    let drives: Vec<DriveSummary> = winapi::list_fixed_drives()
        .into_iter()
        .map(|d| DriveSummary {
            letter: d.letter,
            total_bytes: d.total_bytes,
            free_bytes: d.free_bytes,
        })
        .collect();

    let memory_flags = KernelMemoryFlags {
        clear_pagefile_at_shutdown: read_mem_mgmt_dword("ClearPageFileAtShutdown").unwrap_or(0),
        disable_paging_executive: read_mem_mgmt_dword("DisablePagingExecutive").unwrap_or(0),
        large_system_cache: read_mem_mgmt_dword("LargeSystemCache").unwrap_or(0),
    };

    let sysmain = services::inspect_sysmain();

    let wsl_path = std::env::var("USERPROFILE")
        .ok()
        .map(|p| PathBuf::from(p).join(".wslconfig"));
    let wsl_exists = wsl_path.as_ref().map(|p| p.exists()).unwrap_or(false);
    let (wsl_current_memory, wsl_auto_reclaim) = if wsl_exists {
        if let Some(p) = &wsl_path {
            match std::fs::read_to_string(p) {
                Ok(raw) => parse_wslconfig_summary(&raw),
                Err(e) => {
                    errors.push(format!("Could not read {}: {e}", p.display()));
                    (None, None)
                }
            }
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let mut advice = Vec::new();
    const GB: u64 = 1024 * 1024 * 1024;

    if !read_ok {
        // Nothing sensible to advise; the errors are shown instead.
    } else if live_files.is_empty() {
        advice.push(
            "No page file is active. Apps can fail with out-of-memory errors under load. Let Windows manage it."
                .to_string(),
        );
    } else {
        let total_pf: u64 = live_files.iter().map(|f| f.allocated_bytes).sum();
        let total_peak: u64 = live_files.iter().map(|f| f.peak_bytes).sum();
        if total_pf > (snap.total_physical_bytes * 3 / 2) && total_peak < total_pf / 3 && auto_managed {
            advice.push(format!(
                "Windows has grown the page file to {}, but no more than {} has been used since boot. A cap returns that disk space, at the cost of a lower commit limit.",
                format::fmt_bytes(total_pf),
                format::fmt_bytes(total_peak),
            ));
        } else if total_pf > snap.total_physical_bytes && auto_managed {
            advice.push(format!(
                "Windows has grown the page file to {} because apps have committed {} on {} of RAM.",
                format::fmt_bytes(total_pf),
                format::fmt_bytes(snap.commit_total_bytes),
                format::fmt_bytes(snap.total_physical_bytes)
            ));
        } else if total_pf < 4 * GB {
            advice.push(format!(
                "The page file is small ({}). If apps fail under load, let Windows manage it or raise the maximum.",
                format::fmt_bytes(total_pf)
            ));
        } else if auto_managed {
            advice.push(
                "Windows manages the page file size. This is the right default for most PCs.".to_string(),
            );
        }
    }

    PagefileReport {
        auto_managed,
        configured_entries: configured,
        live_files,
        drives,
        total_physical_bytes: snap.total_physical_bytes,
        memory_flags,
        sysmain,
        wsl_config_exists: wsl_exists,
        wsl_config_path: wsl_path.map(|p| p.display().to_string()),
        wsl_current_memory,
        wsl_auto_reclaim,
        advice,
        errors,
    }
}

/// Switches pagefile back to Windows System-Managed (`?:\pagefile.sys`).
pub fn set_auto() -> Result<String, String> {
    if !winapi::is_admin() {
        return Err(
            "Modifying pagefile requires Administrator privileges. Click Unlock at the top right."
                .to_string(),
        );
    }
    let prev = read_paging_files_registry()?;
    let target = vec![r"?:\pagefile.sys".to_string()];

    undo::journaled(
        "Let Windows manage the page file".to_string(),
        UndoAction::PagefileConfig {
            previous_paging_files: prev,
        },
        || restore_paging_files_registry(&target),
    )?;

    Ok("Windows will manage the page file after the next restart.".to_string())
}

/// Validates custom pagefile parameters (used by both GUI and unit tests).
pub fn validate_custom_pagefile(
    drive: &str,
    initial_mb: u32,
    max_mb: u32,
) -> Result<String, String> {
    let clean_drive = drive.trim().trim_end_matches('\\').to_uppercase();
    let drive_prefix = if clean_drive.ends_with(':') {
        clean_drive
    } else {
        format!("{clean_drive}:")
    };
    if drive_prefix.len() != 2 || !drive_prefix.chars().next().unwrap().is_ascii_alphabetic() {
        return Err(format!("Invalid drive `{drive}`. Example: `C:`"));
    }
    if initial_mb < 1024 {
        return Err(format!(
            "Initial size ({initial_mb} MB) is too low; keep custom Initial >= 1024 MB."
        ));
    }
    if initial_mb > max_mb {
        return Err(format!(
            "Initial size ({initial_mb} MB) cannot be larger than max size ({max_mb} MB)."
        ));
    }
    if max_mb < 4096 {
        return Err(format!(
            "Refusing to cap pagefile below 4096 MB (requested {max_mb} MB) because tiny pagefiles cause Out-Of-Memory crashes."
        ));
    }
    Ok(format!(r"{drive_prefix}\pagefile.sys {initial_mb} {max_mb}"))
}

/// Sets a custom pagefile initial/max size (validating both size floor and target drive free space).
pub fn set_custom(drive: &str, initial_mb: u32, max_mb: u32) -> Result<String, String> {
    let entry = validate_custom_pagefile(drive, initial_mb, max_mb)?;
    let drive_prefix = entry[..2].to_string();

    // Verify target fixed drive exists and has enough headroom (accounting for any live pagefile already on that drive)
    let drives = winapi::list_fixed_drives();
    let target_drive = drives
        .iter()
        .find(|d| d.letter.eq_ignore_ascii_case(&drive_prefix))
        .ok_or_else(|| format!("Drive `{drive_prefix}` is not a fixed local drive on this PC."))?;

    let snap = memory::capture_quick_stats()?;
    let existing_on_drive: u64 = winapi::query_live_pagefiles(snap.page_size)
        ?
        .into_iter()
        .filter(|pf| {
            pf.path
                .get(..2)
                .map(|p| p.eq_ignore_ascii_case(&drive_prefix))
                .unwrap_or(false)
        })
        .map(|pf| pf.total_bytes)
        .sum();

    let needed_bytes = (max_mb as u64 + 2048) * 1024 * 1024;
    if target_drive.free_bytes.saturating_add(existing_on_drive) < needed_bytes {
        return Err(format!(
            "Not enough free space on `{drive_prefix}` ({} free) for a {max_mb} MB pagefile + 2 GB safety margin.",
            format::fmt_bytes(target_drive.free_bytes)
        ));
    }

    if !winapi::is_admin() {
        return Err(
            "Modifying pagefile requires Administrator privileges. Click Unlock at the top right."
                .to_string(),
        );
    }

    let prev = read_paging_files_registry()?;
    let next = replace_drive_entry(&prev, &entry);
    undo::journaled(
        format!("Set custom pagefile `{entry}`"),
        UndoAction::PagefileConfig {
            previous_paging_files: prev,
        },
        || restore_paging_files_registry(&next),
    )?;

    Ok(format!(
        "The page file on {drive_prefix} will be {initial_mb} to {max_mb} MB after the next restart."
    ))
}

/// The new `PagingFiles` list: `entry` replaces the one on its own drive and page files on other
/// drives stay as they are. "Windows manages all drives" (`?:\pagefile.sys`) is a single entry for
/// the whole PC, so choosing a custom size replaces that one too.
fn replace_drive_entry(existing: &[String], entry: &str) -> Vec<String> {
    let drive = entry.get(..2).unwrap_or(entry).to_lowercase();
    let mut out: Vec<String> = existing
        .iter()
        .filter(|e| {
            let e = e.trim().to_lowercase();
            !e.starts_with('?') && !e.starts_with(&drive)
        })
        .cloned()
        .collect();
    out.push(entry.to_string());
    out.sort_by_key(|e| e.to_lowercase());
    out
}

/// One line of `.wslconfig`: which section it is in and, for a setting, its lowercase key.
/// Shared by the reader and the writer so they can never disagree about what a line means.
fn wslconfig_lines(raw: &str) -> Vec<(String, Option<(String, String)>, &str)> {
    let mut section = String::new();
    // Editors that save "UTF-8 with BOM" put an invisible character in front of the first line.
    raw.trim_start_matches('\u{feff}')
        .lines()
        .map(|line| {
            let text = line.trim();
            if text.starts_with('[') && text.ends_with(']') {
                section = text.to_ascii_lowercase();
                return (section.clone(), None, line);
            }
            let comment = text.starts_with('#') || text.starts_with(';');
            let setting = text
                .split_once('=')
                .filter(|_| !comment)
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()));
            (section.clone(), setting, line)
        })
        .collect()
}

/// Reads `memory` (under `[wsl2]`) and `autoMemoryReclaim` (under `[experimental]`), the sections
/// Microsoft documents: https://learn.microsoft.com/windows/wsl/wsl-config
pub fn parse_wslconfig_summary(raw: &str) -> (Option<String>, Option<String>) {
    let mut mem = None;
    let mut reclaim = None;
    for (section, setting, _) in wslconfig_lines(raw) {
        match (section.as_str(), setting) {
            ("[wsl2]", Some((key, value))) if key == "memory" => mem = Some(value),
            ("[experimental]", Some((key, value))) if key == "automemoryreclaim" => reclaim = Some(value),
            _ => {}
        }
    }
    (mem, reclaim)
}

/// Pure helper that sets `memory` in `[wsl2]` and makes sure `autoMemoryReclaim` is set in
/// `[experimental]`, keeping every other line as it was. A reclaim mode the user already chose is
/// kept; the copy that v0.4 and earlier wrote under `[wsl2]`, where WSL ignores it, is removed.
pub fn apply_wslconfig_edit(existing: Option<&str>, memory_gb: u32) -> String {
    let mem_line = format!("memory={}GB", memory_gb.clamp(2, 64));
    let raw = existing.unwrap_or("# Written by RamIQ. By default WSL may use half of this PC's memory.\n");
    let lines = wslconfig_lines(raw);
    let has = |section: &str| lines.iter().any(|(s, setting, _)| s == section && setting.is_none());
    let has_reclaim = parse_wslconfig_summary(raw).1.is_some();

    let mut out: Vec<String> = Vec::new();
    for (section, setting, line) in &lines {
        let key = setting.as_ref().map(|(k, _)| k.as_str());
        if section == "[wsl2]" && matches!(key, Some("memory") | Some("automemoryreclaim")) {
            continue; // written again below, right under the section title
        }
        out.push(line.to_string());
        let is_title = setting.is_none() && line.trim().eq_ignore_ascii_case(section) && !section.is_empty();
        if is_title && section == "[wsl2]" && !out.contains(&mem_line) {
            out.push(mem_line.clone());
        }
        if is_title && section == "[experimental]" && !has_reclaim {
            out.push(RECLAIM_LINE.to_string());
        }
    }
    for (section, line, needed) in
        [("[wsl2]", mem_line.as_str(), true), ("[experimental]", RECLAIM_LINE, !has_reclaim)]
    {
        if needed && !has(section) {
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push(section.to_string());
            out.push(line.to_string());
        }
    }
    out.join("\n") + "\n"
}

/// Lets WSL hand unused memory back to Windows a little at a time while it is idle.
const RECLAIM_LINE: &str = "autoMemoryReclaim=gradual";

/// Safely creates or updates `%USERPROFILE%\.wslconfig` and records the prior file in Undo History.
pub fn upsert_wslconfig(memory_gb: u32) -> Result<String, String> {
    let home = std::env::var("USERPROFILE")
        .map_err(|_| "USERPROFILE environment variable is missing".to_string())?;
    let path = PathBuf::from(home).join(".wslconfig");
    let previous = if path.exists() {
        Some(
            std::fs::read_to_string(&path)
                .map_err(|e| format!("Failed to read {}: {e}", path.display()))?,
        )
    } else {
        None
    };

    let gb = memory_gb.clamp(2, 64);
    let updated = apply_wslconfig_edit(previous.as_deref(), gb);

    undo::journaled(
        format!("Set WSL2/Docker RAM cap to {gb} GB in .wslconfig"),
        UndoAction::WslConfig {
            previous_content: previous,
            written_content: Some(updated.clone()),
        },
        || store::write_atomic(&path, &updated),
    )?;

    Ok(format!("WSL is limited to {gb} GB from its next start. To apply it now, run: wsl --shutdown"))
}

/// Restores `%USERPROFILE%\.wslconfig` to its exact previous content or deletes it if newly created.
/// `written` is what RamIQ put there: when the file has been edited since, it is left alone.
pub fn restore_wslconfig(previous: Option<&str>, written: Option<&str>) -> Result<(), String> {
    let home = std::env::var("USERPROFILE")
        .map_err(|_| "USERPROFILE environment variable is missing".to_string())?;
    let path = PathBuf::from(home).join(".wslconfig");
    if let Some(written) = written {
        let now = if path.exists() {
            std::fs::read_to_string(&path)
                .map_err(|e| format!("Failed to read {}: {e}", path.display()))?
        } else {
            String::new()
        };
        if now != written {
            return Err(format!(
                "{} was edited after RamIQ changed it, so it was left as it is. Edit it by hand to go back.",
                path.display()
            ));
        }
    }
    match previous {
        Some(content) => store::write_atomic(&path, content),
        None => {
            if path.exists() {
                std::fs::remove_file(&path)
                    .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_dangerous_pagefile_sizes() {
        assert!(validate_custom_pagefile("C:", 8192, 4096).is_err());
        assert!(validate_custom_pagefile("C:", 1024, 2048).is_err());
        assert!(validate_custom_pagefile("C:", 512, 8192).is_err());
        assert!(validate_custom_pagefile("123:", 4096, 8192).is_err());
        assert!(validate_custom_pagefile("C:", 4096, 16384).is_ok());
    }

    #[test]
    fn upserts_wslconfig_preserving_existing_settings() {
        let orig = "[wsl2]\nprocessors=4\nmemory=8GB\nswap=2GB\n";
        let next = apply_wslconfig_edit(Some(orig), 6);
        assert!(next.contains("processors=4"));
        assert!(next.contains("swap=2GB"));
        assert!(next.contains("memory=6GB"));
        assert!(next.contains("[experimental]\nautoMemoryReclaim=gradual"), "{next}");

        let (mem, reclaim) = parse_wslconfig_summary(&next);
        assert_eq!(mem.as_deref(), Some("6GB"));
        assert_eq!(reclaim.as_deref(), Some("gradual"));
        assert_eq!(apply_wslconfig_edit(Some(&next), 6), next, "saving twice changes nothing");
    }

    #[test]
    fn wslconfig_reclaim_moves_to_the_section_wsl_reads() {
        // v0.4 wrote the key under [wsl2], where WSL ignores it.
        let old = "[wsl2]\nmemory=8GB\nautoMemoryReclaim=gradual\n\n[experimental]\nsparseVhd=true\n";
        assert_eq!(parse_wslconfig_summary(old).1, None, "the misplaced key does not count");
        let next = apply_wslconfig_edit(Some(old), 8);
        assert_eq!(next.matches("autoMemoryReclaim").count(), 1, "{next}");
        assert!(next.contains("sparseVhd=true"));
        assert_eq!(parse_wslconfig_summary(&next).1.as_deref(), Some("gradual"));
    }

    #[test]
    fn wslconfig_keeps_the_users_own_reclaim_choice_and_comments() {
        let own = "# mine\n[experimental]\nautoMemoryReclaim=dropCache\n[wsl2]\n# cores\nprocessors=2\n";
        let next = apply_wslconfig_edit(Some(own), 4);
        assert!(next.contains("autoMemoryReclaim=dropCache") && !next.contains("gradual"), "{next}");
        assert!(next.contains("# mine") && next.contains("# cores") && next.contains("memory=4GB"));
    }

    #[test]
    fn wslconfig_with_a_byte_order_mark_gets_no_second_section() {
        // Notepad's "UTF-8 with BOM" puts an invisible character before the first bracket.
        let next = apply_wslconfig_edit(Some("\u{feff}[wsl2]\nmemory=8GB\n"), 6);
        assert_eq!(next.matches("[wsl2]").count(), 1, "{next}");
        assert!(next.contains("memory=6GB") && !next.contains("8GB"));
    }

    #[test]
    fn wslconfig_from_nothing_is_complete() {
        let (mem, reclaim) = parse_wslconfig_summary(&apply_wslconfig_edit(None, 6));
        assert_eq!((mem.as_deref(), reclaim.as_deref()), (Some("6GB"), Some("gradual")));
    }

    #[test]
    fn a_custom_page_file_keeps_the_other_drives() {
        let entry = r"C:\pagefile.sys 4096 16384";
        let two = [r"D:\pagefile.sys 1024 2048".to_string(), r"c:\pagefile.sys 0 0".to_string()];
        assert_eq!(replace_drive_entry(&two, entry), [entry, r"D:\pagefile.sys 1024 2048"]);
        assert_eq!(replace_drive_entry(&[r"?:\pagefile.sys".to_string()], entry), [entry]);
    }
}
