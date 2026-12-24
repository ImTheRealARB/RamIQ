//! Low-level Windows API (Win32 + NTDLL + PDH) wrappers.
//!
//! Why this module exists:
//! Instead of shelling out to slow PowerShell/WMIC scripts on every call, `ramiq`
//! talks directly to the Windows kernel and performance libraries. That keeps the
//! binary tiny, fast (<50 ms), and free of external dependencies.
//!
//! Rust safety note:
//! Calling C-style OS functions requires `unsafe` blocks because Rust cannot verify
//! what Windows does behind a C pointer. We isolate all `unsafe` OS calls here and
//! expose clean, safe Rust functions to the rest of the codebase.

use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut, read_unaligned};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM,
    LUID, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
    AdjustTokenPrivileges, AllocateAndInitializeSid, SECURITY_ATTRIBUTES, CheckTokenMembership, FreeSid,
    LookupPrivilegeValueW, SECURITY_NT_AUTHORITY, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW,
    GetLogicalDrives, QueryDosDeviceW, VerQueryValueW,
};
use windows_sys::Win32::System::Memory::SetSystemFileCacheSize;
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS,
    HIGH_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, GetProcessInformation,
    OpenEventW, OpenProcess, OpenProcessToken, ProcessMemoryPriority, ProcessPowerThrottling,
    SetEvent, SetPriorityClass, SetProcessInformation, EVENT_MODIFY_STATE,
    IDLE_PRIORITY_CLASS, MEMORY_PRIORITY_INFORMATION,
    MEMORY_PRIORITY_NORMAL, MEMORY_PRIORITY_VERY_LOW, NORMAL_PRIORITY_CLASS,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumWindows, GetForegroundWindow, GetIconInfo, GetWindow, GetWindowThreadProcessId,
    IsWindowVisible, MsgWaitForMultipleObjectsEx, PostMessageW, PrivateExtractIconsW, GW_OWNER, HICON,
    ICONINFO, MWMO_INPUTAVAILABLE, QS_ALLINPUT, SW_SHOWNORMAL, WM_CLOSE,
};

mod files;
mod instance;
mod memlists;
mod notify;
mod pdh;
mod privilege;
mod process;
mod storage;

pub use files::*;
pub use instance::*;
pub use memlists::*;
pub use notify::*;
pub use pdh::*;
pub use privilege::*;
pub use process::*;
pub use storage::*;

// Windows NTSTATUS codes
const STATUS_SUCCESS: i32 = 0;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004_u32 as i32;

// NTDLL SystemInformationClass IDs
const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;
const SYSTEM_PAGEFILE_INFORMATION_CLASS: u32 = 18;
const SYSTEM_MEMORY_LIST_INFORMATION_CLASS: u32 = 80;
const SYSTEM_PROCESS_ID_INFORMATION_CLASS: u32 = 88;
const SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION_CLASS: u32 = 130;

// SYSTEM_MEMORY_LIST_COMMAND values passed to NtSetSystemInformation(80)
const MEMORY_FLUSH_MODIFIED_LIST: i32 = 3;
const MEMORY_PURGE_STANDBY_LIST: i32 = 4;
const MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST: i32 = 5;

// Windows Built-in Administrators group RIDs (Relative Identifiers)
const SECURITY_BUILTIN_DOMAIN_RID: u32 = 0x00000020;
const DOMAIN_ALIAS_RID_ADMINS: u32 = 0x00000220;

// Win32 DRIVE_FIXED constant returned by GetDriveTypeW
const DRIVE_FIXED: u32 = 3;

// Named kernel objects for single-instance enforcement across user sessions
const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\RamIQ_SingleInstance_Mutex";
const WAKE_EVENT_NAME: &str = "Local\\RamIQ_ShowWindow_Event";

/// Windows kernel UTF-16 counted string layout (`UNICODE_STRING`).
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

/// Kernel struct returned by `NtQuerySystemInformation(SystemPagefileInformation)`.
#[repr(C)]
struct SystemPagefileInformation {
    next_entry_offset: u32,
    total_size_pages: u32,
    total_in_use_pages: u32,
    peak_usage_pages: u32,
    pagefile_name: UnicodeString,
}

