//! Lister plugin (WLX) for Total Commander that shows DjVu files.
//!
//! This file holds only the exported functions of the WLX interface. Each of
//! them runs its body in [`guard`], so a panic never reaches Total Commander.
//! The interface is described at <https://github.com/ghisler/WLX-SDK>.
#![cfg(windows)]
#![allow(non_snake_case)]

mod about;
mod chunks;
mod clipboard;
mod dialog;
mod document;
mod gdi;
mod icons;
mod info;
mod lang;
mod layout;
mod links;
mod menu;
mod module;
mod options;
mod outline;
mod preview;
mod print;
mod render;
mod rescue;
mod scale;
mod screen;
mod scroll;
mod search;
mod settings;
mod side;
mod text;
mod toc;
mod toolbar;
mod view;
mod window;
mod worker;

use std::ffi::{CStr, OsString, c_char};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
use windows_sys::Win32::Graphics::Gdi::HBITMAP;
use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor};

/// Tells Lister which files to offer to the plugin: by extension, or by the
/// `AT&TFORM` signature. 38 is `&`, which is also an operator in this syntax.
///
/// `MULTIMEDIA` is always true and puts the plugin before the internal viewers.
/// Without it Total Commander hands `.djvu` to IrfanView or XnView if that
/// option is on, and shows plain text if they cannot open the file.
const DETECT_STRING: &str = concat!(
    r#"MULTIMEDIA & ((EXT="DJVU" | EXT="DJV") | "#,
    r#"([0]="A" & [1]="T" & [2]=38 & [3]="T" & [4]="F" & [5]="O" & [6]="R" & [7]="M"))"#,
);

/// Runs `body` and returns `fallback` if it panics.
fn guard<T>(fallback: T, body: impl FnOnce() -> T) -> T {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(value) => value,
        Err(payload) => {
            // Dropping a payload can run code that panics again.
            std::mem::forget(payload);
            fallback
        }
    }
}

/// The position that mouse messages carry.
fn point_of(lparam: LPARAM) -> (i32, i32) {
    let half = |shift: u32| i32::from((lparam >> shift) as i16);
    (half(0), half(16))
}

/// Copies a zero-terminated UTF-16 string.
///
/// # Safety
/// `text` is null or points to a zero-terminated string.
unsafe fn from_wide(text: *const u16) -> Option<OsString> {
    if text.is_null() {
        return None;
    }
    let mut len = 0;
    // SAFETY: the string is zero-terminated, so every read up to the zero is valid.
    let wide = unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(text, len)
    };
    Some(OsString::from_wide(wide))
}

/// Reads a text in the old encoding of Windows. Empty if it is not valid.
fn decode(text: &[u8]) -> Vec<u16> {
    let length = i32::try_from(text.len()).unwrap_or(0);
    // SAFETY: the lengths are those of the buffers.
    unsafe {
        let needed = MultiByteToWideChar(CP_ACP, 0, text.as_ptr(), length, null_mut(), 0);
        let mut wide = vec![0u16; usize::try_from(needed).unwrap_or(0)];
        MultiByteToWideChar(CP_ACP, 0, text.as_ptr(), length, wide.as_mut_ptr(), needed);
        wide
    }
}

/// `ListDefaultParamStruct` of the WLX interface.
#[repr(C)]
pub struct DefaultParams {
    size: i32,
    version_low: u32,
    version_high: u32,
    /// The path of a file for the settings of plugins.
    file: [u8; 260],
}

/// Tells where the settings belong, right after the plugin has been loaded.
///
/// # Safety
/// `params` is null or valid, and as large as its first field says.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListSetDefaultParams(params: *const DefaultParams) {
    guard((), || {
        // SAFETY: guaranteed by the caller. The first field is always there.
        let is_whole =
            !params.is_null() && unsafe { (*params).size } as usize >= size_of::<DefaultParams>();
        if !is_whole {
            return;
        }
        // SAFETY: as above, now for all fields.
        let file = unsafe { (*params).file };
        let end = file.iter().position(|&letter| letter == 0);
        let file = decode(&file[..end.unwrap_or(file.len())]);
        settings::set_suggested_file(&PathBuf::from(OsString::from_wide(&file)));
    });
}

