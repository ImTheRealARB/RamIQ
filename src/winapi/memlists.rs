//! Kernel memory-list commands: standby purge, modified flush, page combining, file cache.

use super::*;

/// Purges ONLY the Windows Standby List (cached pages of closed/inactive files).
pub fn purge_standby_list() -> Result<(), String> {
    run_memory_list_command(MEMORY_PURGE_STANDBY_LIST, "MemoryPurgeStandbyList")
}

/// Purges only Low-Priority Standby pages (gentler for Auto-Pilot background triggers).
pub fn purge_low_priority_standby_list() -> Result<(), String> {
    run_memory_list_command(
        MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST,
        "MemoryPurgeLowPriorityStandbyList",
    )
}

/// Flushes Modified (dirty) RAM pages to disk so they move to Standby/Free lists cleanly.
pub fn flush_modified_page_list() -> Result<(), String> {
    run_memory_list_command(MEMORY_FLUSH_MODIFIED_LIST, "MemoryFlushModifiedList")
}

fn run_memory_list_command(cmd: i32, label: &str) -> Result<(), String> {
    if !is_admin() {
        return Err(
            "Kernel memory list operations require Administrator privileges. Click 'Unlock Full Control' in the RamIQ sidebar."
                .to_string(),
        );
    }
    enable_privilege("SeProfileSingleProcessPrivilege")?;

    let mut local_cmd = cmd;
    let status = unsafe {
        NtSetSystemInformation(
            SYSTEM_MEMORY_LIST_INFORMATION_CLASS,
            (&mut local_cmd as *mut i32).cast::<u8>(),
            size_of::<i32>() as u32,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(format!(
            "NtSetSystemInformation({label}) failed with NTSTATUS 0x{:08X}",
            status as u32
        ));
    }
    Ok(())
}

/// Triggers Windows Kernel Physical Page Combining (deduplicates identical RAM pages
/// across running apps into copy-on-write shared pages). Returns bytes combined.
pub fn combine_physical_memory_pages(page_size: u64) -> Result<u64, String> {
    if !is_admin() {
        return Err(
            "Physical page combining requires Administrator privileges. Click 'Unlock Full Control' in the RamIQ sidebar."
                .to_string(),
        );
    }
    enable_privilege("SeProfileSingleProcessPrivilege")?;

    let mut info = MemoryCombineInformationEx {
        handle: null_mut(),
        pages_combined: 0,
        flags: 0,
    };
    let status = unsafe {
        NtSetSystemInformation(
            SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION_CLASS,
            (&mut info as *mut MemoryCombineInformationEx).cast::<u8>(),
            size_of::<MemoryCombineInformationEx>() as u32,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(format!(
            "NtSetSystemInformation(CombinePhysicalMemory) failed with NTSTATUS 0x{:08X}",
            status as u32
        ));
    }
    Ok((info.pages_combined as u64).saturating_mul(page_size))
}

/// Flushes the Windows System File Cache (requires `SeIncreaseQuotaPrivilege` / Admin).
pub fn flush_system_file_cache() -> Result<(), String> {
    if !is_admin() {
        return Err(
            "Flushing the system file cache requires Administrator privileges. Click 'Unlock Full Control' in the RamIQ sidebar."
                .to_string(),
        );
    }
    enable_privilege("SeIncreaseQuotaPrivilege")?;

    let ok = unsafe { SetSystemFileCacheSize(usize::MAX, usize::MAX, 0) };
    if ok == 0 {
        return Err(format!(
            "SetSystemFileCacheSize flush failed (Win32 error {})",
            unsafe { GetLastError() }
        ));
    }
    Ok(())
}