/// Kernel struct passed to `NtSetSystemInformation(SystemCombinePhysicalMemoryInformation = 130)`.
/// The kernel fills in `pages_combined` with how many duplicate 4 KB pages it merged.
#[repr(C)]
struct MemoryCombineInformationEx {
    handle: HANDLE,
    pages_combined: usize,
    flags: u32,
}

// Direct links into Windows' `ntdll.dll` (the low-level syscall layer)
#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(
        system_information_class: u32,
        system_information: *mut u8,
        system_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    // `system_information` is `*mut u8` because commands like class 130 write output counts back.
    fn NtSetSystemInformation(
        system_information_class: u32,
        system_information: *mut u8,
        system_information_length: u32,
    ) -> i32;
}

// Direct links into `pdh.dll` (Performance Data Helper).
// PDH lets even non-Admin users read Windows performance counters like Standby Cache.
const PDH_FMT_LARGE: u32 = 0x00000400;

#[repr(C)]
struct PdhFmtCounterValue {
    c_status: u32,
    large_value: i64,
}

#[link(name = "pdh")]
extern "system" {
    fn PdhOpenQueryW(data_source: *const u16, user_data: usize, query: *mut isize) -> i32;
    fn PdhAddEnglishCounterW(
        query: isize,
        full_counter_path: *const u16,
        user_data: usize,
        counter: *mut isize,
    ) -> i32;
    fn PdhCollectQueryData(query: isize) -> i32;
    fn PdhGetFormattedCounterValue(
        counter: isize,
        format: u32,
        counter_type: *mut u32,
        value: *mut PdhFmtCounterValue,
    ) -> i32;
    fn PdhCloseQuery(query: isize) -> i32;
}

/// `C:\Windows\System32`, straight from Windows and not from an environment variable.
pub fn system_dir() -> Result<PathBuf, String> {
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("Windows did not say where its system folder is".to_string());
    }
    Ok(PathBuf::from(from_wide_slice(&buf)))
}

/// Converts a Rust string slice into a null-terminated UTF-16 `Vec<u16>`
/// (the string format all `*W` Windows API functions expect).
pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Converts a null-terminated UTF-16 slice into a Rust `String`.
pub fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Decodes a kernel `UNICODE_STRING` whose characters live inside `buf` (the buffer that
/// `NtQuerySystemInformation` filled). Returns `None` for an empty string, or when the pointer
/// and length would reach outside `buf`: a malformed entry is skipped instead of letting
/// `from_raw_parts` read memory we do not own. Copies byte pairs, so alignment never matters.
fn utf16_in_buffer(buf: &[u8], ptr: *const u16, len_bytes: u16) -> Option<String> {
    if ptr.is_null() || len_bytes == 0 {
        return None;
    }
    let start = (ptr as usize).checked_sub(buf.as_ptr() as usize)?;
    let end = start.checked_add(len_bytes as usize)?;
    let bytes = buf.get(start..end)?;
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_snapshot_decodes_real_image_names() {
        let procs = query_all_processes().expect("process snapshot");
        let named = procs.iter().filter(|p| p.name.ends_with(".exe")).count();
        assert!(named * 10 >= procs.len() * 9, "{named} of {} names decoded", procs.len());
        assert!(procs.iter().any(|p| p.name.eq_ignore_ascii_case("explorer.exe") || p.pid == std::process::id()));
    }

    #[test]
    fn utf16_in_buffer_reads_inside_and_rejects_outside() {
        // "ab" as UTF-16 at byte offset 4 of a 10-byte buffer.
        let buf: Vec<u8> = vec![0, 0, 0, 0, b'a', 0, b'b', 0, 0, 0];
        let p = |off: usize| unsafe { buf.as_ptr().add(off) as *const u16 };
        assert_eq!(utf16_in_buffer(&buf, p(4), 4).as_deref(), Some("ab"));
        assert_eq!(utf16_in_buffer(&buf, p(4), 0), None, "empty");
        assert_eq!(utf16_in_buffer(&buf, p(8), 4), None, "runs past the end");
        let outside = 0x10usize as *const u16;
        assert_eq!(utf16_in_buffer(&buf, outside, 2), None, "points before the buffer");
    }

    #[test]
    fn lists_fixed_drives_without_panic() {
        let drives = list_fixed_drives();
        assert!(!drives.is_empty(), "Windows system must have at least one fixed drive");
    }
}
