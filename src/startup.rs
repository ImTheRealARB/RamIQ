//! Windows Startup Apps auditor and reversible toggle.
//!
//! Covers BOTH classic desktop startup entries AND Microsoft Store (UWP/MSIX) startup tasks:
//! 1. Classic Registry `Run` / `Run32` + Startup folders: synced with Task Manager via
//!    `Explorer\StartupApproved\*` 12-byte flags (`even` first byte = enabled, `odd` = disabled).
//! 2. Microsoft Store (UWP/MSIX) apps: stored under
//!    `HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData\<PackageFamilyName>\<TaskId>`
//!    where `REG_DWORD State` is `2` = Enabled, `0`/`1` = Disabled, `3`/`4` = Policy-locked.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use serde::Serialize;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD,
    REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use crate::undo::{self, UndoAction};
use crate::winapi;

const UWP_SYSTEM_APP_DATA_KEY: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

/// Startup items we refuse to disable because they protect Windows security or core input.
const PROTECTED_STARTUP_NAMES: &[&str] = &[
    "securityhealth",
    "windowsdefender",
    "ctfmon",
    "realtek",
];

#[derive(Debug, Clone, Serialize)]
pub struct StartupItem {
    pub name: String,
    pub command: String,
    pub scope: String,           // "HKCU" or "HKLM"
    pub source_label: String,    // e.g. "HKCU\\Run", "HKLM\\Run", "UserStartupFolder", "Microsoft Store App"
    pub approved_subkey: String, // StartupApproved subkey OR full UWP AppModel subkey path
    pub enabled: bool,
    pub protected: bool,
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Whether RamIQ's own value under the user's `Run` key exists and is not switched off in Task
/// Manager.
pub fn own_run_value_enabled(name: &str) -> bool {
    enum_reg_string_values(HKEY_CURRENT_USER, RUN_KEY).iter().any(|(n, _)| n == name)
        && is_enabled_in_approved(&read_approved_map(HKEY_CURRENT_USER, RUN_APPROVED_KEY), name)
}

/// Writes RamIQ's own value under the user's `Run` key, or removes it with `None`.
pub fn set_own_run_value(name: &str, command: Option<&str>) -> Result<(), String> {
    let (key, value) = (winapi::to_wide(RUN_KEY), winapi::to_wide(name));
    let mut hkey: HKEY = null_mut();
    let res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if res != 0 {
        return Err(format!("Could not open the Windows startup list (error {res})"));
    }
    let res = unsafe {
        let res = match command {
            Some(command) => {
                let data = winapi::to_wide(command);
                RegSetValueExW(hkey, value.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32)
            }
            None => RegDeleteValueW(hkey, value.as_ptr()),
        };
        RegCloseKey(hkey);
        res
    };
    if res != 0 && !(command.is_none() && res == ERROR_FILE_NOT_FOUND) {
        return Err(format!("Could not change the Windows startup list (error {res})"));
    }
    // Clears a "disabled" mark left by Task Manager, so switching on here really switches on.
    restore_approved_value("HKCU", RUN_APPROVED_KEY, name, None)
}

/// Where Windows keeps programs that only an administrator can change.
pub fn program_files_dir() -> Option<String> {
    enum_reg_string_values(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion")
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("ProgramFilesDir"))
        .map(|(_, dir)| dir)
}

/// Scans classic `Run` keys, Startup folders, AND Microsoft Store (UWP) startup tasks.
pub fn list_startup_items() -> Vec<StartupItem> {
    let mut items = Vec::new();

    // 1. Classic Registry Run keys (paired with their official StartupApproved subkeys)
    let reg_sources: &[(HKEY, &str, &str, &str, &str)] = &[
        (
            HKEY_CURRENT_USER,
            "HKCU",
            "HKCU\\Run",
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
        ),
        (
            HKEY_LOCAL_MACHINE,
            "HKLM",
            "HKLM\\Run",
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
        ),
        (
            HKEY_LOCAL_MACHINE,
            "HKLM",
            "HKLM\\Run32",
            r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
        ),
    ];

    for &(root, scope, label, run_path, approved_path) in reg_sources {
        let approved_map = read_approved_map(root, approved_path);
        for (name, cmd) in enum_reg_string_values(root, run_path) {
            let enabled = is_enabled_in_approved(&approved_map, &name);
            let protected = is_protected_startup(&name);
            items.push(StartupItem {
                name,
                command: cmd,
                scope: scope.to_string(),
                source_label: label.to_string(),
                approved_subkey: approved_path.to_string(),
                enabled,
                protected,
            });
        }
    }

    // 2. Startup Folders (User & All-Users)
    let mut folder_sources: Vec<(HKEY, &str, &str, PathBuf, &str)> = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        folder_sources.push((
            HKEY_CURRENT_USER,
            "HKCU",
            "UserStartupFolder",
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup"),
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
        ));
    }
    if let Ok(progdata) = std::env::var("ProgramData") {
        folder_sources.push((
            HKEY_LOCAL_MACHINE,
            "HKLM",
            "CommonStartupFolder",
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup"),
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder",
        ));
    }

