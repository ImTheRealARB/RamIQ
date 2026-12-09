//! Fixed drives and live page file usage.

use super::*;

/// Fixed local disk drive summary (used by Pagefile Studio to validate SSD headroom).
#[derive(Debug, Clone)]
pub struct FixedDriveInfo {
    pub letter: String, // e.g. "C:"
    pub total_bytes: u64,
    pub free_bytes: u64,
}

/// Enumerates fixed local drives (`DRIVE_FIXED`) and their total/free disk space.
pub fn list_fixed_drives() -> Vec<FixedDriveInfo> {
    let mut drives = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for idx in 0..26u32 {
        if (mask & (1 << idx)) == 0 {
            continue;
        }
        let letter_char = (b'A' + idx as u8) as char;
        let root = format!("{letter_char}:\\");
        let wide_root = to_wide(&root);
        let dtype = unsafe { GetDriveTypeW(wide_root.as_ptr()) };
        if dtype != DRIVE_FIXED {
            continue;
        }
        let mut free_avail: u64 = 0;
        let mut total: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide_root.as_ptr(),
                &mut free_avail,
                &mut total,
                &mut total_free,
            )
        };
        if ok != 0 && total > 0 {
            drives.push(FixedDriveInfo {
                letter: format!("{letter_char}:"),
                total_bytes: total,
                free_bytes: total_free,
            });
        }
    }
    drives
}

/// Live pagefile usage reported directly by the Windows kernel.
#[derive(Debug, Clone)]
pub struct LivePagefile {
    pub path: String,
    pub total_bytes: u64,
    pub in_use_bytes: u64,
    pub peak_bytes: u64,
}

/// Queries active pagefiles directly from `NtQuerySystemInformation(SystemPagefileInformation)`.
/// Uses an 8-byte aligned `Vec<u64>` buffer and unaligned struct reads to eliminate UB.
pub fn query_live_pagefiles(page_size: u64) -> Result<Vec<LivePagefile>, String> {
    let mut buf_size: usize = 4096;
    let mut buf: Vec<u64>;

    loop {
        buf = vec![0u64; buf_size.div_ceil(8)];
        let mut needed: u32 = 0;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PAGEFILE_INFORMATION_CLASS,
                buf.as_mut_ptr().cast::<u8>(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        };

        if status == STATUS_SUCCESS {
            break;
        }
        if status == STATUS_INFO_LENGTH_MISMATCH {
            buf_size = (needed as usize).max(buf_size * 2);
            continue;
        }
        return Err(format!(
            "NtQuerySystemInformation(Pagefile) failed: 0x{:08X}",
            status as u32
        ));
    }

    let raw_bytes = unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8)
    };
    let mut result = Vec::new();
    let mut offset: usize = 0;

    while offset + size_of::<SystemPagefileInformation>() <= raw_bytes.len() {
        let info = unsafe {
            read_unaligned(raw_bytes.as_ptr().add(offset) as *const SystemPagefileInformation)
        };
        if info.total_size_pages == 0 && info.pagefile_name.length == 0 {
            break;
        }

        let raw_name = utf16_in_buffer(raw_bytes, info.pagefile_name.buffer, info.pagefile_name.length)
            .unwrap_or_else(|| String::from("<unknown>"));

        // Strip kernel NT prefix `\??\` so `\??\C:\pagefile.sys` displays cleanly as `C:\pagefile.sys`
        let clean_path = raw_name.strip_prefix(r"\??\").unwrap_or(&raw_name).to_string();

        result.push(LivePagefile {
            path: clean_path,
            total_bytes: info.total_size_pages as u64 * page_size,
            in_use_bytes: info.total_in_use_pages as u64 * page_size,
            peak_bytes: info.peak_usage_pages as u64 * page_size,
        });

        if info.next_entry_offset == 0 {
            break;
        }
        let Some(next) = offset.checked_add(info.next_entry_offset as usize) else {
            break;
        };
        if next <= offset || next >= raw_bytes.len() {
            break;
        }
        offset = next;
    }

    Ok(result)
}
