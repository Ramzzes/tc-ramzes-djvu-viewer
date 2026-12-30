//! Scroll bars of a window.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::SetScrollInfo;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetScrollInfo, SB_BOTTOM, SB_HORZ, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP,
    SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLBAR_COMMAND, SCROLLINFO,
    SIF_DISABLENOSCROLL, SIF_PAGE, SIF_POS, SIF_RANGE, SIF_TRACKPOS,
};

/// Shows that `screen` of `range` pixels are seen from `position` on.
///
/// The vertical bar is always there, so that it does not change the width that
/// the pages are fitted to. The horizontal one comes and goes, which resizes the
/// window and sends WM_SIZE from inside of this call.
pub fn show(window: HWND, vertical: bool, range: i32, screen: i32, position: i32) {
    let (bar, always) = match vertical {
        true => (SB_VERT, SIF_DISABLENOSCROLL),
        false => (SB_HORZ, 0),
    };
    let info = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS | always,
        nMin: 0,
        nMax: range - 1,
        nPage: screen as u32,
        nPos: position,
        nTrackPos: 0,
    };
    // SAFETY: the structure is as large as it says.
    unsafe { SetScrollInfo(window, bar, &info, 1) };
}

/// What the user does with a scroll bar.
pub enum Move {
    /// By so many pixels.
    By(i32),
    /// To a position, which may be too large.
    To(i32),
}

/// Reads WM_VSCROLL or WM_HSCROLL.
pub fn read(
    window: HWND,
    vertical: bool,
    action: SCROLLBAR_COMMAND,
    line: i32,
    screen: i32,
) -> Option<Move> {
    Some(match action {
        SB_LINEUP => Move::By(-line),
        SB_LINEDOWN => Move::By(line),
        SB_PAGEUP => Move::By(-screen),
        SB_PAGEDOWN => Move::By(screen),
        SB_TOP => Move::To(0),
        SB_BOTTOM => Move::To(i32::MAX),
        // The message itself has only 16 bits for the position.
        SB_THUMBTRACK | SB_THUMBPOSITION => {
            let mut info = SCROLLINFO {
                cbSize: size_of::<SCROLLINFO>() as u32,
                fMask: SIF_TRACKPOS,
                ..Default::default()
            };
            let bar = if vertical { SB_VERT } else { SB_HORZ };
            // SAFETY: the structure is as large as it says.
            unsafe { GetScrollInfo(window, bar, &mut info) };
            Move::To(info.nTrackPos)
        }
        _ => return None,
    })
}
