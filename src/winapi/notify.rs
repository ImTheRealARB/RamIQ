//! Windows notifications through the tray icon, and the tray thread's message pump.

use super::*;
use windows_sys::Win32::Foundation::{LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, SetWindowSubclass, Shell_NotifyIconW, NIF_INFO, NIIF_NONE, NIM_MODIFY,
    NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumThreadWindows, GetClassNameW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG,
    PM_REMOVE, WM_NULL, WM_USER,
};

/// The id of the calling thread, for [`wake_thread`].
pub fn current_thread_id() -> u32 {
    unsafe { GetCurrentThreadId() }
}

/// Ends a [`wait_for_events_or_messages`] of that thread by sending it an empty message.
pub fn wake_thread(id: u32) {
    unsafe { PostThreadMessageW(id, WM_NULL, 0, 0) };
}

/// Handles every window message waiting for this thread.
pub fn pump_messages() {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The hidden window the `tray-icon` crate made on this thread. The crate does not hand it out,
/// but Windows needs it to know which icon a notification belongs to.
fn tray_window() -> Option<HWND> {
    unsafe extern "system" fn visit(hwnd: HWND, out: LPARAM) -> BOOL {
        let mut name = [0u16; 32];
        GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
        if from_wide_slice(&name) == "tray_icon_app" {
            *(out as *mut HWND) = hwnd;
            return 0; // found: stop looking
        }
        1
    }
    let mut found: HWND = null_mut();
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(visit), (&mut found as *mut HWND) as LPARAM) };
    (!found.is_null()).then_some(found)
}

/// Shows a notification. Call it on the tray thread. False when Windows did not take it.
pub fn show_notification(title: &str, text: &str) -> bool {
    let Some(hwnd) = tray_window() else { return false };
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd;
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_NONE;
    copy_text(title, &mut data.szInfoTitle);
    copy_text(text, &mut data.szInfo);
    // The crate numbers its icons from 1 and hides the number. Windows refuses unknown ones, so
    // the first accepted number is ours.
    (1..=64).any(|id| {
        data.uID = id;
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
    })
}

/// Copies text into a fixed Windows buffer, leaving room for the closing zero.
fn copy_text(text: &str, out: &mut [u16]) {
    let mut wide: Vec<u16> = text.encode_utf16().take(out.len() - 1).collect();
    // Never end in the first half of a two-part character (an emoji, for example).
    if wide.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
        wide.pop();
    }
    out[..wide.len()].copy_from_slice(&wide);
    out[wide.len()] = 0;
}

/// Makes a click on a notification set `event`, the same one a second launch uses, so it opens
/// the window.
pub fn open_on_notification_click(event: Option<SendHandle>) {
    unsafe extern "system" fn on_message(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        event: usize,
    ) -> LRESULT {
        // Messages from the taskbar arrive on a number the crate chose above WM_USER.
        if msg >= WM_USER && lparam as u32 & 0xFFFF == NIN_BALLOONUSERCLICK {
            SetEvent(event as HANDLE);
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
    if let (Some(event), Some(hwnd)) = (event, tray_window()) {
        unsafe { SetWindowSubclass(hwnd, Some(on_message), 1, event.as_handle() as usize) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_and_always_ends_with_zero() {
        let mut buf = [1u16; 8];
        copy_text("abcdefghijk", &mut buf);
        assert_eq!(from_wide_slice(&buf), "abcdefg");
        copy_text("abcdef\u{1F600}", &mut buf);
        assert_eq!(from_wide_slice(&buf), "abcdef", "no half emoji");
    }
}
