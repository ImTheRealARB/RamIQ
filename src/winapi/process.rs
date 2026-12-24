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

/// Hands RamIQ's own idle pages back to Windows once the window is gone and only the tray is left.
pub fn trim_current_process_working_set() {
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

/// What a process had before RamIQ put it in Efficiency mode, so exactly that can be put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriorQos {
    priority_class: u32,
    memory_priority: u32,
}

impl PriorQos {
    /// What Windows gives a normal program. Used when RamIQ was not the one who changed it.
    pub const WINDOWS_DEFAULT: Self =
        Self { priority_class: NORMAL_PRIORITY_CLASS, memory_priority: MEMORY_PRIORITY_NORMAL };
}

/// Opens a process, runs `f` on the handle and always closes it again.
fn with_process<T>(pid: u32, access: u32, f: impl FnOnce(HANDLE) -> T) -> Result<T, String> {
    unsafe {
        let handle = OpenProcess(access, 0, pid);
        if handle.is_null() {
            return Err(match GetLastError() {
                ERROR_ACCESS_DENIED => "Windows does not allow changing this process".to_string(),
                err => format!("the process could not be opened (error {err})"),
            });
        }
        let out = f(handle);
        CloseHandle(handle);
        Ok(out)
    }
}

/// Sets one `SetProcessInformation` value from a plain struct.
unsafe fn set_info<T>(handle: HANDLE, class: i32, value: &T) -> Result<(), String> {
    if SetProcessInformation(handle, class, (value as *const T).cast(), size_of::<T>() as u32) == 0 {
        return Err(format!("Windows refused (error {})", GetLastError()));
    }
    Ok(())
}

/// Puts one process in Windows 11 **Efficiency mode**: slower, cooler cores (EcoQoS), lowest CPU
/// priority, and pages that Windows takes back first. Returns what it had before.
pub fn enter_efficiency_mode(pid: u32) -> Result<PriorQos, String> {
    with_process(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, |handle| unsafe {
        let mut memory = MEMORY_PRIORITY_INFORMATION { MemoryPriority: MEMORY_PRIORITY_NORMAL };
        // A failed read keeps the Windows default, which is what nearly every program has.
        GetProcessInformation(
            handle,
            ProcessMemoryPriority,
            (&mut memory as *mut MEMORY_PRIORITY_INFORMATION).cast(),
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        );
        let class = GetPriorityClass(handle);
        let prior = PriorQos {
            priority_class: if class == 0 { NORMAL_PRIORITY_CLASS } else { class },
            memory_priority: memory.MemoryPriority,
        };
        apply_qos(handle, PROCESS_POWER_THROTTLING_EXECUTION_SPEED, IDLE_PRIORITY_CLASS, MEMORY_PRIORITY_VERY_LOW)?;
        Ok(prior)
    })?
}

/// Takes a process out of Efficiency mode and gives back what it had before.
pub fn leave_efficiency_mode(pid: u32, prior: PriorQos) -> Result<(), String> {
    with_process(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, |handle| unsafe {
        // Only the classes a program can sanely have; "realtime" is never set from here.
        let class = match prior.priority_class {
            c @ (IDLE_PRIORITY_CLASS | BELOW_NORMAL_PRIORITY_CLASS | ABOVE_NORMAL_PRIORITY_CLASS
            | HIGH_PRIORITY_CLASS) => c,
            _ => NORMAL_PRIORITY_CLASS,
        };
        // ControlMask 0 means "Windows decides again". Keeping the bit set with StateMask 0 would
        // instead force the process to always run at full speed.
        apply_qos(handle, 0, class, prior.memory_priority)
    })?
}

unsafe fn apply_qos(handle: HANDLE, throttle: u32, class: u32, memory: u32) -> Result<(), String> {
    let power = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: throttle,
        StateMask: throttle,
    };
    set_info(handle, ProcessPowerThrottling, &power)?;
    set_info(handle, ProcessMemoryPriority, &MEMORY_PRIORITY_INFORMATION { MemoryPriority: memory })?;
    if SetPriorityClass(handle, class) == 0 {
        return Err(format!("Windows refused the priority change (error {})", GetLastError()));
    }
    Ok(())
}

/// True when a process runs in Efficiency mode the way Task Manager defines it: EcoQoS is on AND
/// the CPU priority is idle. Windows and browsers use EcoQoS alone for background work, so
/// checking only one of the two would mark half the PC.
pub fn is_process_efficiency_mode(pid: u32) -> bool {
    with_process(pid, PROCESS_QUERY_LIMITED_INFORMATION, |handle| unsafe {
        let mut power = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: 0,
            StateMask: 0,
        };
        let ok = GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (&mut power as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
        ok != 0
            && power.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0
            && GetPriorityClass(handle) == IDLE_PRIORITY_CLASS
    })
    .unwrap_or(false)
}

/// The program file of any process, protected ones included, without opening it. Windows answers
/// with a device path, which `DriveMap::to_dos_path` turns into `C:\...`.
pub fn process_image_path(pid: u32) -> Option<String> {
    #[repr(C)]
    struct ProcessIdInformation {
        process_id: usize,
        image_name: UnicodeString,
    }
    let mut chars = vec![0u16; 1024];
    let mut info = ProcessIdInformation {
        process_id: pid as usize,
        image_name: UnicodeString {
            length: 0,
            maximum_length: (chars.len() * 2) as u16,
            buffer: chars.as_mut_ptr(),
        },
    };
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PROCESS_ID_INFORMATION_CLASS,
            (&mut info as *mut ProcessIdInformation).cast(),
            size_of::<ProcessIdInformation>() as u32,
            null_mut(),
        )
    };
    let len = info.image_name.length as usize / 2;
    (status == STATUS_SUCCESS && len > 0 && len <= chars.len())
        .then(|| String::from_utf16_lossy(&chars[..len]))
}

/// Asks the windows of these processes to close, exactly like their own close button: an app with
/// unsaved work can still ask the user. Returns how many windows were asked.
pub fn ask_windows_to_close(pids: &[u32]) -> usize {
    struct Search<'a> {
        pids: &'a [u32],
        asked: usize,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        let search = &mut *(data as *mut Search);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        // Only main windows: visible and not owned by another one (dialogs close with their owner).
        if search.pids.contains(&pid)
            && IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
            && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
        {
            search.asked += 1;
        }
        1 // keep going through the list
    }
    let mut search = Search { pids, asked: 0 };
    unsafe { EnumWindows(Some(visit), (&mut search as *mut Search) as LPARAM) };
    search.asked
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
    /// When the process started. Windows reuses process ids, so id + start time names one process.
    pub created: i64,
}

thread_local! {
    /// The half megabyte the kernel fills on every snapshot, kept per thread. The live view asks
    /// every two seconds, and asking Windows for fresh zeroed memory each time was most of its cost.
    static SNAPSHOT_BUFFER: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Every running process and its memory, in one system call. Works without admin rights, for
/// protected processes too.
pub fn query_all_processes() -> Result<Vec<KernelProcessMem>, String> {
    SNAPSHOT_BUFFER.with(|cell| query_into(&mut cell.borrow_mut()))
}

fn query_into(buf: &mut Vec<u64>) -> Result<Vec<KernelProcessMem>, String> {
    let mut buf_size: usize = (buf.len() * 8).max(512 * 1024);

    loop {
        buf.resize(buf_size.div_ceil(8), 0);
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
    let mut out = Vec::with_capacity(320);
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
                created: info.create_time,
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