    for (root, scope, label, dir, approved_path) in folder_sources {
        let approved_map = read_approved_map(root, approved_path);
        if let Ok(read_dir) = fs::read_dir(&dir) {
            for entry in read_dir.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let enabled = is_enabled_in_approved(&approved_map, &fname);
                let protected = is_protected_startup(&fname);
                items.push(StartupItem {
                    name: fname,
                    command: entry.path().display().to_string(),
                    scope: scope.to_string(),
                    source_label: label.to_string(),
                    approved_subkey: approved_path.to_string(),
                    enabled,
                    protected,
                });
            }
        }
    }

    // 3. Microsoft Store (UWP / MSIX) Startup Tasks in HKCU AppModel\SystemAppData
    items.extend(list_uwp_startup_items());

    // Sort: Enabled items first, then alphabetically
    items.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    items
}

/// Enumerates Microsoft Store / MSIX packaged startup tasks from `AppModel\SystemAppData`.
fn list_uwp_startup_items() -> Vec<StartupItem> {
    let mut items = Vec::new();
    for pkg_name in enum_subkeys(HKEY_CURRENT_USER, UWP_SYSTEM_APP_DATA_KEY) {
        let pkg_subkey = format!(r"{UWP_SYSTEM_APP_DATA_KEY}\{pkg_name}");
        for task_id in enum_subkeys(HKEY_CURRENT_USER, &pkg_subkey) {
            let task_subkey = format!(r"{pkg_subkey}\{task_id}");
            let Some(state) = read_reg_dword(HKEY_CURRENT_USER, &task_subkey, "State") else {
                continue;
            };
            let (enabled, policy_locked) = decode_uwp_state(state);
            let display_name = format_uwp_display_name(&pkg_name, &task_id);
            let protected = policy_locked || is_protected_startup(&display_name);

            items.push(StartupItem {
                name: display_name,
                command: format!("{pkg_name} ({task_id})"),
                scope: "HKCU".to_string(),
                source_label: "Microsoft Store App".to_string(),
                approved_subkey: task_subkey,
                enabled,
                protected,
            });
        }
    }
    items
}

/// Decodes Windows `StartupTaskState` DWORD (`2`/`4` = enabled, `0`/`1`/`3` = disabled, `3`/`4` = policy-locked).
pub fn decode_uwp_state(state: u32) -> (bool, bool) {
    match state {
        2 => (true, false),
        4 => (true, true),
        3 => (false, true),
        _ => (false, false),
    }
}

/// Turns a raw UWP `PackageFamilyName` + `TaskId` into a clean readable name.
/// Example: `5319275A.WhatsAppDesktop_cv1g1gvanyjgm` -> `WhatsAppDesktop`.
pub fn format_uwp_display_name(pkg_family: &str, task_id: &str) -> String {
    let base = pkg_family
        .split('_')
        .next()
        .unwrap_or(pkg_family)
        .trim();
    // Strip leading hex/publisher ID prefixes like `5319275A.` or `B9ECED6F.` or `Microsoft.`
    let cleaned = if let Some((prefix, rest)) = base.split_once('.') {
        if prefix.eq_ignore_ascii_case("Microsoft")
            || prefix.chars().all(|c| c.is_ascii_alphanumeric()) && prefix.len() <= 10
        {
            rest
        } else {
            base
        }
    } else {
        base
    };

    if cleaned.is_empty() {
        task_id.to_string()
    } else {
        cleaned.to_string()
    }
}

