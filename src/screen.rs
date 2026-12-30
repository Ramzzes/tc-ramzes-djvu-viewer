//! The full screen of Lister.
//!
//! Lister fills the screen by itself on Alt+Enter and returns on Esc. It just
//! does not see the first key while the plugin has the keyboard, so the plugin
//! passes it on.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    RDW_ALLCHILDREN, RDW_UPDATENOW, RedrawWindow, ScreenToClient,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GWL_STYLE, GetAncestor, GetClassNameW, GetCursorPos, GetPropW, GetWindowLongPtrW,
    IsIconic, IsWindowVisible, IsZoomed, PostMessageW, RemovePropW, SC_MAXIMIZE, SetPropW,
    WM_CLOSE, WM_SYSCOMMAND, WM_SYSKEYDOWN, WS_CAPTION,
};
use windows_sys::w;

use crate::settings::Opening;

/// The window of Lister around `frame`. There is none if the document is shown
/// in a panel of Total Commander.
fn lister(frame: HWND) -> Option<HWND> {
    const CLASS_NAME: &str = "TLister";
    let mut name = [0u16; 32];
    // SAFETY: the length matches the buffer, wrong handles make the calls fail.
    let (root, length) = unsafe {
        let root = GetAncestor(frame, GA_ROOT);
        let length = GetClassNameW(root, name.as_mut_ptr(), name.len() as i32);
        (root, length)
    };
    let name = String::from_utf16_lossy(&name[..length.max(0) as usize]);
    (name == CLASS_NAME).then_some(root)
}

/// Whether Lister fills the screen, or `None` if it cannot.
pub fn state(frame: HWND) -> Option<bool> {
    // SAFETY: no memory is involved.
    let style = unsafe { GetWindowLongPtrW(lister(frame)?, GWL_STYLE) } as u32;
    Some(style & WS_CAPTION != WS_CAPTION)
}

/// Lets Lister fill the screen, or return from there.
pub fn toggle(frame: HWND) {
    /// One key, the number of Enter on the keyboard, and Alt.
    const DETAILS: LPARAM = 1 | 0x1C << 16 | 1 << 29;
    if let Some(lister) = lister(frame) {
        // SAFETY: no memory is involved.
        unsafe { PostMessageW(lister, WM_SYSKEYDOWN, VK_RETURN.into(), DETAILS) };
    }
}

/// Whether Lister has just been started and does not show its window yet. For the
/// next file in the same window it does.
pub fn is_starting(frame: HWND) -> bool {
    // SAFETY: no memory is involved.
    lister(frame).is_some_and(|lister| unsafe { IsWindowVisible(lister) } == 0)
}

/// Whether the window of Lister is there and has the keyboard. The one that shows
/// the file under the cursor of Total Commander never gets it by itself.
pub fn is_active(frame: HWND) -> bool {
    // SAFETY: no memory is involved.
    !is_starting(frame) && lister(frame) == Some(unsafe { GetActiveWindow() })
}

/// Whether the window of Lister is as the user has chosen, or will not be. The
/// user can also start it as an icon.
pub fn is_open(frame: HWND, opening: Opening) -> bool {
    let Some(lister) = lister(frame) else {
        return true;
    };
    // SAFETY: no memory is involved.
    let (is_iconic, is_zoomed) = unsafe { (IsIconic(lister) != 0, IsZoomed(lister) != 0) };
    let is_full = state(frame) == Some(true);
    is_iconic
        || match opening {
            Opening::Usual => true,
            Opening::Maximized => is_zoomed || is_full,
            Opening::FullScreen => is_full,
        }
}

