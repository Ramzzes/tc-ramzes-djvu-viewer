//! Windows of the plugin and their messages.
//!
//! The frame is the window that Lister knows. It holds the toolbar, the panel
//! beside the pages and the canvas with the pages and their scroll bars. Lister
//! gives the keyboard to the frame, so all keys are handled there.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    IsWindowEnabled, ReleaseCapture, SetCapture, VIRTUAL_KEY,
};
#[cfg(feature = "selftest")]
use windows_sys::Win32::UI::WindowsAndMessaging::GetPropW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT, GWLP_USERDATA,
    GetAncestor, GetParent, HTCLIENT, IDC_SIZEWE, KillTimer, LoadCursorW, PostMessageW,
    SCROLLBAR_COMMAND, SetCursor, SetTimer, SetWindowLongPtrW, WM_APP, WM_CAPTURECHANGED, WM_CHAR,
    WM_CONTEXTMENU, WM_CREATE, WM_DPICHANGED_AFTERPARENT, WM_ERASEBKGND, WM_HSCROLL, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_PRINTCLIENT, WM_SETCURSOR, WM_SIZE, WM_SYSCHAR,
    WM_SYSKEYDOWN, WM_TIMER, WM_VSCROLL, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_VISIBLE,
    WS_VSCROLL,
};
use windows_sys::w;

use crate::lang::strings;
use crate::module::{self, Class, Classes};
use crate::side::{self, Side};
use crate::toolbar::{self, Bar, Command};
use crate::view::{View, with_view};
use crate::{about, dialog, gdi, guard, options, point_of, toc};

const FRAME_CLASS: *const u16 = w!("TCRamzesDjvuViewer");
const CANVAS_CLASS: *const u16 = w!("TCRamzesDjvuViewerPages");

const CLASSES: &[Class] = &[
    (FRAME_CLASS, Some(frame_proc)),
    (CANVAS_CLASS, Some(canvas_proc)),
    (toolbar::CLASS_NAME, Some(toolbar::bar_proc)),
    (side::CLASS_NAME, Some(side::side_proc)),
    (toc::CLASS_NAME, Some(toc::toc_proc)),
];

/// Posted to the frame by a worker thread when something is ready.
pub const WM_WORKER: u32 = WM_APP + 1;
/// The same for a search.
pub const WM_SEARCH: u32 = WM_APP + 2;
/// The same for printing.
pub const WM_PRINTING: u32 = WM_APP + 3;
/// Posted to the frame to open a window over it. `wparam` tells which one.
pub const WM_INFO: u32 = WM_APP + 4;
pub const DOCUMENT: WPARAM = 0;
pub const PROGRAM: WPARAM = 1;
pub const SETTINGS: WPARAM = 2;
/// Posted to the frame to give it the keyboard.
const WM_TAKE_FOCUS: u32 = WM_APP + 5;
/// Posted to the frame to open the menu from the toolbar.
pub const WM_MENU: u32 = WM_APP + 6;
/// Posted to the frame when the screen has another scale than the view. Windows
/// refuses to post its own message about it, which can only be sent.
const WM_SCALE: u32 = WM_APP + 7;
/// Sent by the test host instead of a click on a button.
#[cfg(feature = "selftest")]
const WM_TEST_COMMAND: u32 = WM_APP + 100;

/// Runs after the last change of the window size, so that dragging the border
/// does not render every size on the way.
const RESIZE_TIMER: usize = 1;
const RESIZE_DELAY_MS: u32 = 120;

/// Runs every second while something in the window is not ready.
pub const WATCH_TIMER: usize = 2;

/// Runs while the user selects text with the mouse outside of the window.
pub const SELECT_TIMER: usize = 3;

/// Runs on a full screen, to show the toolbar when the mouse needs it.
pub const SCREEN_TIMER: usize = 4;

/// Runs until Lister shows its window, to open it as the user has chosen.
pub const OPENING_TIMER: usize = 5;

/// Runs after Lister has been told to close.
pub const LEAVING_TIMER: usize = 6;

/// What `create` passes to WM_NCCREATE.
pub struct Start {
    pub path: PathBuf,
    pub flags: i32,
    /// Belongs to the window from then on.
    pub classes: Classes,
}

/// Creates the window and starts reading `path`. Returns null on failure.
pub fn create(parent: HWND, path: PathBuf, flags: i32) -> HWND {
    let Some(classes) = Classes::register(CLASSES) else {
        return null_mut();
    };
    // WM_NCCREATE takes the contents out of the slot.
    let mut slot = Some(Start {
        path,
        flags,
        classes,
    });
    let area = gdi::client_rect(parent);
    // SAFETY: the class is registered, and `slot` outlives the call.
    unsafe {
        CreateWindowExW(
            0,
            FRAME_CLASS,
            null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
            0,
            0,
            area.right,
            area.bottom,
            parent,
            null_mut(),
            module::handle(),
            (&raw mut slot).cast(),
        )
    }
}

/// Destroys the window. Its worker threads end by themselves.
pub fn close(window: HWND) {
    // SAFETY: a wrong handle makes the call fail, nothing else.
    unsafe { DestroyWindow(window) };
    module::clean_up(CLASSES);
}