fn is_protected_startup(name: &str) -> bool {
    let lower = name.to_lowercase();
    PROTECTED_STARTUP_NAMES.iter().any(|p| lower.contains(p))
}

fn enum_subkeys(root: HKEY, subkey: &str) -> Vec<String> {
    let mut out = Vec::new();
    let wide = winapi::to_wide(subkey);
    let mut hkey: HKEY = null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            root,
            wide.as_ptr(),
            0,
            KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if status != 0 {
        return out;
    }

    let mut idx: u32 = 0;
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let res = unsafe {
            RegEnumKeyExW(
                hkey,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if res != 0 {
            break;
        }
        out.push(String::from_utf16_lossy(&name_buf[..name_len as usize]));
        idx += 1;
    }

    unsafe { RegCloseKey(hkey) };
    out
}

fn read_reg_dword(root: HKEY, subkey: &str, value_name: &str) -> Option<u32> {
    let wide_subkey = winapi::to_wide(subkey);
    let wide_val = winapi::to_wide(value_name);
    let mut hkey: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) } != 0 {
        return None;
    }
    let mut val_type: u32 = 0;
    let mut data: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            wide_val.as_ptr(),
            null_mut(),
            &mut val_type,
            (&mut data as *mut u32).cast::<u8>(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if res == 0 && val_type == REG_DWORD && len == 4 {
        Some(data)
    } else {
        None
    }
}