/// Opens `file` in a new child window of `parent`.
///
/// Returns null for a file that is not DjVu, so that Lister tries the next
/// plugin. A damaged DjVu file still gets a window, which shows the error.
///
/// # Safety
/// Called by Total Commander: `parent` is a window of the calling thread and
/// `file` is a zero-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListLoadW(parent: HWND, file: *const u16, flags: i32) -> HWND {
    guard(null_mut(), || {
        // SAFETY: guaranteed by the caller.
        match unsafe { from_wide(file) }.map(PathBuf::from) {
            Some(path) if document::has_signature(&path) => window::create(parent, path, flags),
            _ => null_mut(),
        }
    })
}

/// ANSI form of [`ListLoadW`]. The SDK names `ListLoad` as the one mandatory
/// function; Total Commander on any supported Windows calls `ListLoadW`.
///
/// # Safety
/// As for [`ListLoadW`].
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListLoad(parent: HWND, file: *const c_char, flags: i32) -> HWND {
    guard(null_mut(), || {
        if file.is_null() {
            return null_mut();
        }
        // SAFETY: `file` is zero-terminated.
        let mut wide = decode(unsafe { CStr::from_ptr(file) }.to_bytes());
        wide.push(0);
        // SAFETY: `wide` is zero-terminated, the rest comes from the caller.
        unsafe { ListLoadW(parent, wide.as_ptr(), flags) }
    })
}

/// Closes a window made by [`ListLoadW`].
///
/// # Safety
/// Called by Total Commander on the thread that created `window`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListCloseWindow(window: HWND) {
    guard((), || window::close(window));
}

/// Commands and results of the WLX interface.
const LC_COPY: i32 = 1;
const LC_SELECT_ALL: i32 = 3;
const LC_NEW_PARAMS: i32 = 2;
const LC_SET_PERCENT: i32 = 4;
const LISTPLUGIN_OK: i32 = 0;
const LISTPLUGIN_ERROR: i32 = 1;

/// Handles a command from the menu of Lister.
///
/// # Safety
/// Called by Total Commander on the thread that created `window`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListSendCommand(window: HWND, command: i32, parameter: i32) -> i32 {
    guard(LISTPLUGIN_ERROR, || {
        let done = view::with_view(window, |view| {
            match command {
                LC_COPY => return view.copy(),
                LC_SELECT_ALL => return view.select_all(),
                LC_NEW_PARAMS => view.set_flags(parameter),
                LC_SET_PERCENT => view.go_to_percent(parameter),
                _ => return false,
            }
            true
        });
        match done {
            Some(true) => LISTPLUGIN_OK,
            _ => LISTPLUGIN_ERROR,
        }
    })
}

/// Flags of [`ListSearchTextW`].
const LCS_FIND_FIRST: i32 = 1;
const LCS_MATCH_CASE: i32 = 2;
const LCS_WHOLE_WORDS: i32 = 4;
const LCS_BACKWARDS: i32 = 8;

/// Goes to the next place with this text. If there is none, Lister says so.
///
/// # Safety
/// Called by Total Commander on the thread that created `window`. `text` is a
/// zero-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListSearchTextW(window: HWND, text: *const u16, flags: i32) -> i32 {
    guard(LISTPLUGIN_ERROR, || {
        // SAFETY: guaranteed by the caller.
        let Some(text) = (unsafe { from_wide(text) }) else {
            return LISTPLUGIN_ERROR;
        };
        let query = search::Query {
            text: text.to_string_lossy().into_owned(),
            match_case: flags & LCS_MATCH_CASE != 0,
            whole_words: flags & LCS_WHOLE_WORDS != 0,
        };
        let (forward, first) = (flags & LCS_BACKWARDS == 0, flags & LCS_FIND_FIRST != 0);
        match view::with_view(window, |view| view.find_for_lister(query, forward, first)) {
            Some(true) => LISTPLUGIN_OK,
            _ => LISTPLUGIN_ERROR,
        }
    })
}