/// Gives the keyboard to the frame, after the present message.
pub fn take_focus_later(frame: HWND) {
    // SAFETY: no memory is involved.
    unsafe { PostMessageW(frame, WM_TAKE_FOCUS, 0, 0) };
}

/// Asks for the strips soon, when the sizes no longer change.
pub fn request_later(frame: HWND) {
    // SAFETY: the timer belongs to the frame and dies with it.
    unsafe { SetTimer(frame, RESIZE_TIMER, RESIZE_DELAY_MS, None) };
}

unsafe extern "system" fn frame_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the arguments come from Windows.
    let handled = guard(None, || unsafe {
        handle_frame(window, message, wparam, lparam)
    });
    // SAFETY: as above.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

/// Handles a message, or returns `None` to leave it to Windows.
///
/// # Safety
/// The arguments are those of a window procedure.
unsafe fn handle_frame(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_NCCREATE => {
            // SAFETY: `create` passes a pointer to its slot.
            unsafe {
                let slot = (*(lparam as *const CREATESTRUCTW)).lpCreateParams;
                let start = (*slot.cast::<Option<Start>>()).take()?;
                let view = View::new(window, start, dpi_of(window));
                let view = Box::into_raw(Box::new(view));
                SetWindowLongPtrW(window, GWLP_USERDATA, view as _);
            }
            return None;
        }
        WM_NCDESTROY => {
            // SAFETY: takes back the box stored on WM_NCCREATE, once.
            unsafe {
                let view = SetWindowLongPtrW(window, GWLP_USERDATA, 0) as *mut View;
                if !view.is_null() {
                    drop(Box::from_raw(view));
                }
            }
            return None;
        }
        WM_INFO => {
            // SAFETY: a wrong handle gives null.
            let owner = unsafe { GetAncestor(window, GA_ROOT) };
            // The dialog is open already if its owner is switched off.
            // SAFETY: as above.
            if unsafe { IsWindowEnabled(owner) } != 0 {
                let look = with_view(window, View::look)?;
                // This window may be gone after each of them.
                match wparam {
                    DOCUMENT => {
                        let sections = with_view(window, View::info)??;
                        dialog::show(owner, strings().info, &sections, look, false);
                    }
                    PROGRAM => dialog::show(owner, strings().about, &about::read(), look, true),
                    SETTINGS => options::show(owner, window, look),
                    _ => return None,
                }
                take_focus_later(window);
            }
            return Some(0);
        }
        WM_CONTEXTMENU | WM_MENU => {
            // A key instead of the mouse gives -1.
            let (x, y) = point_of(lparam);
            let point = ((x, y) != (-1, -1)).then_some(POINT { x, y });
            let (menu, place) = with_view(window, |view| match message {
                WM_MENU => view.menu(None),
                _ => view.menu(Some(point.unwrap_or_else(|| view.menu_point()))),
            })??;
            // This window may be gone afterwards.
            let action = menu.choose(window, place);
            with_view(window, |view| view.menu_closed(action));
            return Some(0);
        }
        // -1 makes CreateWindowExW fail.
        WM_CREATE => return Some(if create_children(window) { 0 } else { -1 }),
        _ => {}
    }
    with_view(window, |view| {
        match message {
            WM_WORKER => view.worker_done(),
            WM_SEARCH => view.search_news(),
            WM_PRINTING => view.print_news(),
            WM_TIMER if wparam == SELECT_TIMER => view.select_on(),
            WM_TAKE_FOCUS => view.take_focus(),
            WM_SIZE => {
                view.set_dpi(dpi_of(window));
                view.check_screen();
                view.arrange();
            }
            WM_TIMER if wparam == OPENING_TIMER => view.open_window(),
            WM_TIMER if wparam == LEAVING_TIMER => view.stay(),
            // Lister keeps the key for itself, but not its letter.
            WM_CHAR if wparam == 27 => view.escape(),
            WM_TIMER if wparam == SCREEN_TIMER => {
                if view.check_screen() {
                    view.arrange();
                }
            }
            #[cfg(feature = "selftest")]
            WM_TEST_COMMAND => view.command(crate::toolbar::test_command(wparam as u8)?),
            WM_DPICHANGED_AFTERPARENT | WM_SCALE => view.set_dpi(dpi_of(window)),
            WM_TIMER if wparam == RESIZE_TIMER => {
                // SAFETY: the timer belongs to this window.
                unsafe { KillTimer(window, RESIZE_TIMER) };
                // Lister may have changed its border after the size.
                if view.check_screen() {
                    view.arrange();
                }
                view.request();
            }
            WM_TIMER if wparam == WATCH_TIMER => view.still_waiting(),
            WM_KEYDOWN => return view.key(wparam as VIRTUAL_KEY).then_some(0),
            WM_SYSKEYDOWN => return view.alt_key(wparam as VIRTUAL_KEY).then_some(0),
            // Alt+Enter would beep.
            WM_SYSCHAR if wparam == 13 && view.can_fill_screen() => {}
            // Windows passes the wheel on from the canvas to the frame.
            WM_MOUSEWHEEL => view.wheel(wparam, lparam, false),
            WM_MOUSEHWHEEL => view.wheel(wparam, lparam, true),
            // The children cover all but the border of the side panel.
            WM_PAINT => gdi::paint(window, |dc| view.paint_frame(dc)),
            WM_PRINTCLIENT => view.paint_frame(wparam as *mut c_void),
            WM_ERASEBKGND => return Some(1),
            WM_SETCURSOR if wparam == window as WPARAM && view.has_border() => {
                // SAFETY: the cursor is one of Windows.
                unsafe { SetCursor(LoadCursorW(null_mut(), IDC_SIZEWE)) };
                return Some(1);
            }
            WM_LBUTTONDOWN if view.has_border() => {
                view.take_focus();
                view.border_start(point_of(lparam).0);
                // SAFETY: the window belongs to this thread.
                unsafe { SetCapture(window) };
            }
            WM_MOUSEMOVE => view.border_move(point_of(lparam).0),
            // Ends through WM_CAPTURECHANGED.
            // SAFETY: as above.
            WM_LBUTTONUP => _ = unsafe { ReleaseCapture() },
            WM_CAPTURECHANGED => view.border_end(),
            _ => return None,
        }
        Some(0)
    })?
}