fn write_reg_dword(root: HKEY, subkey: &str, value_name: &str, value: u32) -> Result<(), String> {
    let wide_subkey = winapi::to_wide(subkey);
    let wide_val = winapi::to_wide(value_name);
    let mut hkey: HKEY = null_mut();
    let status = unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) };
    if status != 0 {
        return Err(format!(
            "Failed to open Registry key `{subkey}` (Win32 error {status})."
        ));
    }
    let bytes = value.to_le_bytes();
    let res = unsafe {
        RegSetValueExW(
            hkey,
            wide_val.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if res != 0 {
        return Err(format!(
            "RegSetValueExW(`{value_name}`) failed (Win32 error {res})."
        ));
    }
    Ok(())
}

/// Decodes Windows `StartupApproved` binary map (`value_name.to_lowercase() -> bytes`).
fn read_approved_map(root: HKEY, subkey: &str) -> HashMap<String, Vec<u8>> {
    let mut map = HashMap::new();
    let wide_subkey = winapi::to_wide(subkey);
    let mut hkey: HKEY = null_mut();
    let status = unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != 0 {
        return map;
    }

    let mut idx: u32 = 0;
    loop {
        let mut name_buf = [0u16; 512];
        let mut name_len = name_buf.len() as u32;
        let mut val_type: u32 = 0;
        let mut data_buf = [0u8; 64];
        let mut data_len = data_buf.len() as u32;

        let res = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null_mut(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        if res != 0 {
            break;
        }
        if val_type == REG_BINARY && data_len > 0 {
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            map.insert(name.to_lowercase(), data_buf[..data_len as usize].to_vec());
        }
        idx += 1;
    }

    unsafe { RegCloseKey(hkey) };
    map
}

/// Checks if a classic startup item is enabled based on its `StartupApproved` bytes.
/// If absent from `StartupApproved`, Windows treats it as ENABLED by default.
/// If present, an ODD first byte (`byte[0] & 1 == 1`) means DISABLED.
fn is_enabled_in_approved(map: &HashMap<String, Vec<u8>>, name: &str) -> bool {
    match map.get(&name.to_lowercase()) {
        Some(bytes) if !bytes.is_empty() => (bytes[0] & 1) == 0,
        _ => true,
    }
}

/// Enumerates all `REG_SZ` / `REG_EXPAND_SZ` values in a Registry `Run` key.
fn enum_reg_string_values(root: HKEY, subkey: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let wide_subkey = winapi::to_wide(subkey);
    let mut hkey: HKEY = null_mut();
    let status = unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != 0 {
        return out;
    }

    let mut idx: u32 = 0;
    loop {
        let mut name_buf = [0u16; 512];
        let mut name_len = name_buf.len() as u32;
        let mut val_type: u32 = 0;
        let mut data_buf = [0u8; 4096];
        let mut data_len = data_buf.len() as u32;

        let res = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null_mut(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        // One value too big for the buffer (error 234) must not hide the ones after it.
        if res == ERROR_MORE_DATA {
            idx += 1;
            continue;
        }
        if res != 0 {
            break;
        }
        if val_type == REG_SZ || val_type == REG_EXPAND_SZ {
            let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let u16_count = (data_len as usize) / 2;
            let mut wchars = Vec::with_capacity(u16_count);
            for chunk in data_buf[..u16_count * 2].chunks_exact(2) {
                wchars.push(u16::from_le_bytes([chunk[0], chunk[1]]));
            }
            let val = winapi::from_wide_slice(&wchars);
            out.push((name, val));
        }
        idx += 1;
    }

    unsafe { RegCloseKey(hkey) };
    out
}

/// Reads the current raw bytes (if any) of a single `StartupApproved` value for undo logging.
fn read_single_approved_value(root: HKEY, subkey: &str, value_name: &str) -> Option<Vec<u8>> {
    let wide_subkey = winapi::to_wide(subkey);
    let wide_val = winapi::to_wide(value_name);
    let mut hkey: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) } != 0 {
        return None;
    }
    let mut val_type: u32 = 0;
    let mut buf = [0u8; 64];
    let mut len = buf.len() as u32;
    let res = unsafe {
        RegQueryValueExW(
            hkey,
            wide_val.as_ptr(),
            null_mut(),
            &mut val_type,
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if res == 0 && val_type == REG_BINARY {
        Some(buf[..len as usize].to_vec())
    } else {
        None
    }
}

/// Writes a 12-byte `StartupApproved` binary flag (`0x03` disabled / `0x02` enabled).
fn write_approved_value(
    root: HKEY,
    subkey: &str,
    value_name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let wide_subkey = winapi::to_wide(subkey);
    let wide_val = winapi::to_wide(value_name);
    let mut hkey: HKEY = null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            root,
            wide_subkey.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if status != 0 {
        return Err(format!(
            "Failed to open Registry key `{subkey}` (Win32 error {status}). HKLM items require Administrator."
        ));
    }
    let res = unsafe {
        RegSetValueExW(
            hkey,
            wide_val.as_ptr(),
            0,
            REG_BINARY,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if res != 0 {
        return Err(format!(
            "RegSetValueExW failed for `{value_name}` (Win32 error {res})."
        ));
    }
    Ok(())
}

/// Used by Undo to restore a `StartupApproved` key to its exact prior state.
pub fn restore_approved_value(
    scope: &str,
    subkey: &str,
    value_name: &str,
    previous_bytes: Option<&[u8]>,
) -> Result<(), String> {
    let root = match scope {
        "HKCU" => HKEY_CURRENT_USER,
        "HKLM" => HKEY_LOCAL_MACHINE,
        other => return Err(format!("Unknown registry scope `{other}`")),
    };
    if scope == "HKLM" && !winapi::is_admin() {
        return Err("Restoring an HKLM startup entry requires Administrator privileges.".to_string());
    }
    match previous_bytes {
        Some(bytes) => write_approved_value(root, subkey, value_name, bytes),
        None => {
            let wide_subkey = winapi::to_wide(subkey);
            let wide_val = winapi::to_wide(value_name);
            let mut hkey: HKEY = null_mut();
            let s = unsafe { RegOpenKeyExW(root, wide_subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) };
            if s != 0 {
                return Err(format!("Failed to open `{subkey}` for restore (error {s})"));
            }
            let res = unsafe { RegDeleteValueW(hkey, wide_val.as_ptr()) };
            unsafe { RegCloseKey(hkey) };
            // 2 = the value is already gone, which is the state we want.
            if res != 0 && res != 2 {
                return Err(format!("Could not restore `{value_name}` (error {res})"));
            }
            Ok(())
        }
    }
}

/// Used by Undo to restore a Microsoft Store (UWP) startup task's `State` DWORD.
pub fn restore_uwp_startup_state(subkey: &str, previous_state: u32) -> Result<(), String> {
    write_reg_dword(HKEY_CURRENT_USER, subkey, "State", previous_state)
}

/// Disables or re-enables a startup app directly from its `StartupItem` metadata.
/// Records the exact prior state in `undo` so every toggle is reversible.
pub fn toggle_startup_item(item: &StartupItem, enable: bool) -> Result<String, String> {
    if !enable && item.protected {
        return Err(format!(
            "Refusing to disable protected or policy-locked startup entry `{}`.",
            item.name
        ));
    }
    if item.enabled == enable {
        let state = if enable { "already enabled" } else { "already disabled" };
        return Ok(format!("`{}` is {state}.", item.name));
    }

    // Handle Microsoft Store (UWP/MSIX) startup tasks in HKCU AppModel\SystemAppData
    if item.source_label == "Microsoft Store App" {
        let prev_state = read_reg_dword(HKEY_CURRENT_USER, &item.approved_subkey, "State")
            .unwrap_or(if item.enabled { 2 } else { 1 });
        let new_state = if enable { 2 } else { 1 };
        let verb = if enable { "Enabled" } else { "Disabled" };
        undo::journaled(
            format!("{verb} Microsoft Store startup `{}`", item.name),
            UndoAction::UwpStartupToggle {
                subkey: item.approved_subkey.clone(),
                previous_state: prev_state,
            },
            || write_reg_dword(HKEY_CURRENT_USER, &item.approved_subkey, "State", new_state),
        )?;
        return Ok(toggle_message(&item.name, enable));
    }

    // Classic Run / StartupFolder toggle via StartupApproved
    if item.scope == "HKLM" && !winapi::is_admin() {
        return Err(format!(
            "`{}` is an all-users (HKLM) startup app. Click Unlock at the top right first.",
            item.name
        ));
    }

    let root = if item.scope == "HKCU" {
        HKEY_CURRENT_USER
    } else {
        HKEY_LOCAL_MACHINE
    };
    let prev = read_single_approved_value(root, &item.approved_subkey, &item.name);

    // 12-byte StartupApproved payload: 0x02 = enabled, 0x03 = disabled
    let mut payload = [0u8; 12];
    payload[0] = if enable { 0x02 } else { 0x03 };

    let verb = if enable { "Enabled" } else { "Disabled" };
    undo::journaled(
        format!("{verb} startup `{}` ({})", item.name, item.source_label),
        UndoAction::StartupToggle {
            scope: item.scope.clone(),
            subkey: item.approved_subkey.clone(),
            value_name: item.name.clone(),
            previous_bytes: prev,
        },
        || write_approved_value(root, &item.approved_subkey, &item.name, &payload),
    )?;
    Ok(toggle_message(&item.name, enable))
}

fn toggle_message(name: &str, enable: bool) -> String {
    if enable {
        format!("{name} will start when you sign in.")
    } else {
        format!("{name} will no longer start when you sign in.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_startup_approved_flags() {
        let mut map = HashMap::new();
        map.insert("app_enabled".to_string(), vec![0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        map.insert("app_enabled_6".to_string(), vec![0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        map.insert("app_disabled".to_string(), vec![0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

        assert!(is_enabled_in_approved(&map, "app_enabled"));
        assert!(is_enabled_in_approved(&map, "app_enabled_6"));
        assert!(!is_enabled_in_approved(&map, "app_disabled"));
        assert!(is_enabled_in_approved(&map, "app_default"));
    }

    #[test]
    fn formats_uwp_names_and_decodes_states() {
        assert_eq!(
            format_uwp_display_name("5319275A.WhatsAppDesktop_cv1g1gvanyjgm", "WhatsAppStartupTask"),
            "WhatsAppDesktop"
        );
        assert_eq!(
            format_uwp_display_name("Microsoft.GamingApp_8wekyb3d8bbwe", "Xbox.App"),
            "GamingApp"
        );
        assert_eq!(
            format_uwp_display_name("Claude_pzs8sxrjxfjjc", "ClaudeStartup"),
            "Claude"
        );
        assert_eq!(decode_uwp_state(0), (false, false));
        assert_eq!(decode_uwp_state(1), (false, false));
        assert_eq!(decode_uwp_state(2), (true, false));
        assert_eq!(decode_uwp_state(3), (false, true));
        assert_eq!(decode_uwp_state(4), (true, true));
    }

    #[test]
    fn protects_security_startup_entries() {
        assert!(is_protected_startup("SecurityHealth"));
        assert!(is_protected_startup("WindowsDefender"));
        assert!(!is_protected_startup("Spotify"));
    }
}
