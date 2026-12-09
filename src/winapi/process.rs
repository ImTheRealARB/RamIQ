//! Per-process calls (foreground app, Efficiency mode, self-trim) and the kernel process snapshot.

use super::*;

/// Returns the PID owning the currently focused foreground Windows window (if any).
pub fn foreground_process_id() -> Option<u32> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        let _ = GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 {
            Some(pid)
        } else {
            None
        }
    }
}

/// Trims RamIQ's own working set when hiding to the System Tray, cutting idle tray RAM
/// down from ~100 MB (OpenGL/window buffers) to ~10-15 MB without losing state.
pub fn trim_current_process_working_set() {
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

/// Toggles Windows 11 **Efficiency Mode** on a single PID by setting:
/// 1. `ProcessPowerThrottling` (EcoQoS execution speed throttling onto E-cores)
/// 2. `ProcessMemoryPriority` (`MEMORY_PRIORITY_VERY_LOW` so Windows trims its pages first under pressure)
/// 3. `SetPriorityClass` (`IDLE_PRIORITY_CLASS` vs `NORMAL_PRIORITY_CLASS`)
pub fn set_process_efficiency_mode(pid: u32, enable: bool) -> Result<(), String> {
    unsafe {
        let handle = OpenProcess(
            PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            return Err(format!(
                "OpenProcess(PID {pid}) failed (Win32 error {})",
                GetLastError()
            ));
        }

        // 1. EcoQoS Power Throttling
        let power = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if enable {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };
        let _ = SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (&power as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );

        // 2. Low Memory Priority (tells Windows Memory Manager to trim these pages first)
        let mem_prio = MEMORY_PRIORITY_INFORMATION {
            MemoryPriority: if enable {
                MEMORY_PRIORITY_VERY_LOW
            } else {
                MEMORY_PRIORITY_NORMAL
            },
        };
        let mem_ok = SetProcessInformation(
            handle,
            ProcessMemoryPriority,
            (&mem_prio as *const MEMORY_PRIORITY_INFORMATION).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        );

        // 3. CPU Priority Class
        let prio_ok = SetPriorityClass(
            handle,
            if enable {
                IDLE_PRIORITY_CLASS
            } else {
                NORMAL_PRIORITY_CLASS
            },
        );

        let err = GetLastError();
        CloseHandle(handle);

        if mem_ok == 0 && prio_ok == 0 {
            return Err(format!(
                "Could not update Efficiency Mode for PID {pid} (Win32 error {err})"
            ));
        }
        Ok(())
    }
}

/// Checks if a process currently has Low Memory Priority or Idle CPU priority (Efficiency Mode).
pub fn is_process_efficiency_mode(pid: u32) -> bool {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut mem_prio = MEMORY_PRIORITY_INFORMATION {
            MemoryPriority: MEMORY_PRIORITY_NORMAL,
        };
        let mem_ok = GetProcessInformation(
            handle,
            ProcessMemoryPriority,
            (&mut mem_prio as *mut MEMORY_PRIORITY_INFORMATION).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        );
        let prio_class = GetPriorityClass(handle);
        CloseHandle(handle);

        (mem_ok != 0 && mem_prio.MemoryPriority <= MEMORY_PRIORITY_LOW)
            || prio_class == IDLE_PRIORITY_CLASS
    }
}

/// Kernel struct returned by `NtQuerySystemInformation(SystemProcessInformation = 5)`.
/// Gives exact WorkingSet, Private Working Set, and Private Commit bytes for ALL processes
/// (including `Memory Compression`, `MsMpEng`, and protected `svchost` services) WITHOUT needing Admin!
#[repr(C)]
struct SystemProcessInformation {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
}

/// Minimal per-process memory record from the kernel snapshot.
#[derive(Debug, Clone)]
pub struct KernelProcessMem {
    pub pid: u32,
    pub name: String,
    pub working_set_bytes: u64,
    pub private_working_set_bytes: u64,
    pub private_bytes: u64,
}

pub fn query_all_processes() -> Result<Vec<KernelProcessMem>, String> {
    let mut buf_size: usize = 512 * 1024; // Start at 512 KB
    let mut buf: Vec<u64>;

    loop {
        buf = vec![0u64; buf_size.div_ceil(8)];
        let mut needed: u32 = 0;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION_CLASS,
                buf.as_mut_ptr().cast::<u8>(),
                (buf.len() * 8) as u32,
                &mut needed,
            )
        };
        if status == STATUS_SUCCESS {
            break;
        }
        if status == STATUS_INFO_LENGTH_MISMATCH {
            // Add extra headroom because new processes can spawn between the two calls
            buf_size = (needed as usize).max(buf_size * 2) + 65536;
            continue;
        }
        return Err(format!(
            "NtQuerySystemInformation(Process) failed: 0x{:08X}",
            status as u32
        ));
    }

    let raw_bytes = unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8)
    };
    let mut out = Vec::new();
    let mut offset: usize = 0;

    while offset + size_of::<SystemProcessInformation>() <= raw_bytes.len() {
        let info = unsafe {
            read_unaligned(raw_bytes.as_ptr().add(offset) as *const SystemProcessInformation)
        };
        let pid = info.unique_process_id as u32;

        // Skip PID 0 (System Idle Process)
        if pid != 0 {
            let name = if let Some(n) = utf16_in_buffer(raw_bytes, info.image_name.buffer, info.image_name.length) {
                n
            } else if pid == 4 {
                "System".to_string()
            } else {
                format!("PID_{pid}")
            };

            let private_ws = info.working_set_private_size.max(0) as u64;
            out.push(KernelProcessMem {
                pid,
                name,
                working_set_bytes: info.working_set_size as u64,
                private_working_set_bytes: private_ws,
                private_bytes: info.pagefile_usage as u64,
            });
        }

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

    Ok(out)
}
