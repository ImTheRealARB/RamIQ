//! Single-instance mutex and the wake event a second launch uses to show the first window.

use super::*;

/// Safe `Send` wrapper for a Win32 `HANDLE` passed across threads (such as the wake event).
#[derive(Clone, Copy)]
pub struct SendHandle(isize);

impl SendHandle {
    fn from_handle(h: HANDLE) -> Self {
        Self(h as isize)
    }
    fn as_handle(self) -> HANDLE {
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
    let attempts = if wait_for_handoff { 25 } else { 1 };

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
pub fn create_wake_event() -> Option<SendHandle> {
    let wide = to_wide(WAKE_EVENT_NAME);
    let h = unsafe { CreateEventW(null(), 0, 0, wide.as_ptr()) };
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

/// Non-blocking check (0 ms timeout) called on the tray timer to see if another launch asked us to open.
pub fn poll_wake_event(ev: SendHandle) -> bool {
    unsafe { WaitForSingleObject(ev.as_handle(), 0) == WAIT_OBJECT_0 }
}

/// Closes a `SendHandle` cleanly on thread shutdown.
pub fn close_send_handle(ev: SendHandle) {
    let h = ev.as_handle();
    if !h.is_null() {
        unsafe {
            CloseHandle(h);
        }
    }
}
