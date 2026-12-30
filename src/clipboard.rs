//! Copying text.

use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::System::Threading::Sleep;

use crate::gdi::wide;

/// Puts text on the clipboard. Returns whether that worked: another program can
/// keep the clipboard for itself.
pub fn put(owner: HWND, text: &str) -> bool {
    let text = wide(text);
    // SAFETY: the memory is as large as the text. The clipboard takes it over if
    // it accepts it.
    unsafe {
        // Programs that watch the clipboard have it open for moments.
        let mut tries = 0;
        while OpenClipboard(owner) == 0 {
            tries += 1;
            if tries == 10 {
                return false;
            }
            Sleep(10);
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
        let place = GlobalLock(memory);
        let mut done = false;
        if !place.is_null() {
            place
                .cast::<u16>()
                .copy_from_nonoverlapping(text.as_ptr(), text.len());
            GlobalUnlock(memory);
            done = !SetClipboardData(CF_UNICODETEXT.into(), memory).is_null();
        }
        if !done {
            GlobalFree(memory);
        }
        CloseClipboard();
        done
    }
}
