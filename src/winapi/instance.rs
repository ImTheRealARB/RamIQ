//! Single-instance mutex and the wake event a second launch uses to show the first window.

use super::*;

/// Safe `Send` wrapper for a Win32 `HANDLE` passed across threads (such as the wake event).
#[derive(Clone, Copy)]
pub struct SendHandle(isize);

impl SendHandle {
    fn from_handle(h: HANDLE) -> Self {
        Self(h as isize)
    }
    pub(super) fn as_handle(self) -> HANDLE {
        self.0 as HANDLE
    }
}

/// RAII guard keeping the single-instance Windows Mutex open until `main()` exits.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Acquires the single-instance mutex. Returns `None` if another RamIQ instance already owns it.
///
/// When `wait_for_handoff` is true (UAC `--elevated` relaunch), we poll briefly so the
/// exiting non-admin parent process has time to close its mutex handle cleanly.
pub fn acquire_single_instance(wait_for_handoff: bool) -> Option<SingleInstanceGuard> {
    let wide = to_wide(SINGLE_INSTANCE_MUTEX_NAME);
    // Long enough for a clean that is still running in the old process.
    let attempts = if wait_for_handoff { 100 } else { 1 };

    for attempt in 0..attempts {
        unsafe {
            let handle = CreateMutexW(null(), 0, wide.as_ptr());
            if handle.is_null() {
                return None;
            }
            let err = GetLastError();
            if err != ERROR_ALREADY_EXISTS {
                return Some(SingleInstanceGuard { handle });
            }
            CloseHandle(handle);
        }
        if attempt + 1 < attempts {
            thread::sleep(Duration::from_millis(100));
        }
    }
    None
}

/// Creates (or opens) the auto-reset wake event monitored by the tray thread.
///
/// The access list matters when RamIQ runs as admin: by default only admins could set the event,
/// so opening RamIQ from the Start menu would do nothing at all. It lets every signed-in user
/// (`IU`) set the event (0x100002 = set + wait) and gives full control to admins and Windows.
pub fn create_wake_event() -> Option<SendHandle> {
    let wide = to_wide(WAKE_EVENT_NAME);
    let access = to_wide("D:(A;;GA;;;BA)(A;;GA;;;SY)(A;;0x100002;;;IU)S:(ML;;NW;;;ME)");
    let h = unsafe {
        let mut descriptor = null_mut();
        let ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            access.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        );
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // Without a descriptor Windows' default list applies, which is right for a normal start.
        // The descriptor (a few dozen bytes) lives as long as the process; it is made once.
        let attributes = if ok != 0 { &attributes as *const SECURITY_ATTRIBUTES } else { null() };
        CreateEventW(attributes, 0, 0, wide.as_ptr())
    };
    if h.is_null() {
        None
    } else {
        Some(SendHandle::from_handle(h))
    }
}

/// Signals an already-running RamIQ instance to unhide and focus its main window.
pub fn signal_existing_instance_show() {
    let wide = to_wide(WAKE_EVENT_NAME);
    unsafe {
        let h = OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr());
        if !h.is_null() {
            SetEvent(h);
            CloseHandle(h);
        }
    }
}

/// Creates a private event the other threads use to poke the tray thread ("quit", "refresh").
pub fn create_nudge_event() -> Option<SendHandle> {
    let h = unsafe { CreateEventW(null(), 0, 0, null()) };
    (!h.is_null()).then(|| SendHandle::from_handle(h))
}

/// Sets an event, waking whichever thread waits on it.
pub fn set_event(ev: SendHandle) {
    unsafe { SetEvent(ev.as_handle()) };
}

/// Sleeps until one of `events` is set, a window message arrives, or `timeout_ms` passes.
/// Returns the index of the event that fired, if one did. This replaces a timer that woke the
/// tray thread four times a second for nothing.
pub fn wait_for_events_or_messages(events: &[SendHandle], timeout_ms: u32) -> Option<usize> {
    let handles: Vec<HANDLE> = events.iter().map(|e| e.as_handle()).collect();
    let res = unsafe {
        MsgWaitForMultipleObjectsEx(
            handles.len() as u32,
            handles.as_ptr(),
            timeout_ms,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        )
    };
    let index = res.wrapping_sub(WAIT_OBJECT_0) as usize;
    (index < handles.len()).then_some(index)
}