/// Asks for a printer and starts to print. `file` is the one in the window.
///
/// # Safety
/// Called by Total Commander on the thread that created `window`. `printer` is
/// null or a zero-terminated string, `margins` is null or valid.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListPrintW(
    window: HWND,
    _file: *const u16,
    printer: *const u16,
    _flags: i32,
    margins: *const RECT,
) -> i32 {
    guard(LISTPLUGIN_ERROR, || {
        // SAFETY: guaranteed by the caller.
        let (printer, margins) = unsafe { (from_wide(printer), margins.as_ref()) };
        let printer: Vec<u16> = printer.map_or(Vec::new(), |name| name.encode_wide().collect());
        let margins = margins.copied().unwrap_or_default();
        let request = view::with_view(window, |view| view.print_request());
        let Some(Some(request)) = request else {
            return LISTPLUGIN_ERROR;
        };
        // The dialog handles messages, so the window may be gone afterwards.
        // SAFETY: a wrong handle gives null.
        let owner = unsafe { GetAncestor(window, GA_ROOT) };
        if let Some(job) = print::choose(owner, &printer, &request) {
            view::with_view(window, |view| view.print(request, job, margins));
        }
        LISTPLUGIN_OK
    })
}

/// Draws the first page for the thumbnails in the list of files, not larger than
/// `width` × `height`. The bitmap belongs to the caller. Null if there is none.
///
/// # Safety
/// `file` is a zero-terminated string. `start` is null or points to the first
/// `length` bytes of the file.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListGetPreviewBitmapW(
    file: *const u16,
    width: i32,
    height: i32,
    start: *const u8,
    length: i32,
) -> HBITMAP {
    guard(null_mut(), || {
        // SAFETY: guaranteed by the caller.
        let Some(path) = (unsafe { from_wide(file) }).map(PathBuf::from) else {
            return null_mut();
        };
        let is_document = match usize::try_from(length) {
            // SAFETY: as above.
            Ok(length) if length > 0 && !start.is_null() => {
                document::is_start(unsafe { std::slice::from_raw_parts(start, length) })
            }
            _ => document::has_signature(&path),
        };
        match (u32::try_from(width), u32::try_from(height)) {
            (Ok(width), Ok(height)) if is_document => preview::bitmap(path, (width, height)),
            _ => null_mut(),
        }
    })
}

/// Writes [`DETECT_STRING`] to `buffer`, which holds `max_len` bytes.
///
/// # Safety
/// `buffer` is null or valid for writes of `max_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ListGetDetectString(buffer: *mut c_char, max_len: i32) {
    guard((), || {
        let max_len = usize::try_from(max_len).unwrap_or(0);
        // A cut expression would be invalid: write all of it or nothing.
        if buffer.is_null() || max_len <= DETECT_STRING.len() {
            return;
        }
        // SAFETY: the text and its terminating zero fit in `max_len` bytes.
        unsafe {
            buffer
                .cast::<u8>()
                .copy_from_nonoverlapping(DETECT_STRING.as_ptr(), DETECT_STRING.len());
            buffer.add(DETECT_STRING.len()).write(0);
        }
    })
}

/// Panics on purpose, for the test host. Returns -1 if the panic was caught.
#[cfg(feature = "selftest")]
#[unsafe(no_mangle)]
pub extern "system" fn SelfTestPanic() -> i32 {
    guard(-1, || panic!("self test"))
}

/// Makes every strip of the first `pages` pages take longer.
#[cfg(feature = "selftest")]
#[unsafe(no_mangle)]
pub extern "system" fn SelfTestDelay(pages: u32, milliseconds: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    worker::selftest::SLOW_PAGES.store(pages as usize, Relaxed);
    worker::selftest::MILLISECONDS.store(milliseconds.into(), Relaxed);
}

/// Draws the current page as it would be printed.
///
/// # Safety
/// `dc` is a device context and `margins` is valid.
#[cfg(feature = "selftest")]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn SelfTestPrint(
    window: HWND,
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    margins: *const RECT,
) -> i32 {
    guard(LISTPLUGIN_ERROR, || {
        let request = view::with_view(window, |view| view.print_request());
        let Some(Some(request)) = request else {
            return LISTPLUGIN_ERROR;
        };
        // SAFETY: guaranteed by the caller.
        print::draw_for_test(dc, &request, unsafe { *margins });
        LISTPLUGIN_OK
    })
}