/// Opens the window of Lister in the way that the user has chosen.
pub fn open(frame: HWND, opening: Opening) {
    let Some(lister) = lister(frame).filter(|_| !is_open(frame, opening)) else {
        return;
    };
    match opening {
        Opening::FullScreen => {
            // SAFETY: the name is a constant.
            unsafe { SetPropW(lister, AUTOMATIC, lister) };
            toggle(frame);
        }
        // Like a click on the button in the title.
        Opening::Maximized => {
            // SAFETY: no memory is involved.
            unsafe { PostMessageW(lister, WM_SYSCOMMAND, SC_MAXIMIZE as WPARAM, 0) };
        }
        Opening::Usual => {}
    }
}

/// Tells that `open` has put the window on the full screen. It stays with the
/// window for the next files.
const AUTOMATIC: *const u16 = w!("TCRamzesDjvuViewerFullScreen");

/// Whether the full screen has not been the wish of the user in this window.
pub fn is_automatic(frame: HWND) -> bool {
    // SAFETY: the name is a constant.
    lister(frame).is_some_and(|lister| unsafe { !GetPropW(lister, AUTOMATIC).is_null() })
}

/// The user has left the full screen, so the next one is no longer automatic.
pub fn forget_automatic(frame: HWND) {
    if let Some(lister) = lister(frame) {
        // SAFETY: the name is a constant.
        unsafe { RemovePropW(lister, AUTOMATIC) };
    }
}

/// Closes Lister. It may leave the full screen before that, which is not to be
/// seen.
pub fn close(frame: HWND) {
    if let Some(lister) = lister(frame) {
        cloak(lister, true);
        // SAFETY: no memory is involved.
        unsafe { PostMessageW(lister, WM_CLOSE, 0, 0) };
    }
}

/// Lister is still there although it should be closed.
pub fn reveal(frame: HWND) {
    if let Some(lister) = lister(frame) {
        cloak(lister, false);
    }
}

/// Keeps the window of Lister out of sight as long as this exists. For Lister and
/// for Windows it is an ordinary window meanwhile.
pub struct Cloak(HWND);

impl Cloak {
    pub fn new(frame: HWND) -> Option<Self> {
        let lister = lister(frame)?;
        cloak(lister, true);
        Some(Self(lister))
    }
}

impl Drop for Cloak {
    fn drop(&mut self) {
        // What is seen first has to be there already.
        let flags = RDW_UPDATENOW | RDW_ALLCHILDREN;
        // SAFETY: a wrong handle makes the call fail, nothing else.
        unsafe { RedrawWindow(self.0, null(), null_mut(), flags) };
        cloak(self.0, false);
    }
}

fn cloak(lister: HWND, on: bool) {
    // Wine shows cloaked windows, so the test host looks for this.
    #[cfg(feature = "selftest")]
    // SAFETY: the name is a constant.
    unsafe {
        SetPropW(
            lister,
            w!("TCRamzesDjvuViewerCloaked"),
            usize::from(on) as _,
        )
    };
    let on = i32::from(on);
    // Without the movement that Windows shows for a window that gets larger.
    for attribute in [DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_CLOAK] {
        // SAFETY: both attributes are one number.
        unsafe {
            DwmSetWindowAttribute(
                lister,
                attribute as u32,
                (&raw const on).cast(),
                size_of::<i32>() as u32,
            )
        };
    }
}

/// How many rows of `frame` are above the screen. Lister can move its menu
/// there, and the plugin with it.
pub fn rows_above(frame: HWND) -> i32 {
    let mut corner = POINT { x: 0, y: 0 };
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the structures are complete and writable.
    unsafe {
        ClientToScreen(frame, &mut corner);
        let screen = MonitorFromWindow(frame, MONITOR_DEFAULTTONEAREST);
        match GetMonitorInfoW(screen, &mut monitor) {
            0 => 0,
            _ => (monitor.rcMonitor.top - corner.y).max(0),
        }
    }
}

/// Where the mouse is in `window`.
pub fn mouse(window: HWND) -> (i32, i32) {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: `point` is writable.
    unsafe {
        GetCursorPos(&mut point);
        ScreenToClient(window, &mut point);
    }
    (point.x, point.y)
}