/// Dots per inch of the screen that shows the window, as far as Total Commander
/// adapts to it. Otherwise Windows itself stretches the picture.
fn dpi_of(window: HWND) -> u32 {
    #[cfg(feature = "selftest")]
    {
        // The test host has only one screen.
        // SAFETY: the name is a constant.
        let dpi = unsafe { GetPropW(window, w!("TCRamzesDjvuViewerDpi")) } as usize;
        if dpi != 0 {
            return dpi as u32;
        }
    }
    // SAFETY: a wrong handle gives 0.
    match unsafe { GetDpiForWindow(window) } {
        0 => 96,
        dpi => dpi,
    }
}

fn create_children(frame: HWND) -> bool {
    let instance = module::handle();
    let Some(bar) = Bar::new(frame, instance, dpi_of(frame)) else {
        return false;
    };
    let Some(side) = Side::new(frame, instance, dpi_of(frame)) else {
        return false;
    };
    // SAFETY: the class is registered.
    let canvas = unsafe {
        CreateWindowExW(
            0,
            CANVAS_CLASS,
            null(),
            // The toolbar can lie over the pages.
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            frame,
            null_mut(),
            instance,
            null(),
        )
    };
    !canvas.is_null() && with_view(frame, |view| view.attach(bar, side, canvas)).is_some()
}

unsafe extern "system" fn canvas_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = guard(None, || {
        // SAFETY: the parent is the frame.
        let frame = unsafe { GetParent(window) };
        with_view(frame, |view| {
            // The first messages come before the view knows its canvas.
            let known = view.canvas() == window;
            known.then(|| handle_canvas(view, frame, window, message, wparam, lparam))?
        })?
    });
    // After a panic too: the default handler of WM_PAINT marks the window as
    // painted, otherwise Windows would send the message again without end.
    // SAFETY: the arguments come from Windows.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

fn handle_canvas(
    view: &View,
    frame: HWND,
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    let action = (wparam & 0xffff) as SCROLLBAR_COMMAND;
    match message {
        WM_PAINT => {
            gdi::paint(window, |dc| view.paint(dc));
            // Windows announces another screen only to the children of windows
            // that are aware of it in the newest way, which Lister may not be.
            if view.dpi() != dpi_of(frame) {
                // SAFETY: no memory is involved.
                unsafe { PostMessageW(frame, WM_SCALE, 0, 0) };
            }
        }
        WM_PRINTCLIENT => view.paint(wparam as *mut c_void),
        // WM_PAINT fills the whole window itself.
        WM_ERASEBKGND => return Some(1),
        WM_SIZE => {
            request_later(frame);
            view.resized();
        }
        WM_VSCROLL => view.scroll_bar(true, action),
        WM_HSCROLL => view.scroll_bar(false, action),
        WM_LBUTTONDOWN => {
            view.take_focus();
            view.drag_start(point_of(lparam));
            // SAFETY: the window belongs to this thread.
            unsafe { SetCapture(window) };
        }
        WM_MOUSEMOVE => view.drag_move(point_of(lparam)),
        WM_MOUSELEAVE => view.hover(None),
        WM_SETCURSOR if (lparam & 0xffff) as u32 == HTCLIENT => {
            // SAFETY: the cursors are those of Windows.
            unsafe { SetCursor(LoadCursorW(null_mut(), view.cursor())) };
            return Some(1);
        }
        WM_LBUTTONUP => {
            view.click(point_of(lparam));
            // Ends the drag through WM_CAPTURECHANGED.
            // SAFETY: as above.
            unsafe { ReleaseCapture() };
        }
        WM_CAPTURECHANGED => view.drag_end(),
        WM_MBUTTONUP if view.can_fill_screen() => view.command(Command::FullScreen),
        _ => return None,
    }
    Some(0)
}
