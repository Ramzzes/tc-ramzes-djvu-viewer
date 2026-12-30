use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ffi::{OsStr, c_char, c_void};
use std::mem::{size_of, transmute, zeroed};
use std::ops::Range;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BitBlt, COLOR_APPWORKSPACE, ClientToScreen,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, GetSysColor, GetUpdateRect, HBITMAP, HDC, InvalidateRect,
    MapWindowPoints, PatBlt, SRCCOPY, SelectObject, ValidateRect, WHITENESS,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_UNICODETEXT, OleInitialize, OleUninitialize};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GR_GDIOBJECTS, GetCurrentProcess, GetCurrentThreadId, GetGuiResources, TlsAlloc, TlsFree,
};
use windows_sys::Win32::UI::Controls::{EM_SETSEL, WM_MOUSELEAVE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    IsWindowEnabled, SetKeyboardState, VIRTUAL_KEY, VK_ADD, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE,
    VK_F11, VK_HOME, VK_LEFT, VK_MBUTTON, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT,
    VK_SUBTRACT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CB_SETCURSEL, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EndMenu,
    EnumChildWindows, EnumThreadWindows, GWL_STYLE, GetClassNameW, GetClientRect, GetCursor,
    GetDlgItem, GetMenuItemCount, GetMenuState, GetMenuStringW, GetParent, GetPropW, GetScrollInfo,
    GetSubMenu, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HMENU, HTCLIENT, IDC_ARROW,
    IDC_HAND, IDC_IBEAM, IDCANCEL, IDOK, IsWindow, KillTimer, LoadCursorW, MF_BYPOSITION,
    MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MSG, MoveWindow, PM_REMOVE, PeekMessageW, PostMessageW,
    RegisterClassW, RemovePropW, SB_VERT, SC_MAXIMIZE, SCROLLINFO, SIF_ALL, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOZORDER, SendMessageW, SetCursorPos, SetPropW,
    SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage,
    WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_COPY, WM_DPICHANGED_AFTERPARENT,
    WM_ERASEBKGND, WM_HSCROLL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_PRINTCLIENT, WM_SETCURSOR, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WM_USER, WNDCLASSW, WS_CAPTION, WS_POPUP, WS_VISIBLE,
};
use windows_sys::w;

const WIDTH: i32 = 1000;
const HEIGHT: i32 = 700;
/// How long a small test file may take, on a slow CI machine.
const PATIENCE: Duration = Duration::from_secs(20);

/// What `GetProcAddress` returns, before it gets its real type.
type Export = unsafe extern "system" fn() -> isize;
type Load = unsafe extern "system" fn(HWND, *const u16, i32) -> HWND;
type LoadAnsi = unsafe extern "system" fn(HWND, *const c_char, i32) -> HWND;
type Close = unsafe extern "system" fn(HWND);
type Detect = unsafe extern "system" fn(*mut c_char, i32);
type SendCommand = unsafe extern "system" fn(HWND, i32, i32) -> i32;
type Search = unsafe extern "system" fn(HWND, *const u16, i32) -> i32;
type Print = unsafe extern "system" fn(HWND, HDC, *const RECT) -> i32;
/// Size and pixels, bottom row first.
type Small = ((i32, i32), Vec<u8>);
type Preview = unsafe extern "system" fn(*const u16, i32, i32, *const u8, i32) -> HBITMAP;
type SetParams = unsafe extern "system" fn(*const DefaultParams);
type Panic = extern "system" fn() -> i32;
type Delay = extern "system" fn(u32, u32);

/// `ListDefaultParamStruct` from listplug.h.
#[repr(C)]
struct DefaultParams {
    size: i32,
    version: [u32; 2],
    file: [u8; 260],
}

struct Plugin {
    module: HMODULE,
    load: Load,
    load_ansi: LoadAnsi,
    close: Close,
    detect: Detect,
    command: SendCommand,
    search: Search,
    print: Print,
    preview: Preview,
    set_params: SetParams,
    panic: Panic,
    delay: Delay,
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The picture for the list of files, and its size. `start` is what the file
/// begins with, if Total Commander tells that.
fn small_picture(
    preview: Preview,
    file: &Path,
    (width, height): (i32, i32),
    start: &[u8],
) -> Option<Small> {
    let file = wide(file.as_os_str());
    // SAFETY: `file` is zero-terminated, `start` has as many bytes as it says.
    // The bitmap belongs to the host.
    unsafe {
        let first = if start.is_empty() {
            null()
        } else {
            start.as_ptr()
        };
        let bitmap = preview(file.as_ptr(), width, height, first, start.len() as i32);
        if bitmap.is_null() {
            return None;
        }
        let mut facts: BITMAP = zeroed();
        let size = size_of::<BITMAP>() as i32;
        assert_eq!(GetObjectW(bitmap, size, (&raw mut facts).cast()), size);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: facts.bmWidth,
            biHeight: facts.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut pixels = vec![0u8; (facts.bmWidth * facts.bmHeight * 4) as usize];
        let dc = CreateCompatibleDC(null_mut());
        let rows = facts.bmHeight as u32;
        let first = pixels.as_mut_ptr().cast();
        let copied = GetDIBits(dc, bitmap, 0, rows, first, &mut info, DIB_RGB_COLORS);
        assert_eq!(copied, facts.bmHeight);
        DeleteDC(dc);
        assert_ne!(DeleteObject(bitmap), 0);
        Some(((facts.bmWidth, facts.bmHeight), pixels))
    }
}

impl Plugin {
    /// Finds every function by its plain name, as Total Commander does. A
    /// decorated 32-bit name such as `_ListLoadW@12` fails here.
    fn load(path: &Path) -> Self {
        let file = wide(path.as_os_str());
        // SAFETY: the types repeat the declarations in listplug.h.
        unsafe {
            let module = LoadLibraryW(file.as_ptr());
            assert!(!module.is_null(), "cannot load {}", path.display());
            let find = |name: &'static [u8]| {
                GetProcAddress(module, name.as_ptr())
                    .unwrap_or_else(|| panic!("no export {}", name.escape_ascii()))
            };
            Self {
                module,
                load: transmute::<Export, Load>(find(b"ListLoadW\0")),
                load_ansi: transmute::<Export, LoadAnsi>(find(b"ListLoad\0")),
                close: transmute::<Export, Close>(find(b"ListCloseWindow\0")),
                detect: transmute::<Export, Detect>(find(b"ListGetDetectString\0")),
                command: transmute::<Export, SendCommand>(find(b"ListSendCommand\0")),
                search: transmute::<Export, Search>(find(b"ListSearchTextW\0")),
                print: transmute::<Export, Print>(find(b"SelfTestPrint\0")),
                preview: transmute::<Export, Preview>(find(b"ListGetPreviewBitmapW\0")),
                set_params: transmute::<Export, SetParams>(find(b"ListSetDefaultParams\0")),
                panic: transmute::<Export, Panic>(find(b"SelfTestPanic\0")),
                delay: transmute::<Export, Delay>(find(b"SelfTestDelay\0")),
            }
        }
    }

    fn open(&self, parent: HWND, file: &Path) -> HWND {
        let file = wide(file.as_os_str());
        // SAFETY: `file` is zero-terminated.
        unsafe { (self.load)(parent, file.as_ptr(), 0) }
    }

    /// See [`small_picture`].
    fn preview(&self, file: &Path, room: (i32, i32), start: &[u8]) -> Option<Small> {
        small_picture(self.preview, file, room, start)
    }

    /// Whether the search of Lister finds the text.
    fn find(&self, window: HWND, text: &str, flags: i32) -> bool {
        let text = wide(OsStr::new(text));
        // SAFETY: the text is zero-terminated.
        unsafe { (self.search)(window, text.as_ptr(), flags) == 0 }
    }

    fn close(&self, window: HWND) {
        // SAFETY: no memory is involved.
        let parent = unsafe { GetParent(window) };
        // SAFETY: the window belongs to this thread.
        unsafe {
            (self.close)(window);
            assert_eq!(IsWindow(window), 0, "the window is still there");
        }
        let is_last = children_of_class(parent, "TCRamzesDjvuViewer").is_empty();
        assert!(!is_last || hints() == 0, "hints of the toolbar are left");
    }

    /// Opens a file and returns the window with the text it ends up with.
    fn open_and_wait(&self, parent: HWND, file: &Path) -> (HWND, String) {
        let window = self.open(parent, file);
        assert!(!window.is_null(), "no window for {}", file.display());
        (window, wait(window))
    }
}

/// How many windows with hints this thread has.
fn hints() -> usize {
    unsafe extern "system" fn count(window: HWND, number: LPARAM) -> i32 {
        // SAFETY: `number` is the variable below.
        unsafe { *(number as *mut usize) += usize::from(class_of(window) == "tooltips_class32") };
        1
    }
    let mut number = 0usize;
    // SAFETY: the variable outlives the call.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(count), &raw mut number as LPARAM) };
    number
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: the length matches the buffer.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length as usize])
}

fn pump_messages() {
    // SAFETY: ordinary message loop.
    unsafe {
        let mut message: MSG = zeroed();
        while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn window_text(window: HWND) -> String {
    let mut text = [0u16; 2048];
    // SAFETY: the length matches the buffer.
    let len = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..len as usize])
}

/// Waits until the window has nothing more to do and returns its text.
fn wait(window: HWND) -> String {
    let start = Instant::now();
    loop {
        pump_messages();
        let text = window_text(window);
        if !text.contains('…') {
            return text;
        }
        assert!(start.elapsed() < PATIENCE, "no result: {text}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn press(window: HWND, key: VIRTUAL_KEY) {
    // SAFETY: the window belongs to this thread.
    unsafe { SendMessageW(window, WM_KEYDOWN, key as usize, 0) };
}

/// Total Commander resizes the plugin window together with its own.
fn resize(window: HWND, width: i32, height: i32) {
    // SAFETY: as above.
    unsafe { MoveWindow(window, 0, 0, width, height, 1) };
    let start = Instant::now();
    // The plugin waits a little for the size to settle.
    while start.elapsed() < Duration::from_millis(200) {
        pump_messages();
        thread::sleep(Duration::from_millis(5));
    }
}

fn gdi_objects() -> u32 {
    // SAFETY: no memory is involved.
    unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) }
}

/// Whether the window looks as before. The toolbar does not count: its buttons
/// for going back and forward depend on what has happened.
fn same(window: HWND, old: &[u8]) -> bool {
    let size = (WIDTH * (HEIGHT - toolbar_height(window)) * 4) as usize;
    picture(window)[..size] == old[..size]
}

/// Draws the window with its children into a bitmap.
fn picture(window: HWND) -> Vec<u8> {
    // SAFETY: `dc` is valid during the call.
    draw(|dc| unsafe {
        SendMessageW(window, WM_ERASEBKGND, dc as usize, 0);
        SendMessageW(window, WM_PRINTCLIENT, dc as usize, 4 /* PRF_CLIENT */);
        for child in children(window) {
            if !is_shown(child, window) {
                continue;
            }
            let (mut place, mut client): (RECT, RECT) = zeroed();
            let mut corner = POINT { x: 0, y: 0 };
            GetWindowRect(child, &mut place);
            GetClientRect(child, &mut client);
            MapWindowPoints(child, window, &mut corner, 1);
            // In a picture of its own: the controls of Wine clip in a wrong place
            // otherwise.
            let (width, height) = (client.right, client.bottom);
            let own = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, width.max(1), height.max(1));
            let old = SelectObject(own, bitmap);
            SendMessageW(child, WM_PRINTCLIENT, own as usize, 4 /* PRF_CLIENT */);
            BitBlt(dc, corner.x, corner.y, width, height, own, 0, 0, SRCCOPY);
            SelectObject(own, old);
            DeleteObject(bitmap);
            DeleteDC(own);
        }
    })
}

/// Gives a bitmap to `paint` and returns its pixels, bottom row first.
fn draw(paint: impl FnOnce(HDC)) -> Vec<u8> {
    // SAFETY: `pixels` points to WIDTH * HEIGHT * 4 bytes until DeleteObject.
    unsafe {
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: WIDTH,
            biHeight: HEIGHT,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut pixels: *mut c_void = null_mut();
        let dc = CreateCompatibleDC(null_mut());
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        assert!(!bitmap.is_null(), "no bitmap");
        let old = SelectObject(dc, bitmap);
        paint(dc);
        let copy =
            std::slice::from_raw_parts(pixels.cast::<u8>(), (WIDTH * HEIGHT * 4) as usize).to_vec();
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        copy
    }
}

/// The windows inside of `window`, outer ones first.
fn children(window: HWND) -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> i32 {
        // SAFETY: `list` is the vector below.
        unsafe { (*(list as *mut Vec<HWND>)).push(window) };
        1
    }
    let mut list = Vec::new();
    // SAFETY: the list outlives the call.
    unsafe { EnumChildWindows(window, Some(add), &raw mut list as LPARAM) };
    list
}

/// Whether the window would be seen if the main window were.
fn is_shown(mut child: HWND, main: HWND) -> bool {
    while child != main {
        // SAFETY: no memory is involved.
        unsafe {
            if GetWindowLongPtrW(child, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
                return false;
            }
            child = GetParent(child);
        }
    }
    true
}

/// The windows of this class inside of `window`.
fn children_of_class(window: HWND, class: &str) -> Vec<HWND> {
    let mut list = children(window);
    list.retain(|&child| class_of(child).eq_ignore_ascii_case(class));
    list
}

fn canvas(window: HWND) -> HWND {
    children_of_class(window, "TCRamzesDjvuViewerPages")[0]
}

/// The fields for the page number, the zoom and the search.
fn fields(window: HWND) -> [HWND; 3] {
    let fields = children_of_class(window, "Edit");
    fields.try_into().expect("three fields")
}

/// Presses a key together with Ctrl. The plugin asks for the state of Ctrl,
/// which belongs to this thread.
fn press_ctrl(window: HWND, key: VIRTUAL_KEY) {
    press_with(VK_CONTROL, window, key);
}

fn press_with(modifier: VIRTUAL_KEY, window: HWND, key: VIRTUAL_KEY) {
    let mut keys = [0u8; 256];
    keys[modifier as usize] = 0x80;
    // SAFETY: the array has the size that Windows expects.
    unsafe { SetKeyboardState(keys.as_ptr()) };
    press(window, key);
    keys[modifier as usize] = 0;
    // SAFETY: as above.
    unsafe { SetKeyboardState(keys.as_ptr()) };
}

/// Sent instead of a click on a button, see `test_command` in the plugin.
const WM_TEST_COMMAND: u32 = WM_APP + 100;

/// Presses a button of the toolbar.
fn push(window: HWND, letter: u8) {
    // SAFETY: the window belongs to this thread.
    unsafe { SendMessageW(window, WM_TEST_COMMAND, letter.into(), 0) };
}

/// What the window text says: page, number of pages, percent.
fn position(text: &str) -> (usize, usize, u32) {
    let mut words = text
        .rsplit(" - ")
        .next()
        .unwrap_or_default()
        .split([' ', '/', '%', '…']);
    let mut number = || words.next().and_then(|word| word.parse().ok());
    match (number(), number(), number()) {
        (Some(page), Some(pages), Some(percent)) => (page, pages, percent as u32),
        _ => panic!("no position in {text}"),
    }
}

fn click(window: HWND, x: i32, y: i32) {
    let point = (y << 16 | x) as isize;
    // SAFETY: the window belongs to this thread.
    unsafe {
        SendMessageW(window, WM_MOUSEMOVE, 0, point);
        SendMessageW(window, WM_LBUTTONDOWN, 1, point);
        SendMessageW(window, WM_LBUTTONUP, 0, point);
    }
}

/// Goes through one good document with everything that the window offers.
fn check_document(plugin: &Plugin, parent: HWND, sample: &Path, pictures: Option<&Path>) {
    let name = sample.file_name().expect("a file").to_string_lossy();
    let opened = Instant::now();
    let (window, text) = plugin.open_and_wait(parent, sample);
    println!("{text}, {} ms", opened.elapsed().as_millis());
    assert!(text.starts_with(&format!("{name} - 1/")), "{text}");
    assert!(
        !text.contains("error") && !text.contains("damaged"),
        "{text}"
    );
    let (_, pages, percent) = position(&text);
    assert!(
        percent <= 100,
        "wider than the window or than the paper: {text}"
    );
    let first = picture(window);
    if let Some(pictures) = pictures {
        save_bmp(&pictures.join(format!("{name}.bmp")), &first);
    }
    assert!(has_page(window, &first), "no page in the window");

    for page in 2..=pages {
        press_ctrl(window, VK_NEXT);
        assert_eq!(position(&wait(window)).0, page);
    }
    println!("  all pages: {} ms", opened.elapsed().as_millis());
    press_ctrl(window, VK_NEXT);
    assert_eq!(position(&wait(window)).0, pages);
    press(window, VK_HOME);
    assert_eq!(position(&wait(window)).0, 1);
    assert!(same(window, &first), "the first page looks different");

    // Screen by screen to the end of the ribbon and back.
    let (mut screens, mut slowest) = (0, Duration::ZERO);
    loop {
        let before = picture(window);
        let started = Instant::now();
        press(window, VK_NEXT);
        wait(window);
        slowest = slowest.max(started.elapsed());
        if same(window, &before) {
            break;
        }
        screens += 1;
        assert!(screens < pages * 100, "no end");
    }
    assert_eq!(position(&window_text(window)).0, pages);
    press(window, VK_END);
    assert_eq!(position(&wait(window)).0, pages);
    for _ in 0..screens + 1 {
        press(window, VK_PRIOR);
    }
    wait(window);
    assert!(same(window, &first), "the way back ends elsewhere");
    println!(
        "  {screens} screens, the slowest: {} ms",
        slowest.as_millis()
    );

    // Zoom.
    push(window, b'H');
    assert_eq!(position(&wait(window)).2, 100);
    for _ in 0..12 {
        press(window, VK_ADD);
    }
    let started = Instant::now();
    let text = wait(window);
    println!("  zoomed: {text}, {} ms", started.elapsed().as_millis());
    assert!(position(&text).2 > 100, "{text}");
    assert!(
        has_page(window, &picture(window)),
        "no page after zooming in"
    );
    for key in [VK_RIGHT, VK_DOWN, VK_LEFT, VK_UP, VK_END, VK_HOME] {
        press(window, key);
        wait(window);
    }
    println!("  moved there: {} ms", started.elapsed().as_millis());
    for _ in 0..20 {
        press(window, VK_SUBTRACT);
    }
    assert!(position(&wait(window)).2 < 100);
    push(window, b'E');
    wait(window);
    if let Some(pictures) = pictures {
        save_bmp(&pictures.join(format!("{name}-page.bmp")), &picture(window));
    }
    push(window, b'R');
    push(window, b'M');
    press(window, VK_HOME);
    wait(window);
    if let Some(pictures) = pictures {
        save_bmp(
            &pictures.join(format!("{name}-width.bmp")),
            &picture(window),
        );
    }

    // The menu of Lister: dark mode, a position in percent, unknown commands.
    // SAFETY: the window belongs to this thread.
    unsafe {
        assert_eq!((plugin.command)(window, 2, 128 | 256), 0);
        assert_eq!((plugin.command)(window, 4, 100), 0);
        assert_eq!(position(&wait(window)).0, pages);
        if let Some(pictures) = pictures {
            save_bmp(&pictures.join(format!("{name}-dark.bmp")), &picture(window));
        }
        assert_eq!((plugin.command)(window, 4, 0), 0);
        assert_eq!(position(&wait(window)).0, 1);
        assert_eq!((plugin.command)(window, 2, 0), 0);
        assert_eq!((plugin.command)(window, 1, 0), 1);
    }

    // The page number: typed, with Enter.
    let [field, percent, _] = fields(window);
    // SAFETY: the text is zero-terminated.
    unsafe { SetWindowTextW(field, w!("2")) };
    press(field, VK_RETURN);
    assert_eq!(position(&wait(window)).0, pages.min(2));
    press(window, VK_HOME);
    // The zoom in percent, too. What makes no sense changes nothing.
    for (typed, expected) in [
        (w!("55"), "55%"),
        (w!("130 %"), "130%"),
        (w!("x"), "130%"),
        (w!("5000"), "800%"),
        (w!("100"), "100%"),
    ] {
        // SAFETY: the text is zero-terminated.
        unsafe { SetWindowTextW(percent, typed) };
        press(percent, VK_RETURN);
        assert!(wait(window).contains(expected), "{}", window_text(window));
        assert_eq!(window_text(percent), expected);
    }
    press(window, VK_HOME);

    for (width, height) in [(200, 390), (0, 0), (3, 3), (1200, 60), (WIDTH, HEIGHT)] {
        resize(window, width, height);
        assert_eq!(position(&wait(window)).0, 1, "at {width} × {height}");
    }
    check_scales(window, &name, pictures);
    plugin.close(window);
}

/// Turns the wheel over the pages by a part of 120.
fn turn_wheel(window: HWND, delta: i16) {
    let state = usize::from(delta as u16) << 16;
    // SAFETY: the window belongs to this thread.
    unsafe { SendMessageW(canvas(window), WM_MOUSEWHEEL, state, 0) };
}

/// The table of contents: long entries take several lines, arrows open and
/// close, a click goes to the page.
fn check_toc(window: HWND, toc: HWND, is_book: bool, save: &dyn Fn(&str, &[u8])) {
    // The height of all entries together, and how far they are scrolled.
    let scroll = || {
        let mut info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_ALL,
            ..Default::default()
        };
        // SAFETY: the structure is complete.
        unsafe { GetScrollInfo(toc, SB_VERT, &mut info) };
        (info.nMax, info.nPos)
    };
    let (usual, _) = scroll();
    let width = gdi_area(toc).right;
    let drag_border = |from: i32, to: i32| {
        let at = |x: i32| (300 << 16 | x) as isize;
        // SAFETY: the window belongs to this thread.
        unsafe {
            // The border lies behind the panel with its scroll bar.
            let mut panel = RECT::default();
            GetWindowRect(toc, &mut panel);
            let edge = panel.right - panel.left + 2;
            SendMessageW(window, WM_LBUTTONDOWN, 1, at(edge));
            SendMessageW(window, WM_MOUSEMOVE, 1, at(edge + to - from));
            SendMessageW(window, WM_LBUTTONUP, 0, at(edge + to - from));
        }
        wait(window);
    };
    // Everything is still there in a narrow panel, on more lines.
    drag_border(width, 100);
    save("outline-narrow", &picture(window));
    let (narrow, _) = scroll();
    assert!(
        narrow > usual,
        "{narrow} in the narrow panel, {usual} before"
    );
    let turn = |delta: i16| {
        let mut point = POINT { x: 20, y: 60 };
        let state = usize::from(delta as u16) << 16;
        // SAFETY: the windows belong to this thread.
        unsafe {
            ClientToScreen(toc, &mut point);
            let point = (point.y << 16 | point.x & 0xffff) as isize;
            SendMessageW(toc, WM_MOUSEWHEEL, state, point);
        }
        scroll().1
    };
    resize(window, WIDTH, 200);
    let page = position(&wait(window)).0;
    assert!(turn(-120) > 0, "the wheel does not scroll the entries");
    assert_eq!(position(&wait(window)).0, page, "it scrolls the pages");
    assert_eq!(turn(240), 0);
    resize(window, WIDTH, HEIGHT);
    drag_border(gdi_area(toc).right, width);
    assert_eq!((scroll().0, gdi_area(toc).right), (usual, width));

    if is_book {
        // The arrow of the second entry closes it, and opens it again.
        click(toc, 10, 33);
        assert!(scroll().0 < usual, "the entry does not close");
        assert_eq!(position(&wait(window)).0, page, "the arrow leads somewhere");
        click(toc, 10, 33);
        assert_eq!(scroll().0, usual, "the entry does not open again");
        // The entry itself is a single line and leads to page 3.
        click(toc, 60, 33);
        assert_eq!(position(&wait(window)).0, 3);
        save("outline-chosen", &picture(window));
    }
}

/// Pages as high as the window can be wider than it. The scroll bar that they
/// need then takes a part of the height, and without it they may fit again. That
/// must neither go round in circles nor leave the pages too high.
fn check_height(window: HWND) {
    push(window, b'V');
    let seen = || gdi_area(canvas(window)).bottom;
    let percent = || position(&wait(window)).2;
    // Wide enough for every page.
    const WIDEST: i32 = 2500;
    resize(window, WIDEST, HEIGHT);
    let high = seen();
    let free = percent();
    let mut kinds = [0; 2];
    for width in (150..1600).step_by(5) {
        // SAFETY: the window belongs to this thread.
        let set = |width| unsafe { MoveWindow(window, 0, 0, width, HEIGHT, 1) };
        set(width);
        let (height, now) = (seen(), percent());
        kinds[usize::from(height < high)] += 1;
        // It does not matter whether the scroll bar was there before.
        for other in [150, WIDEST] {
            set(other);
            set(width);
            assert_eq!((height, now), (seen(), percent()), "{width} wide");
        }
        assert!(
            now <= free,
            "{now}% in a window {width} wide, {free}% before"
        );
        // Not lower than with a scroll bar.
        let least = free * (high as u32 - 45) / high as u32;
        assert!(
            now >= least,
            "{now}% in a window {width} wide, not {least}%"
        );
    }
    assert!(kinds[0] > 0 && kinds[1] > 0, "always the same: {kinds:?}");
    resize(window, WIDTH, HEIGHT);
    // Page by page, too.
    let pages = position(&window_text(window)).1;
    push(window, b'E');
    push(window, b'V');
    for page in 2..=pages {
        press(window, VK_NEXT);
        assert_eq!(position(&wait(window)).0, page);
    }
    push(window, b'R');
    push(window, b'H');
    press(window, VK_HOME);
    wait(window);
}

/// One page at a time, two pages side by side, and the panels.
fn check_modes(plugin: &Plugin, parent: HWND, sample: &Path, pictures: Option<&Path>) {
    let name = sample.file_name().expect("a file").to_string_lossy();
    let save = |kind: &str, pixels: &[u8]| {
        if let Some(pictures) = pictures {
            save_bmp(&pictures.join(format!("{name}-{kind}.bmp")), pixels);
        }
    };
    let switch = |window, letter: u8| {
        push(window, letter);
        position(&wait(window))
    };
    let (window, text) = plugin.open_and_wait(parent, sample);
    let (_, pages, _) = position(&text);
    let ribbon = picture(window);

    // Every screen is a page.
    assert_eq!(switch(window, b'E').0, 1);
    let whole = picture(window);
    for page in 2..=pages + 1 {
        press(window, VK_NEXT);
        assert_eq!(position(&wait(window)).0, page.min(pages));
        assert!(has_page(window, &picture(window)), "no page {page}");
    }
    for page in (1..pages).rev() {
        press(window, VK_PRIOR);
        assert_eq!(position(&wait(window)).0, page);
    }
    press(window, VK_PRIOR);
    assert!(same(window, &whole), "another page after the way back");
    // Small steps of a touch pad turn one page together.
    for (delta, page) in [(-60, 1), (-60, 2), (-60, 2), (60, 2), (60, 1)] {
        turn_wheel(window, delta);
        assert_eq!(position(&wait(window)).0, page.min(pages), "wheel");
    }
    // A zoomed page is scrolled to its end first, and entered from there on the
    // way back.
    switch(window, b'M');
    press(window, VK_ADD);
    let mut steps = 0;
    while pages > 1 && position(&wait(window)).0 == 1 {
        press(window, VK_DOWN);
        steps += 1;
        assert!(steps < 200, "the page does not end");
    }
    assert!(pages == 1 || steps > 1, "a zoomed page was left at once");
    press(window, VK_UP);
    assert_eq!(position(&wait(window)).0, 1);
    press(window, VK_UP);
    assert_eq!(position(&wait(window)).0, 1);

    // As high as the window: every screen is a page, also in the ribbon and
    // after the window has got another size.
    switch(window, b'R');
    press(window, VK_HOME);
    for height in [HEIGHT, HEIGHT - 150] {
        resize(window, WIDTH, height);
        switch(window, b'V');
        let (page, _, percent) = position(&wait(window));
        assert_eq!(page, 1);
        save(&format!("height-{height}"), &picture(window));
        for page in 2..=pages {
            press(window, VK_NEXT);
            let text = wait(window);
            assert_eq!(position(&text).0, page, "as high as the window: {text}");
            save("height-next", &picture(window));
        }
        press(window, VK_HOME);
        push(window, b'E');
        assert!(
            position(&wait(window)).2 <= percent,
            "the whole page is larger"
        );
        push(window, b'R');
    }
    resize(window, WIDTH, HEIGHT);

    check_height(window);

    // Two pages side by side.
    switch(window, b'E');
    switch(window, b'D');
    let pair = picture(window);
    save("pair", &pair);
    let (left, right) = (0..WIDTH / 2, WIDTH / 2..WIDTH);
    assert!(has_page_between(window, &pair, left));
    assert_eq!(has_page_between(window, &pair, right), pages > 1);
    for page in (3..=pages).step_by(2) {
        press(window, VK_NEXT);
        assert_eq!(position(&wait(window)).0, page);
    }
    save("pair-end", &picture(window));
    press(window, VK_HOME);
    switch(window, b'R');
    save("pair-ribbon", &picture(window));
    switch(window, b'D');
    press(window, VK_HOME);
    wait(window);
    assert!(same(window, &ribbon), "another ribbon than before");

    // Thumbnails.
    switch(window, b'T');
    let shown = picture(window);
    save("thumbnails", &shown);
    let side = children_of_class(window, "TCRamzesDjvuViewerSide")[0];
    let mut area = RECT::default();
    // SAFETY: `area` is writable.
    unsafe { GetClientRect(side, &mut area) };
    assert!(area.right > 100, "no room for the thumbnails");
    assert!(
        has_page_between(window, &shown, 0..area.right),
        "no thumbnails"
    );
    assert!(has_page_between(window, &shown, area.right + 10..WIDTH));
    press(window, VK_END);
    wait(window);
    save("thumbnails-end", &picture(window));
    press(window, VK_HOME);
    wait(window);
    assert!(same(window, &shown), "other thumbnails than before");
    // The lowest one that is seen.
    click(side, area.right / 2, area.bottom - 1);
    let clicked = position(&wait(window)).0;
    assert!(clicked > 1 || pages < 3, "a click does not go to the page");
    // The border can be moved.
    // SAFETY: the window belongs to this thread.
    unsafe {
        let at = |x: i32| (300 << 16 | x) as isize;
        SendMessageW(window, WM_LBUTTONDOWN, 1, at(area.right + 2));
        SendMessageW(window, WM_MOUSEMOVE, 1, at(area.right + 102));
        SendMessageW(window, WM_LBUTTONUP, 0, at(area.right + 102));
        let old = area.right;
        GetClientRect(side, &mut area);
        assert_eq!(area.right, old + 100, "the border did not move");
    }
    resize(window, WIDTH, HEIGHT);
    wait(window);
    save("thumbnails-wide", &picture(window));

    // The table of contents takes the place of the thumbnails.
    press(window, VK_HOME);
    switch(window, b'B');
    let toc = children_of_class(window, "TCRamzesDjvuViewerContents")[0];
    if is_shown(toc, window) {
        assert!(!is_shown(side, window), "two panels at a time");
        save("outline", &picture(window));
        check_toc(window, toc, name.starts_with("cyrillic"), &save);
        switch(window, b'B');
        assert!(!is_shown(toc, window), "the panel is still there");
    } else {
        // Without a table of contents nothing happens.
        assert!(is_shown(side, window), "the thumbnails are gone");
        switch(window, b'T');
    }
    press(window, VK_HOME);
    wait(window);
    assert!(same(window, &ribbon), "something is left of the panels");

    // The panels in the dark, on a screen with another scale.
    // SAFETY: the window belongs to this thread.
    let set = |dpi: usize, flags: i32| unsafe {
        SetPropW(window, w!("TCRamzesDjvuViewerDpi"), dpi as *mut c_void);
        SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
        assert_eq!((plugin.command)(window, 2, flags), 0);
    };
    set(192, 128 | 256);
    for (key, kind) in [(b'T', "thumbnails-dark"), (b'B', "outline-dark")] {
        switch(window, key);
        save(kind, &picture(window));
        switch(window, key);
    }
    set(96, 0);
    wait(window);
    assert!(same(window, &ribbon), "another ribbon after the return");

    // Every place of the toolbar gets a click, also in a narrow window.
    // SAFETY: the function fits.
    let timer = unsafe { SetTimer(null_mut(), 0, 20, Some(close_dialog)) };
    let bar = children(window)[0];
    for width in [WIDTH, 640, 420, 200, 60] {
        resize(window, width, HEIGHT);
        save(&format!("{width}"), &picture(window));
        for x in (0..width).step_by(6) {
            click(bar, x, 18);
            wait(window);
        }
    }
    // SAFETY: the timer belongs to this thread.
    unsafe { KillTimer(null_mut(), timer) };
    plugin.close(window);
    println!("  modes, panels and buttons");
}

/// Numbers of the match and of all matches that the window text tells.
fn matches(text: &str) -> Option<(usize, usize)> {
    let mut parts = text.split("%, ").nth(1)?.split(" / ");
    let mut number = || parts.next()?.split([',', '…']).next()?.parse().ok();
    Some((number()?, number()?))
}

fn check_search(plugin: &Plugin, parent: HWND, samples: &[PathBuf], pictures: Option<&Path>) {
    const FIRST: i32 = 1;
    const MATCH_CASE: i32 = 2;
    const WHOLE_WORDS: i32 = 4;
    const BACKWARDS: i32 = 8;
    let sample = |start: &str| {
        let mut samples = samples.iter();
        samples.find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(start)
        })
    };
    let (Some(book), Some(silent)) = (sample("cyrillic"), sample("boy_jb2.")) else {
        println!("search not checked, the documents are others");
        return;
    };
    let (window, _) = plugin.open_and_wait(parent, book);
    let count = |text: &str, flags: i32| {
        assert!(plugin.find(window, text, flags | FIRST), "{text}");
        matches(&wait(window)).expect("matches").1
    };
    let total = count("углекислот", 0);
    assert!(total > 20, "{total}");
    let shown = picture(window);
    if let Some(pictures) = pictures {
        save_bmp(&pictures.join("search.bmp"), &shown);
    }
    let step = |flags, expected| {
        assert!(plugin.find(window, "углекислот", flags));
        assert_eq!(matches(&wait(window)), Some((expected, total)));
    };
    step(FIRST, 1);
    let page = position(&window_text(window)).0;
    step(0, 2);
    step(BACKWARDS, 1);
    // Round the end of the document and back.
    step(BACKWARDS, total);
    assert!(position(&window_text(window)).0 > page);
    step(0, 1);
    assert_eq!(position(&window_text(window)).0, page);
    assert!(same(window, &shown), "another place of the same match");
    for number in 2..=total {
        step(0, number);
    }
    assert!(count("УГЛЕКИСЛОТ", 0) == total);
    assert!(count("углекислот", MATCH_CASE) < total);
    assert!(count("кислота", WHOLE_WORDS) < count("кислота", 0));
    assert!(!plugin.find(window, "УГЛЕКИСЛОТ", MATCH_CASE | FIRST));
    assert!(!plugin.find(window, "no such text", FIRST));
    assert_eq!(matches(&wait(window)), None);
    assert!(!plugin.find(window, "", FIRST));

    // The field in the toolbar.
    let [_, _, field] = fields(window);
    // SAFETY: the text is zero-terminated.
    let type_text = |text: &str| unsafe {
        SetWindowTextW(field, wide(OsStr::new(text)).as_ptr());
    };
    press(window, VK_HOME);
    type_text(" углекислот ");
    press(field, VK_RETURN);
    assert_eq!(matches(&wait(window)), Some((1, total)));
    press(field, VK_RETURN);
    assert_eq!(matches(&wait(window)), Some((2, total)));
    press_with(VK_SHIFT, field, VK_RETURN);
    assert_eq!(matches(&wait(window)), Some((1, total)));
    // One page at a time, and then without the marks.
    push(window, b'E');
    press(field, VK_RETURN);
    assert_eq!(matches(&wait(window)), Some((2, total)));
    if let Some(pictures) = pictures {
        save_bmp(&pictures.join("search-page.bmp"), &picture(window));
    }
    press(field, VK_ESCAPE);
    assert_eq!(matches(&wait(window)), None);
    plugin.close(window);

    // Lister may ask before the document is open.
    let window = plugin.open(parent, book);
    assert!(plugin.find(window, "углекислот", FIRST));
    assert_eq!(matches(&wait(window)), Some((1, total)));
    plugin.close(window);

    // A document without text.
    let (window, _) = plugin.open_and_wait(parent, silent);
    let [number, _, field] = fields(window);
    // SAFETY: no memory is involved.
    unsafe {
        assert_ne!(IsWindowEnabled(number), 0);
        assert_eq!(IsWindowEnabled(field), 0, "nothing to search in");
    }
    assert!(!plugin.find(window, "text", FIRST));
    plugin.close(window);
    println!("search: {total} matches");
}

/// What lies on the clipboard, if it is text.
fn clipboard() -> String {
    // SAFETY: the text on the clipboard ends with a zero and stays there until
    // the clipboard is closed.
    unsafe {
        assert_ne!(OpenClipboard(null_mut()), 0, "no clipboard");
        let memory = GetClipboardData(CF_UNICODETEXT.into());
        let mut text = Vec::new();
        if !memory.is_null() {
            let mut letter = GlobalLock(memory).cast::<u16>();
            while *letter != 0 {
                text.push(*letter);
                letter = letter.add(1);
            }
            GlobalUnlock(memory);
        }
        CloseClipboard();
        String::from_utf16(&text).expect("text")
    }
}

/// Moves the mouse with the left button down.
fn drag(window: HWND, from: (i32, i32), to: (i32, i32)) {
    let at = |(x, y): (i32, i32)| (y << 16 | x & 0xffff) as isize;
    let middle = ((from.0 + to.0) / 2, (from.1 + to.1) / 2);
    // SAFETY: the window belongs to this thread.
    unsafe {
        SendMessageW(window, WM_LBUTTONDOWN, 1, at(from));
        SendMessageW(window, WM_MOUSEMOVE, 1, at(middle));
        SendMessageW(window, WM_MOUSEMOVE, 1, at(to));
        SendMessageW(window, WM_LBUTTONUP, 0, at(to));
    }
}

type Action = Box<dyn FnOnce(HWND)>;

thread_local! {
    /// What to do with the dialog as soon as it is open.
    static ACTION: RefCell<Option<Action>> = RefCell::default();
}

/// Opens a window with the button `letter`, does something with it and closes
/// it.
fn with_dialog(window: HWND, letter: u8, action: impl FnOnce(HWND) + 'static) {
    unsafe extern "system" fn act(_: HWND, _: u32, timer: usize, _: u32) {
        // SAFETY: the windows belong to this thread.
        unsafe {
            KillTimer(null_mut(), timer);
            let dialog = dialog().expect("no window about the document");
            let action = ACTION.with(RefCell::take).expect("an action");
            action(dialog);
            SendMessageW(dialog, WM_COMMAND, IDCANCEL as usize, 0);
        }
    }
    ACTION.set(Some(Box::new(action)));
    push(window, letter);
    // The dialog handles the messages of this thread until it is closed.
    // SAFETY: the function fits.
    unsafe { SetTimer(null_mut(), 0, 200, Some(act)) };
    let start = Instant::now();
    while ACTION.with(|action| action.borrow().is_some()) {
        pump_messages();
        thread::sleep(Duration::from_millis(5));
        assert!(start.elapsed() < PATIENCE, "the window does not open");
    }
    pump_messages();
    assert!(dialog().is_none(), "the window does not close");
}

/// Closes what a click on the toolbar has opened.
unsafe extern "system" fn close_dialog(_: HWND, _: u32, _: usize, _: u32) {
    if window_of_class(MENU_CLASS).is_some() {
        // SAFETY: no memory is involved.
        unsafe { EndMenu() };
    }
    if let Some(dialog) = dialog() {
        // SAFETY: the window belongs to this thread.
        unsafe { SendMessageW(dialog, WM_COMMAND, IDCANCEL as usize, 0) };
    }
}

/// The open dialog of this thread.
fn dialog() -> Option<HWND> {
    window_of_class("#32770")
}

/// The class of open menus.
const MENU_CLASS: &str = "#32768";

/// A window of this thread that is not inside of another one.
fn window_of_class(class: &str) -> Option<HWND> {
    struct Search<'a>(&'a str, Option<HWND>);
    unsafe extern "system" fn find(window: HWND, search: LPARAM) -> i32 {
        // SAFETY: `search` is the variable below.
        let search = unsafe { &mut *(search as *mut Search) };
        if class_of(window) == search.0 {
            search.1 = Some(window);
        }
        1
    }
    let mut search = Search(class, None);
    // SAFETY: `search` outlives the call.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(find), &raw mut search as LPARAM) };
    search.1
}

/// An entry of the menu: its text, whether it is grey or checked, and what
/// opens from it.
#[derive(Debug, Clone)]
struct Entry {
    text: String,
    grey: bool,
    checked: bool,
    group: Vec<Entry>,
}

/// The entries of a menu, without the lines between them.
fn entries(menu: HMENU) -> Vec<Entry> {
    let mut all = Vec::new();
    // SAFETY: the menu is open, the length matches the buffer.
    unsafe {
        for index in 0..GetMenuItemCount(menu) {
            let mut text = [0u16; 200];
            GetMenuStringW(menu, index as u32, text.as_mut_ptr(), 200, MF_BYPOSITION);
            let length = text.iter().position(|&letter| letter == 0).unwrap_or(200);
            let state = GetMenuState(menu, index as u32, MF_BYPOSITION);
            let group = GetSubMenu(menu, index);
            if state & MF_SEPARATOR == 0 || !group.is_null() {
                all.push(Entry {
                    text: String::from_utf16_lossy(&text[..length]),
                    grey: state & MF_GRAYED != 0,
                    checked: group.is_null() && state & MF_CHECKED != 0,
                    group: if group.is_null() {
                        Vec::new()
                    } else {
                        entries(group)
                    },
                });
            }
        }
    }
    all
}

thread_local! {
    /// The keys to press in the menu, and what is seen there.
    static MENU: RefCell<(HWND, Vec<VIRTUAL_KEY>, Vec<Entry>)> =
        const { RefCell::new((null_mut(), Vec::new(), Vec::new())) };
}

/// Opens the menu with `open`, presses the keys in it and returns what it had.
/// Nothing if there is no menu.
fn with_menu(window: HWND, keys: &[VIRTUAL_KEY], open: impl FnOnce()) -> Vec<Entry> {
    unsafe extern "system" fn act(_: HWND, _: u32, timer: usize, _: u32) {
        const MN_GETHMENU: u32 = 0x01E1;
        let Some(popup) = window_of_class(MENU_CLASS) else {
            return;
        };
        MENU.with_borrow_mut(|(window, keys, seen)| {
            // SAFETY: the windows belong to this thread.
            unsafe {
                KillTimer(null_mut(), timer);
                *seen = entries(SendMessageW(popup, MN_GETHMENU, 0, 0) as HMENU);
                for key in keys {
                    PostMessageW(*window, WM_KEYDOWN, usize::from(*key), 0);
                }
            }
        });
    }
    MENU.set((window, keys.to_vec(), Vec::new()));
    // SAFETY: the function fits.
    let timer = unsafe { SetTimer(null_mut(), 0, 50, Some(act)) };
    // Comes back when the menu is closed.
    open();
    // SAFETY: the timer belongs to this thread.
    unsafe { KillTimer(null_mut(), timer) };
    assert!(window_of_class(MENU_CLASS).is_none(), "the menu stays open");
    MENU.take().2
}

/// Makes the window as wide as this and clicks the right end of the toolbar.
/// Returns the menu if there is one.
fn click_end(window: HWND, width: i32) -> Vec<Entry> {
    let bar = children(window)[0];
    resize(window, width, HEIGHT);
    with_menu(window, &[VK_ESCAPE], || {
        click(bar, width - 10, 18);
        // Without the menu, a dialog opens.
        let start = Instant::now();
        // SAFETY: the function fits.
        let timer = unsafe { SetTimer(null_mut(), 0, 200, Some(close_dialog)) };
        while start.elapsed() < Duration::from_millis(500) {
            pump_messages();
            thread::sleep(Duration::from_millis(5));
        }
        // SAFETY: the timer belongs to this thread.
        unsafe { KillTimer(null_mut(), timer) };
    })
}

/// The place for the number of matches is there only if it has to be.
fn check_tight_toolbar(plugin: &Plugin, parent: HWND, book: &Path, pictures: Option<&Path>) {
    /// Every button just fits into a window as wide as this.
    const TIGHT: i32 = 860;
    let (window, _) = plugin.open_and_wait(parent, book);
    let save = |kind: &str| {
        if let Some(pictures) = pictures {
            save_bmp(&pictures.join(format!("{kind}.bmp")), &picture(window));
        }
    };
    let end = || click_end(window, TIGHT);
    assert!(end().is_empty(), "the empty place takes that of buttons");
    save("tight");
    assert!(plugin.find(window, "углекислот", 1));
    wait(window);
    assert_eq!(end().len(), 14, "the number of matches has no place");
    save("tight-search");
    press(fields(window)[2], VK_ESCAPE);
    assert!(end().is_empty(), "the place stays after the search");
    plugin.close(window);
}

/// The menu has every command, and does what the buttons do.
fn check_menu(plugin: &Plugin, window: HWND, pictures: Option<&Path>) {
    let first = picture(window);
    // The keyboard asks for the menu.
    // SAFETY: the windows belong to this thread.
    let ask = || _ = unsafe { SendMessageW(window, WM_CONTEXTMENU, window as usize, -1) };
    let seen = with_menu(window, &[VK_ESCAPE], ask);
    println!(
        "menu: {:?}",
        seen.iter().map(|entry| &entry.text).collect::<Vec<_>>()
    );
    assert_eq!(seen.len(), 14, "{seen:?}");
    let groups: Vec<_> = seen.iter().map(|entry| entry.group.len()).collect();
    assert_eq!(groups, [0, 0, 0, 0, 0, 4, 5, 5, 0, 0, 0, 0, 0, 0]);
    assert!(seen[0].text.ends_with("\tCtrl+C"), "{:?}", seen[0]);
    // Nothing is selected, and there is no way back and no Lister yet.
    let grey: Vec<_> = seen.iter().map(|entry| entry.grey).collect();
    let expected = [0, 3, 4, 10].map(|index| grey[index]);
    assert_eq!(expected, [true; 4], "{seen:?}");
    assert_eq!(grey.iter().filter(|grey| **grey).count(), 4, "{seen:?}");
    let checks =
        |seen: &[Entry]| -> Vec<bool> { seen[7].group.iter().map(|entry| entry.checked).collect() };
    assert_eq!(checks(&seen), [false, true, false, false, false]);
    assert!(same(window, &first), "Esc changes something");

    // The third entry of the eighth group: two pages side by side.
    let mut pair = vec![VK_DOWN; 8];
    pair.extend([VK_RIGHT, VK_DOWN, VK_DOWN, VK_RETURN]);
    with_menu(window, &pair, ask);
    wait(window);
    assert!(!same(window, &first), "the menu does nothing");
    let seen = with_menu(window, &pair, ask);
    assert_eq!(checks(&seen), [false, true, true, false, false]);
    wait(window);
    assert!(same(window, &first), "another page than before");
    // The second one selects everything, then the first one copies.
    with_menu(window, &[VK_DOWN, VK_DOWN, VK_RETURN], ask);
    let seen = with_menu(window, &[VK_DOWN, VK_RETURN], ask);
    assert!(!seen[0].grey);
    assert!(clipboard().len() > 10_000, "copied nothing");
    click(canvas(window), 500, 300);
    assert!(same(window, &first), "still selected");

    // A narrow window has a button for it at the right end, and only that one.
    let end = |width| click_end(window, width);
    for width in [800, 640, 420, 200, 60] {
        assert_eq!(end(width).len(), 14, "no menu in a window {width} wide");
        if let Some(pictures) = pictures {
            save_bmp(
                &pictures.join(format!("more-{width}.bmp")),
                &picture(window),
            );
        }
    }
    assert!(
        end(WIDTH).is_empty(),
        "a menu, although nothing is left out"
    );
    // SAFETY: as above.
    unsafe { (plugin.command)(window, 2, 0) };
    wait(window);
    assert!(same(window, &first), "another page after the menus");
}

/// What Total Commander tells after loading the plugin, and the file where the
/// settings are then.
fn default_params() -> (DefaultParams, PathBuf) {
    let folder = env::temp_dir();
    let suggested = folder.join("lsplugin.ini");
    let name = suggested.to_str().expect("a plain path");
    let mut params = DefaultParams {
        size: size_of::<DefaultParams>() as i32,
        version: [10, 2],
        file: [0; 260],
    };
    params.file[..name.len()].copy_from_slice(name.as_bytes());
    (params, folder.join("TCRamzesDjvuViewer.ini"))
}

/// The window for the settings names a file beside the one that Total Commander
/// suggests.
fn check_settings(
    plugin: &Plugin,
    parent: HWND,
    window: HWND,
    [sample, silent]: [&Path; 2],
    pictures: Option<&Path>,
) {
    let (params, file) = default_params();
    _ = fs::remove_file(&file);
    let expected = file.to_str().expect("a plain path").to_string();
    let shows = |known: bool| {
        let expected = expected.clone();
        with_dialog(window, b'O', move |dialog| {
            let text = window_text(control(dialog, FILE_NOTE));
            assert_eq!(text.contains(&expected), known, "{text}");
        });
    };
    // Other programs do not call this function, or with something else in it.
    shows(false);
    // SAFETY: the structure is complete, and null is allowed.
    unsafe {
        (plugin.set_params)(null());
        (plugin.set_params)(&DefaultParams { size: 12, ..params });
        shows(false);
        (plugin.set_params)(&params);
    }
    shows(true);
    assert!(!file.exists(), "a file without any settings");

    for (dpi, flags, kind) in [
        (96usize, 0, "settings"),
        (96, 128 | 256, "settings-dark"),
        (120, 0, "settings-120dpi"),
        (144, 0, "settings-144dpi"),
        (192, 128 | 256, "settings-192dpi"),
        (288, 0, "settings-288dpi"),
    ] {
        // SAFETY: the window belongs to this thread.
        unsafe {
            SetPropW(window, w!("TCRamzesDjvuViewerDpi"), dpi as *mut c_void);
            SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
            (plugin.command)(window, 2, flags);
        }
        let folder = pictures.map(Path::to_path_buf);
        with_dialog(window, b'O', move |dialog| {
            for icons in (10..=40).step_by(5) {
                slide(dialog, 122, icons);
                assert!(toolbar_height(window) > icons as i32 * dpi as i32 / 96);
                if let (10, Some(folder)) = (icons, &folder) {
                    save_bmp(&folder.join(format!("{kind}-icons.bmp")), &picture(window));
                }
            }
            for tab in [3, 1, 0] {
                // SAFETY: the window belongs to this thread.
                unsafe { SendMessageW(dialog, WM_COMMAND, 100 + tab, 0) };
                // The screen of the test is too small for the largest one.
                if dpi < 288 {
                    check_places(dialog);
                }
                if let Some(folder) = &folder {
                    save_bmp(&folder.join(format!("{kind}-{tab}.bmp")), &picture(dialog));
                }
            }
        });
    }
    // SAFETY: as above.
    unsafe {
        RemovePropW(window, w!("TCRamzesDjvuViewerDpi"));
        SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
        (plugin.command)(window, 2, 0);
    }

    // The font of the table of contents.
    push(window, b'B');
    let file_with_font = pictures.map(|path| path.join("settings-contents.bmp"));
    with_dialog(window, b'O', move |dialog| {
        let toc = children_of_class(window, "TCRamzesDjvuViewerContents")[0];
        let before = scroll_range(toc);
        choose(dialog, 123, 3);
        slide(dialog, 124, 20);
        let after = scroll_range(toc);
        assert!(after > before * 3 / 2, "contents {before} -> {after} high");
        if let Some(file) = file_with_font {
            save_bmp(&file, &picture(window));
        }
    });
    push(window, b'B');

    // Every language, with enough room for its texts.
    let before = picture(window);
    for dpi in [96usize, 144, 192] {
        // SAFETY: the window belongs to this thread.
        unsafe {
            SetPropW(window, w!("TCRamzesDjvuViewerDpi"), dpi as *mut c_void);
            SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
        }
        let folder = pictures.map(Path::to_path_buf);
        with_dialog(window, b'O', move |dialog| {
            let mut names = Vec::new();
            for language in 1..=12 {
                choose(dialog, 126, language);
                names.push(window_text(control(dialog, 226)));
                for tab in [3, 1, 0] {
                    // SAFETY: the window belongs to this thread.
                    unsafe { SendMessageW(dialog, WM_COMMAND, 100 + tab, 0) };
                    check_places(dialog);
                    if let Some(folder) = &folder {
                        let file = format!("language-{language}-{dpi}dpi-{tab}.bmp");
                        save_bmp(&folder.join(file), &picture(dialog));
                    }
                }
            }
            names.sort();
            names.dedup();
            // Spanish and Portuguese have the same word.
            assert_eq!(names.len(), 11, "{names:?}");
        });
    }
    // SAFETY: as above.
    unsafe {
        RemovePropW(window, w!("TCRamzesDjvuViewerDpi"));
        SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
    }
    wait(window);
    assert!(picture(window) == before, "the language stays");

    // What the user moves is seen at once, and is gone after "Cancel".
    let (before, height) = (picture(window), toolbar_height(window));
    let is_backdrop = move |pixels: &[u8], level: u8| {
        let corner = (WIDTH * (HEIGHT - toolbar_height(window) - 3) + WIDTH - 30) as usize * 4;
        pixels[corner..corner + 3] == [level; 3]
    };
    with_dialog(window, b'O', move |dialog| {
        slide(dialog, 122, 32);
        assert_eq!(toolbar_height(window), 64, "the buttons do not grow");
        slide(dialog, 121, 0);
        assert!(is_backdrop(&picture(window), 255), "not white");
        slide(dialog, 121, 255);
        assert!(is_backdrop(&picture(window), 0), "not black");
    });
    assert_eq!(toolbar_height(window), height);
    wait(window);
    assert!(
        picture(window) == before,
        "something stays after \"Cancel\""
    );
    assert!(!file.exists(), "a file after \"Cancel\"");

    // Everything different, for the next window.
    with_dialog(window, b'O', move |dialog| {
        for (list, choice) in [
            (110, 3),
            (111, 1),
            (112, 1),
            (113, 3),
            (114, 1),
            (123, 1),
            (126, 2),
        ] {
            choose(dialog, list, choice);
        }
        for (slider, position) in [(120, 90), (121, 100), (122, 24), (124, 14)] {
            slide(dialog, slider, position);
        }
        // The name beside the box switches it, too.
        // SAFETY: the window belongs to this thread.
        unsafe {
            SendMessageW(dialog, WM_COMMAND, 225, 0);
            SendMessageW(dialog, WM_COMMAND, IDOK as usize, 0);
        }
    });
    let text = fs::read_to_string(&file).expect("no file with the settings");
    for line in [
        "[Defaults]",
        "Zoom=page",
        "Pages=single",
        "SideBySide=2",
        "Panel=contents or thumbnails",
        "Window=maximized",
        "[Appearance]",
        "Language=de",
        "Thumbnails=90",
        "Background=155",
        "Icons=24",
        "ContentsFontSize=14",
        "Subpixel=1",
    ] {
        assert!(text.lines().any(|own| own == line), "no {line}: {text}");
    }
    assert!(!text.contains("ContentsFont=auto"), "{text}");
    wait(window);
    assert_eq!(toolbar_height(window), 50);
    let colours = |window: HWND| {
        let pixels = picture(window);
        let (pixels, _) = pixels.as_chunks::<4>();
        let is_coloured = |pixel: &&[u8; 4]| pixel[0].abs_diff(pixel[2]) > 40;
        pixels.iter().filter(is_coloured).count()
    };
    assert!(colours(window) > 1000, "no coloured edges");
    let (other, text) = plugin.open_and_wait(parent, sample);
    if let Some(folder) = pictures {
        save_bmp(&folder.join("settings-used.bmp"), &picture(other));
    }
    assert_eq!(toolbar_height(other), 50);
    let side = children_of_class(other, "TCRamzesDjvuViewerContents")[0];
    // SAFETY: no memory is involved.
    let is_open = |side| unsafe { GetWindowLongPtrW(side, GWL_STYLE) } as u32 & WS_VISIBLE != 0;
    assert!(is_open(side), "no contents: {text}");
    // Two pages at a time.
    let start = position(&text).0;
    press(other, VK_NEXT);
    assert_eq!(
        position(&wait(other)).0,
        start + 2,
        "not two pages, or a ribbon"
    );
    plugin.close(other);
    // A document without a table of contents.
    let (other, text) = plugin.open_and_wait(parent, silent);
    let side = children_of_class(other, "TCRamzesDjvuViewerSide")[0];
    assert!(
        is_open(side),
        "no thumbnails instead of the contents: {text}"
    );
    plugin.close(other);

    // Back to what is usual, page by page.
    with_dialog(window, b'O', move |dialog| {
        for tab in [0, 1] {
            // SAFETY: the window belongs to this thread.
            unsafe {
                SendMessageW(dialog, WM_COMMAND, 100 + tab, 0);
                SendMessageW(dialog, WM_COMMAND, 102, 0);
            }
        }
        // SAFETY: as above.
        unsafe { SendMessageW(dialog, WM_COMMAND, IDOK as usize, 0) };
    });
    let text = fs::read_to_string(&file).expect("no file with the settings");
    for line in [
        "Zoom=auto",
        "SideBySide=1",
        "Language=auto",
        "Background=auto",
        "Icons=16",
        "Subpixel=0",
    ] {
        assert!(text.lines().any(|own| own == line), "no {line}: {text}");
    }
    wait(window);
    assert!(picture(window) == before, "not as before");
    fs::remove_file(&file).expect("the file is in use");
}

/// The text about the file in the window with the settings.
const FILE_NOTE: i32 = 402;

fn control(dialog: HWND, id: i32) -> HWND {
    // SAFETY: a wrong number gives null.
    let control = unsafe { GetDlgItem(dialog, id) };
    assert!(!control.is_null(), "no control {id}");
    control
}

/// Moves a slider like the user.
fn slide(dialog: HWND, id: i32, position: isize) {
    /// TBM_SETPOS
    const SET: u32 = WM_USER + 5;
    let slider = control(dialog, id);
    // SAFETY: the windows belong to this thread.
    unsafe {
        SendMessageW(slider, SET, 1, position);
        SendMessageW(dialog, WM_HSCROLL, 0, slider as LPARAM);
    }
    pump_messages();
}

/// The height of what the window scrolls over.
fn scroll_range(window: HWND) -> i32 {
    // SAFETY: the structure is as large as it says.
    unsafe {
        let mut info: SCROLLINFO = zeroed();
        info.cbSize = size_of::<SCROLLINFO>() as u32;
        info.fMask = SIF_ALL;
        GetScrollInfo(window, SB_VERT, &mut info);
        info.nMax
    }
}

/// Chooses an entry of a list like the user.
fn choose(dialog: HWND, id: i32, entry: usize) {
    let list = control(dialog, id);
    // SAFETY: as above.
    unsafe {
        let chosen = SendMessageW(list, CB_SETCURSEL, entry, 0);
        assert_eq!(chosen as usize, entry, "list {id} has no such entry");
        SendMessageW(dialog, WM_COMMAND, id as usize | 1 << 16, list as LPARAM);
    }
}

/// The controls that are seen are inside of the window and do not cover each
/// other.
fn check_places(dialog: HWND) {
    let mut all = Vec::new();
    for child in children(dialog) {
        let mut area = RECT::default();
        // SAFETY: the rectangle is writable.
        unsafe {
            GetWindowRect(child, &mut area);
            MapWindowPoints(null_mut(), dialog, (&raw mut area).cast(), 2);
        }
        if is_shown(child, dialog) && area.right > area.left {
            all.push((window_text(child), area));
        }
    }
    let window = gdi_area(dialog);
    assert!(all.len() > 12, "only {} controls", all.len());
    for (index, (name, area)) in all.iter().enumerate() {
        let inside = area.left >= 0 && area.top >= 0;
        let inside = inside && area.right <= window.right && area.bottom <= window.bottom;
        assert!(
            inside,
            "{name} is outside, {} of {}",
            area.bottom, window.bottom
        );
        for (other, place) in &all[..index] {
            let apart = area.left >= place.right
                || place.left >= area.right
                || area.top >= place.bottom
                || place.top >= area.bottom;
            assert!(apart, "{name} covers {other}");
        }
    }
}

/// The window that tells about the document, on several screens.
fn check_facts(plugin: &Plugin, window: HWND, pictures: Option<&Path>) {
    // Total Commander uses OLE in this thread, and then the control for the text
    // leaves an object on the clipboard that outlives the dialog.
    // SAFETY: called once, with the counterpart below.
    unsafe { OleInitialize(null()) };
    for (dpi, flags, kind) in [
        (96usize, 0, "facts"),
        (96, 128 | 256, "facts-dark"),
        (144, 0, "facts-144dpi"),
        (192, 0, "facts-192dpi"),
    ] {
        // SAFETY: the window belongs to this thread.
        unsafe {
            SetPropW(window, w!("TCRamzesDjvuViewerDpi"), dpi as *mut c_void);
            SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
            (plugin.command)(window, 2, flags);
        }
        let picture_file = pictures.map(|path| path.join(format!("{kind}.bmp")));
        let about_file = pictures.map(|path| path.join(format!("about-{kind}.bmp")));
        with_dialog(window, b'A', move |dialog| {
            if let Some(file) = about_file {
                save_bmp(&file, &picture(dialog));
            }
            // SAFETY: the window belongs to this thread.
            unsafe { SendMessageW(dialog, WM_COMMAND, 100, 0) };
            let copied = clipboard();
            for part in [
                "TC Ramzes Djvu Viewer ",
                "aka Ramzes",
                "\thttps://ramzes.blog/",
                "\thttps://github.com/",
                "djvu-rs",
                "AS IS",
            ] {
                assert!(copied.contains(part), "no {part}: {copied}");
            }
            assert!(!copied.contains("\n:"), "{copied}");
        });
        with_dialog(window, b'I', move |dialog| {
            let area = gdi_area(dialog);
            assert!(area.right > 300 && area.bottom > 200, "a tiny window");
            if let Some(file) = picture_file {
                save_bmp(&file, &picture(dialog));
            }
            let text = window_text(children(dialog)[0]);
            assert!(text.contains("12") && text.contains("JB2"), "{text}");
            // The button that copies everything.
            // SAFETY: the window belongs to this thread.
            unsafe { SendMessageW(dialog, WM_COMMAND, 100, 0) };
            let copied = clipboard();
            assert!(copied.contains("171\u{a0}958"), "{copied}");
            assert!(copied.contains(":\tJB2, "), "{copied}");
            // SAFETY: the messages take numbers.
            unsafe {
                SendMessageW(children(dialog)[0], EM_SETSEL, 0, -1);
                SendMessageW(children(dialog)[0], WM_COPY, 0, 0);
            }
            assert!(clipboard().contains("\tJB2, "), "{}", clipboard());
            // SAFETY: as above.
            unsafe { MoveWindow(dialog, 0, 0, 300, 250, 1) };
        });
    }
    // SAFETY: as above.
    unsafe {
        SetPropW(window, w!("TCRamzesDjvuViewerDpi"), 96usize as *mut c_void);
        SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0);
        (plugin.command)(window, 2, 0);
        OleUninitialize();
    }
    wait(window);
}

fn gdi_area(window: HWND) -> RECT {
    let mut area = RECT::default();
    // SAFETY: `area` is writable.
    unsafe { GetClientRect(window, &mut area) };
    area
}

/// Stands in for Lister: Alt+Enter takes its border away and gives it the whole
/// screen, or the other way round.
unsafe extern "system" fn lister(
    window: HWND,
    message: u32,
    wparam: usize,
    lparam: LPARAM,
) -> isize {
    // SAFETY: the window belongs to this thread.
    unsafe {
        if message == WM_CLOSE {
            CLOSED.set(CLOSED.get() + 1);
            return 0;
        }
        if message == WM_SYSCOMMAND && wparam == SC_MAXIMIZE as usize {
            MAXIMIZED.set(MAXIMIZED.get() + 1);
            return 0;
        }
        if message == WM_SYSKEYDOWN && wparam == VK_RETURN as usize && lparam & 1 << 29 != 0 {
            let style = GetWindowLongPtrW(window, GWL_STYLE);
            SetWindowLongPtrW(window, GWL_STYLE, (style as u32 ^ WS_CAPTION) as _);
            // As in the 64-bit Total Commander under Wine, a part is above the
            // screen.
            let (top, height) = match style as u32 & WS_CAPTION {
                WS_CAPTION => (-ABOVE, HEIGHT + ABOVE),
                _ => (100, HEIGHT),
            };
            let flags = SWP_FRAMECHANGED | SWP_NOZORDER;
            SetWindowPos(window, null_mut(), 0, top, WIDTH, height, flags);
            let mut area = gdi_area(window);
            for child in children_of_class(window, "TCRamzesDjvuViewer") {
                (area.right, area.bottom) = (WIDTH, height);
                MoveWindow(child, 0, 0, area.right, area.bottom, 1);
            }
            return 0;
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

thread_local! {
    /// How often `lister` has been told to maximize its window.
    static MAXIMIZED: Cell<u32> = const { Cell::new(0) };
    /// The same for closing it.
    static CLOSED: Cell<u32> = const { Cell::new(0) };
}

/// Whether the plugin keeps the window of Lister out of sight.
fn is_hidden(lister: HWND) -> bool {
    // SAFETY: the name is a constant.
    unsafe { !GetPropW(lister, w!("TCRamzesDjvuViewerCloaked")).is_null() }
}

/// How long it takes until the window of Lister can be seen.
fn until_seen(lister: HWND) -> Duration {
    let start = Instant::now();
    while is_hidden(lister) && start.elapsed() < PATIENCE {
        pump_messages();
        thread::sleep(Duration::from_millis(1));
    }
    start.elapsed()
}

/// The letter of Esc, which is all that Lister leaves to the plugin.
fn escape(window: HWND) {
    let mut keys = [0u8; 256];
    keys[VK_ESCAPE as usize] = 0x80;
    // SAFETY: the array has the size that Windows expects, the window belongs to
    // this thread.
    unsafe {
        SetKeyboardState(keys.as_ptr());
        SendMessageW(window, WM_CHAR, 27, 0);
        keys[VK_ESCAPE as usize] = 0;
        SetKeyboardState(keys.as_ptr());
    }
    pump_messages();
}

/// The window of Lister starts maximized or on the full screen, if the user wants
/// that, but the next file does not change it again.
fn check_opening(plugin: &Plugin, sample: &Path) {
    let (params, settings) = default_params();
    // SAFETY: the structure is complete.
    unsafe { (plugin.set_params)(&params) };
    for (kind, maximized, full) in [
        ("normal", 0, false),
        ("maximized", 1, false),
        ("full screen", 0, true),
    ] {
        fs::write(&settings, format!("Window={kind}\n")).expect("cannot write the settings");
        let parent = new_lister(0);
        let is_full = || {
            // SAFETY: no memory is involved.
            let style = unsafe { GetWindowLongPtrW(parent, GWL_STYLE) } as u32;
            style & WS_CAPTION != WS_CAPTION
        };
        CLOSED.set(0);
        MAXIMIZED.set(0);
        for number in 0..2 {
            let window = plugin.open(parent, sample);
            wait(window);
            if number == 0 {
                // Not before Lister shows its window.
                assert_eq!((MAXIMIZED.get(), is_full()), (0, false), "{kind} too early");
                assert_eq!(
                    is_hidden(parent),
                    kind != "normal",
                    "{kind} before the start"
                );
                // SAFETY: the window belongs to this thread.
                unsafe { ShowWindow(parent, SW_SHOW) };
                let time = until_seen(parent);
                println!("{kind}: seen after {} ms", time.as_millis());
                assert!(time < Duration::from_millis(900), "{kind} is not seen");
            }
            thread::sleep(Duration::from_millis(50));
            wait(window);
            assert_eq!(
                (MAXIMIZED.get(), is_full()),
                (maximized, full),
                "{kind} {number}"
            );
            // Also in the next file Esc closes a window that has started like that.
            if number == 1 {
                escape(window);
                assert_eq!(CLOSED.get(), u32::from(full), "Esc after {kind}");
                // This Lister does not close, so it has to be seen again.
                assert_eq!(is_hidden(parent), full, "Esc after {kind}");
                assert!(until_seen(parent) < Duration::from_secs(3), "gone for good");
                // But not if the user has asked for the full screen.
                for _ in 0..if full { 2 } else { 1 } {
                    press(window, VK_F11);
                    wait(window);
                    pump_messages();
                }
                assert!(is_full(), "no full screen");
                escape(window);
                assert_eq!(CLOSED.get(), u32::from(full), "Esc closes too much");
                press(window, VK_F11);
                pump_messages();
            }
            plugin.close(window);
        }
        // SAFETY: as above.
        unsafe { DestroyWindow(parent) };
    }
    // The window that follows the cursor of Total Commander stays as it is.
    let parent = new_lister(0);
    MAXIMIZED.set(0);
    fs::write(&settings, "Window=maximized\n").expect("cannot write the settings");
    let window = plugin.open(parent, sample);
    // SAFETY: the window belongs to this thread.
    unsafe { ShowWindow(parent, SW_SHOWNOACTIVATE) };
    let time = until_seen(parent);
    println!("quick view: seen after {} ms", time.as_millis());
    assert!(
        time < Duration::from_millis(400),
        "the quick view comes late"
    );
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1200) {
        pump_messages();
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(MAXIMIZED.get(), 0, "the quick view is maximized");
    plugin.close(window);
    // SAFETY: as above.
    unsafe { DestroyWindow(parent) };
    // Closed before it has been seen.
    let parent = new_lister(0);
    let window = plugin.open(parent, sample);
    assert!(is_hidden(parent));
    plugin.close(window);
    assert!(!is_hidden(parent), "an empty Lister stays out of sight");
    // SAFETY: as above.
    unsafe { DestroyWindow(parent) };
    fs::remove_file(&settings).expect("the file is in use");
    println!("windows at start");
}

/// How much of the window `lister` puts above the screen.
const ABOVE: i32 = 19;

/// Creates a window that stands in for that of Lister.
fn new_lister(style: u32) -> HWND {
    // SAFETY: the structure is complete, the strings are constants.
    unsafe {
        // Fails if the class exists.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(lister),
            lpszClassName: w!("TLister"),
            ..zeroed()
        });
        let window = CreateWindowExW(
            0,
            w!("TLister"),
            null(),
            WS_POPUP | WS_CAPTION | style,
            0,
            100,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!window.is_null(), "no window for Lister");
        window
    }
}

/// The full screen of Lister, with a toolbar that comes and goes.
fn check_full_screen(plugin: &Plugin, book: &Path, pictures: Option<&Path>) {
    let parent = new_lister(WS_VISIBLE);
    let settle = |window, (x, y): (i32, i32)| {
        // SAFETY: no memory is involved.
        unsafe { SetCursorPos(x, y) };
        let start = Instant::now();
        // The plugin looks for the mouse every 100 ms.
        while start.elapsed() < Duration::from_millis(400) {
            pump_messages();
            thread::sleep(Duration::from_millis(5));
        }
        wait(window)
    };
    let (window, _) = plugin.open_and_wait(parent, book);
    let bar = children(window)[0];
    let top_of = |child: HWND| {
        let mut corner = POINT { x: 0, y: 0 };
        // SAFETY: `corner` is writable.
        unsafe { MapWindowPoints(child, window, &mut corner, 1) };
        corner.y
    };
    settle(window, (500, 400));
    assert!(is_shown(bar, window));
    assert_eq!(top_of(canvas(window)), toolbar_height(window));

    for key in [VK_F11, VK_RETURN, VK_MBUTTON] {
        // SAFETY: the windows belong to this thread.
        let toggle = || unsafe {
            match key {
                VK_F11 => press(window, key),
                VK_RETURN => _ = SendMessageW(window, WM_SYSKEYDOWN, key.into(), 1 << 29),
                _ => _ = SendMessageW(canvas(window), WM_MBUTTONUP, 0, 400 << 16 | 500),
            }
        };
        toggle();
        let text = settle(window, (500, 400));
        assert!(!is_shown(bar, window), "the toolbar covers the full screen");
        assert_eq!(top_of(canvas(window)), ABOVE);
        // The mouse at the upper edge brings the toolbar, over the pages.
        assert_eq!(settle(window, (500, 0)), text);
        assert!(is_shown(bar, window), "the toolbar does not come");
        assert_eq!((top_of(bar), top_of(canvas(window))), (ABOVE, ABOVE));
        if let Some(pictures) = pictures {
            save_bmp(&pictures.join("full-screen.bmp"), &picture(window));
        }
        settle(window, (500, 20));
        assert!(is_shown(bar, window), "the toolbar goes under the mouse");
        settle(window, (500, 400));
        assert!(!is_shown(bar, window), "the toolbar stays");
        // And so does the keyboard.
        press_ctrl(window, b'G' as u16);
        settle(window, (500, 400));
        assert!(is_shown(bar, window), "no place for the page number");
        press(fields(window)[0], VK_ESCAPE);
        settle(window, (500, 400));
        assert!(!is_shown(bar, window), "the toolbar stays after Esc");
        toggle();
        settle(window, (500, 400));
        assert!(is_shown(bar, window), "no toolbar in the usual window");
        assert_eq!(top_of(bar), 0);
        assert_eq!(top_of(canvas(window)), toolbar_height(window));
    }
    // Closed on the full screen, and opened there.
    press(window, VK_F11);
    settle(window, (500, 400));
    plugin.close(window);
    let (window, _) = plugin.open_and_wait(parent, book);
    settle(window, (500, 400));
    assert!(
        !is_shown(children(window)[0], window),
        "the next file has a toolbar"
    );
    plugin.close(window);
    // SAFETY: as above.
    unsafe { DestroyWindow(parent) };
    println!("full screen");
}

/// Text that is selected and copied, links, the way back, turned pages and
/// printing.
fn check_reading(plugin: &Plugin, parent: HWND, samples: &[PathBuf], pictures: Option<&Path>) {
    const COPY: i32 = 1;
    const SELECT_ALL: i32 = 3;
    let sample = |start: &str| {
        samples
            .iter()
            .find(|path| file_name(path).starts_with(start))
    };
    let (Some(book), Some(silent)) = (sample("cyrillic"), sample("boy_jb2.")) else {
        println!("reading not checked, the documents are others");
        return;
    };
    let save = |kind: &str, pixels: &[u8]| {
        if let Some(pictures) = pictures {
            save_bmp(&pictures.join(format!("{kind}.bmp")), pixels);
        }
    };
    check_tight_toolbar(plugin, parent, book, pictures);
    let (window, _) = plugin.open_and_wait(parent, book);
    let pages = canvas(window);
    let page = || position(&wait(window)).0;
    // SAFETY: the window belongs to this thread.
    let command = |command| unsafe { (plugin.command)(window, command, 0) };
    let alt = |key: VIRTUAL_KEY| {
        // SAFETY: as above.
        unsafe { SendMessageW(window, WM_SYSKEYDOWN, key as usize, 1 << 29) };
        wait(window);
    };
    let first = picture(window);
    let cursor_at = |x: i32, y: i32| {
        let mut point = POINT { x, y };
        // SAFETY: `point` is writable, the window belongs to this thread.
        unsafe {
            ClientToScreen(pages, &mut point);
            SetCursorPos(point.x, point.y);
            SendMessageW(pages, WM_SETCURSOR, pages as usize, HTCLIENT as isize);
            let cursor = GetCursor();
            let kinds = [IDC_ARROW, IDC_HAND, IDC_IBEAM].into_iter();
            let mut kinds = kinds.zip(["arrow", "hand", "text"]);
            let kind = kinds.find(|(kind, _)| LoadCursorW(null_mut(), *kind) == cursor);
            kind.map_or("", |(_, name)| name)
        }
    };

    check_facts(plugin, window, pictures);
    check_settings(plugin, parent, window, [book, silent], pictures);
    check_menu(plugin, window, pictures);
    assert!(same(window, &first), "another page after the dialog");

    // The lower half of the first page leads to page 5.
    assert_eq!(
        (cursor_at(500, 300), cursor_at(500, 600)),
        ("arrow", "hand")
    );
    // SAFETY: as above.
    unsafe { SendMessageW(pages, WM_MOUSEMOVE, 0, 600 << 16 | 500) };
    save("link", &picture(window));
    assert!(!same(window, &first), "a link looks like nothing");
    // SAFETY: as above.
    unsafe { SendMessageW(pages, WM_MOUSELEAVE, 0, 0) };
    assert!(same(window, &first), "a link stays marked");
    // Moving the page is not a click.
    drag(pages, (500, 600), (500, 580));
    assert_eq!(page(), 1);
    drag(pages, (500, 580), (500, 600));
    wait(window);
    assert!(same(window, &first), "another place after moving back");
    click(pages, 500, 600);
    assert_eq!(page(), 5, "the link leads elsewhere");
    let fifth = picture(window);
    click(pages, 500, 300);
    assert_eq!(page(), 5, "there is no link");

    // Back and forward.
    alt(VK_LEFT);
    assert!(same(window, &first), "the way back leads elsewhere");
    alt(VK_LEFT);
    assert!(same(window, &first), "there is nothing before");
    alt(VK_RIGHT);
    assert!(same(window, &fifth), "the way forward leads elsewhere");
    press(window, VK_END);
    wait(window);
    alt(VK_LEFT);
    assert!(same(window, &fifth), "a key is not remembered");

    // Pages lie on their sides and upside down, and stand again.
    for turn in 1..=4 {
        push(window, b'K');
        assert_eq!(page(), 5, "turned to another page");
        save(&format!("turned-{turn}"), &picture(window));
        assert_eq!(same(window, &fifth), turn == 4, "turn {turn}");
    }
    push(window, b'J');
    push(window, b'T');
    wait(window);
    save("turned-left", &picture(window));
    push(window, b'T');
    push(window, b'K');
    wait(window);
    assert!(same(window, &fifth), "another page after both turns");

    // Text.
    assert_eq!(command(COPY), 1, "copied nothing");
    for _ in 0..2 {
        press_ctrl(window, VK_PRIOR);
    }
    assert_eq!(page(), 3);
    let third = picture(window);
    push(window, b'S');
    assert_eq!(cursor_at(500, 300), "text");
    drag(pages, (0, 0), (999, 300));
    let selected = picture(window);
    save("selected", &selected);
    assert!(!same(window, &third), "the selection is not seen");
    press_ctrl(window, b'C' as u16);
    let text = clipboard();
    assert!(text.starts_with("Углекислота.\r\nПростое "), "{text}");
    // From the end to the start, and with the page on its side: the upper left
    // corner is on the right then.
    drag(pages, (999, 300), (0, 0));
    assert!(same(window, &selected), "it matters where it starts");
    push(window, b'K');
    wait(window);
    save("selected-turned", &picture(window));
    drag(pages, (999, 0), (900, 640));
    assert_eq!(command(COPY), 0);
    assert!(clipboard().starts_with("Углекислота."), "{}", clipboard());
    push(window, b'J');
    // Below the window it goes on by itself.
    drag(pages, (500, 100), (500, 200));
    // SAFETY: as above.
    unsafe {
        SendMessageW(pages, WM_LBUTTONDOWN, 1, 200 << 16 | 500);
        SendMessageW(pages, WM_MOUSEMOVE, 1, 900 << 16 | 500);
    }
    let start = Instant::now();
    while position(&window_text(window)).0 < 5 {
        pump_messages();
        thread::sleep(Duration::from_millis(5));
        assert!(start.elapsed() < PATIENCE, "the selection does not scroll");
    }
    // SAFETY: as above.
    unsafe { SendMessageW(pages, WM_LBUTTONUP, 0, 900 << 16 | 500) };
    assert_eq!(command(COPY), 0);
    assert!(clipboard().len() > text.len());
    // A click takes it back.
    click(pages, 500, 300);
    assert_eq!(command(COPY), 1, "still selected");
    assert_eq!(command(SELECT_ALL), 0);
    let started = Instant::now();
    assert_eq!(command(COPY), 0);
    let all = clipboard();
    println!(
        "copied {} bytes, {} ms",
        all.len(),
        started.elapsed().as_millis()
    );
    assert!(all.contains(text.trim()) && all.len() > 10_000);

    // On paper, with margins of 10 mm at 96 dpi.
    let margins = RECT {
        left: 100,
        top: 100,
        right: 100,
        bottom: 100,
    };
    for (turns, kind) in ["printed", "printed-turned"].into_iter().enumerate() {
        // SAFETY: the bitmap is large enough, everything else is cut off.
        let paper = draw(|dc| unsafe {
            PatBlt(dc, 0, 0, WIDTH, HEIGHT, WHITENESS);
            assert_eq!((plugin.print)(window, dc, &margins), 0);
        });
        save(kind, &paper);
        let (pixels, _) = paper.as_chunks::<4>();
        let rows = pixels.chunks(WIDTH as usize);
        let left = rows.clone().flat_map(|row| &row[..37]);
        assert!(left.clone().all(|pixel| pixel[1] == 255), "no margin");
        let dark = pixels.iter().filter(|pixel| pixel[1] < 100).count();
        assert!(dark > 2000, "an empty page, turned {turns} times");
        push(window, b'K');
        wait(window);
    }
    plugin.close(window);

    // Without text there is nothing to select.
    let (window, _) = plugin.open_and_wait(parent, silent);
    // SAFETY: the window belongs to this thread.
    let command = |command| unsafe { (plugin.command)(window, command, 0) };
    push(window, b'S');
    drag(canvas(window), (300, 100), (600, 300));
    assert_eq!((command(COPY), command(SELECT_ALL)), (1, 1));
    plugin.close(window);
    println!("facts, text, links, the way back, turns and printing");
}

fn file_name(path: &Path) -> Cow<'_, str> {
    path.file_name().expect("a file").to_string_lossy()
}

/// Moves the window to screens with other scales. The self test build reads the
/// scale from a property of the window.
fn check_scales(window: HWND, name: &str, pictures: Option<&Path>) {
    let canvas = canvas(window);
    let set =
        |dpi: usize| unsafe { SetPropW(window, w!("TCRamzesDjvuViewerDpi"), dpi as *mut c_void) };
    let announce = || unsafe { SendMessageW(window, WM_DPICHANGED_AFTERPARENT, 0, 0) };

    // Through the fitted width, so that the middle of a wide page is shown.
    push(window, b'M');
    push(window, b'H');
    press(window, VK_HOME);
    wait(window);
    let (usual, usual_height) = (picture(window), toolbar_height(window));
    for dpi in [120, 144, 192, 288] {
        set(dpi);
        // Lister does not pass the message on in every mode of Windows. Then
        // the new size of the window has to be enough.
        match dpi {
            144 => resize(window, WIDTH, HEIGHT - 1),
            // Or the next time that the window is drawn.
            // SAFETY: the window belongs to this thread.
            192 => _ = unsafe { SendMessageW(canvas, WM_PAINT, 0, 0) },
            _ => _ = announce(),
        }
        let text = wait(window);
        let (page, _, percent) = position(&text);
        assert_eq!((page, percent), (1, 100), "at {dpi} dpi: {text}");
        let expected = usual_height * dpi as i32 / 96;
        assert!(
            (toolbar_height(window) - expected).abs() <= 2,
            "toolbar of {} pixels at {dpi} dpi, not {expected}",
            toolbar_height(window)
        );
        let shown = picture(window);
        assert!(has_page(window, &shown), "no page at {dpi} dpi");
        press(window, VK_HOME);
        assert!(same(window, &shown), "not at the top at {dpi} dpi");
        if let Some(pictures) = pictures {
            save_bmp(&pictures.join(format!("{name}-{dpi}dpi.bmp")), &shown);
        }
        resize(window, WIDTH, HEIGHT);
    }

    // The largest screens: what is visible does not fit in the usual memory
    // limit of the 32-bit plugin.
    push(window, b'M');
    resize(window, 7680, 4320);
    let started = Instant::now();
    let text = wait(window);
    println!("  8K: {text}, {} ms", started.elapsed().as_millis());
    assert!(!text.contains("error"), "{text}");

    resize(window, WIDTH, HEIGHT);
    set(96);
    announce();
    push(window, b'H');
    press(window, VK_HOME);
    wait(window);
    assert!(same(window, &usual), "another picture after the return");
}

/// Whether there is a page with something on it below the toolbar.
fn has_page(window: HWND, pixels: &[u8]) -> bool {
    has_page_between(window, pixels, 0..WIDTH)
}

/// The same for a part of the width: many pixels of another colour than the
/// background, and not all the same.
fn has_page_between(window: HWND, pixels: &[u8], columns: Range<i32>) -> bool {
    let (pixels, _) = pixels.as_chunks::<4>();
    // The bottom row comes first.
    let canvas = &pixels[..(WIDTH * (HEIGHT - toolbar_height(window))) as usize];
    let columns = columns.start as usize..columns.end as usize;
    // SAFETY: no memory is involved.
    let backdrop = unsafe { GetSysColor(COLOR_APPWORKSPACE) };
    let rows = canvas.chunks(WIDTH as usize);
    let mut levels = [0; 256];
    for &[blue, green, red, _] in rows.flat_map(|row| &row[columns.clone()]) {
        if u32::from_le_bytes([red, green, blue, 0]) != backdrop {
            levels[green as usize] += 1;
        }
    }
    let page: usize = levels.iter().sum();
    let most = levels.into_iter().max().unwrap_or(0);
    page > 1000 && page - most > 50
}

fn toolbar_height(window: HWND) -> i32 {
    // SAFETY: `area` is writable.
    unsafe {
        let mut area: RECT = zeroed();
        GetClientRect(children(window)[0], &mut area);
        area.bottom
    }
}

fn save_bmp(path: &Path, pixels: &[u8]) {
    save_bmp_of(path, (WIDTH, HEIGHT), pixels);
}

fn save_bmp_of(path: &Path, (width, height): (i32, i32), pixels: &[u8]) {
    let mut file = Vec::with_capacity(54 + pixels.len());
    file.extend(b"BM");
    for value in [
        54 + pixels.len() as u32,
        0,
        54,
        40,
        width as u32,
        height as u32,
    ] {
        file.extend(value.to_le_bytes());
    }
    file.extend([1, 0, 32, 0]);
    file.extend([0; 24]);
    file.extend(pixels);
    fs::write(path, file).expect("cannot save the picture");
}

/// The plugin must not make other windows draw themselves again: that is seen
/// as a flicker of the whole screen.
fn check_other_windows(plugin: &Plugin, parent: HWND, sample: &Path) {
    // SAFETY: a plain visible window of a system class, far from the others.
    let bystander = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP | WS_VISIBLE,
            WIDTH,
            HEIGHT,
            50,
            50,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!bystander.is_null(), "no other window");
    pump_messages();
    // SAFETY: the window belongs to this thread.
    let clean = |when: &str| unsafe {
        assert_eq!(GetUpdateRect(bystander, null_mut(), 0), 0, "{when}");
    };
    unsafe {
        // The check itself has to work.
        InvalidateRect(bystander, null(), 0);
        assert_ne!(GetUpdateRect(bystander, null_mut(), 0), 0);
        ValidateRect(bystander, null());
    }
    let window = plugin.open(parent, sample);
    clean("opening redraws other windows");
    while window_text(window).ends_with('…') {
        // Only the messages of the plugin, the other window keeps its marks.
        for window in children(window).into_iter().chain([window]) {
            // SAFETY: ordinary message loop.
            unsafe {
                let mut message: MSG = zeroed();
                while PeekMessageW(&mut message, window, 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
            }
        }
        thread::sleep(Duration::from_millis(1));
    }
    clean("showing a page redraws other windows");
    // SAFETY: as above.
    unsafe {
        MoveWindow(window, 0, 0, WIDTH / 2, HEIGHT / 2, 1);
        (plugin.command)(window, 2, 128 | 256);
    }
    press(window, VK_NEXT);
    press(window, VK_ADD);
    clean("scrolling and zooming redraws other windows");
    plugin.close(window);
    clean("closing redraws other windows");
    // SAFETY: as above.
    unsafe { DestroyWindow(bystander) };
    println!("other windows left alone");
}

/// Two pages that take longer than the patience of the plugin, which is one
/// second in the self test build, must not hold up the others.
fn check_slow_pages(plugin: &Plugin, parent: HWND, book: &Path, pictures: Option<&Path>) {
    const DELAY: Duration = Duration::from_secs(8);
    let until = |window, done: fn(&str) -> bool| {
        let started = Instant::now();
        while !done(&window_text(window)) {
            assert!(started.elapsed() < DELAY / 2, "{}", window_text(window));
            pump_messages();
            thread::sleep(Duration::from_millis(5));
        }
    };
    (plugin.delay)(2, DELAY.as_millis() as u32);
    let window = plugin.open(parent, book);
    until(window, |text| text.ends_with("slow…"));
    if position(&window_text(window)).1 < 5 {
        println!("slow pages not checked, the documents are too short");
        (plugin.delay)(0, 0);
        return plugin.close(window);
    }
    let shown = picture(window);
    assert!(has_page(window, &shown), "no message on the page");
    if let Some(pictures) = pictures {
        save_bmp(&pictures.join("slow.bmp"), &shown);
    }
    for page in ["3/", "4/", "5/"] {
        press_ctrl(window, VK_NEXT);
        if page == "3/" {
            press_ctrl(window, VK_NEXT);
        }
        until(window, |text| !text.ends_with('…'));
        let text = window_text(window);
        assert!(text.contains(&format!(" - {page}")), "{text}");
        assert!(has_page(window, &picture(window)));
    }
    press(window, VK_HOME);
    let text = wait(window);
    assert_eq!(position(&text).0, 1);
    assert!(!text.contains("slow"), "{text}");
    // Close while they are stuck again.
    push(window, b'M');
    push(window, b'T');
    pump_messages();
    plugin.close(window);
    (plugin.delay)(0, 0);
    println!("slow pages do not hold up the others");
}

/// The first pages as small pictures for the list of files.
fn check_previews(plugin: &Plugin, samples: &[PathBuf], scratch: &Path, pictures: Option<&Path>) {
    let objects = gdi_objects();
    for sample in samples {
        let data = fs::read(sample).expect("cannot read the sample");
        let start = &data[..data.len().min(8192)];
        let started = Instant::now();
        let small = plugin.preview(sample, (160, 120), start);
        let ((width, height), pixels) = small.expect("no picture of the first page");
        println!(
            "  {}: {width} x {height}, {} ms",
            file_name(sample),
            started.elapsed().as_millis()
        );
        assert!(width == 160 && height <= 120 || height == 120 && width <= 160);
        let colours = pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[1]);
        let (dark, light) = colours.fold((255, 0), |(dark, light), value| {
            (dark.min(value), light.max(value))
        });
        assert!(light - dark > 60, "an empty picture");
        if let Some(pictures) = pictures {
            let file = pictures.join(format!("{}-small.bmp", file_name(sample)));
            save_bmp_of(&file, (width, height), &pixels);
        }
        // Without the start of the file it is the same. A tall place gives
        // another size.
        let again = plugin.preview(sample, (160, 120), &[]);
        assert!(again.is_some_and(|(size, same)| size == (width, height) && same == pixels));
        let (size, _) = plugin.preview(sample, (90, 400), start).expect("tall");
        assert_eq!(size.0, 90);
        for size in [(0, 120), (160, 0), (-1, -1), (i32::MIN, i32::MAX)] {
            assert!(plugin.preview(sample, size, start).is_none(), "{size:?}");
        }
        let (size, _) = plugin.preview(sample, (1, 1), start).expect("tiny");
        assert_eq!(size, (1, 1));
        assert!(plugin.preview(sample, (160, 120), b"%PDF-1.7").is_none());
    }

    let other = scratch.join("text.djvu");
    fs::write(&other, "plain text").expect("cannot write a scratch file");
    assert!(plugin.preview(&other, (160, 120), &[]).is_none());
    let missing = scratch.join("missing.djvu");
    assert!(plugin.preview(&missing, (160, 120), &[]).is_none());
    assert!(
        plugin
            .preview(&missing, (160, 120), b"AT&TFORM....DJVU")
            .is_none()
    );
    // SAFETY: null is a valid argument by the contract of the plugin.
    assert!(unsafe { (plugin.preview)(null(), 160, 120, null(), 0) }.is_null());

    // Several at a time, more than the plugin takes at once.
    let preview = plugin.preview;
    thread::scope(|scope| {
        for number in 0..12 {
            let sample = &samples[number % samples.len()];
            scope.spawn(move || {
                let small = small_picture(preview, sample, (160, 120), &[]);
                assert!(small.is_some(), "no picture, number {number}");
            });
        }
    });

    // A page that takes too long gets no picture, and the next one does not wait
    // for it. The patience is one second in the self test build.
    (plugin.delay)(1, 4000);
    let started = Instant::now();
    assert!(plugin.preview(&samples[0], (160, 120), &[]).is_none());
    let waited = started.elapsed();
    (plugin.delay)(0, 0);
    assert!(plugin.preview(&samples[0], (160, 120), &[]).is_some());
    let (least, most) = (Duration::from_millis(900), Duration::from_secs(3));
    assert!(waited > least && waited < most, "{waited:?}");
    assert!(started.elapsed() < Duration::from_millis(3900));
    assert_eq!(gdi_objects(), objects, "GDI objects leak");
    println!("pictures for the list of files");
}

fn check_detect_string(plugin: &Plugin) {
    let mut buffer = [0x55u8; 2048];
    // SAFETY: both lengths are within the buffer.
    unsafe { (plugin.detect)(buffer.as_mut_ptr().cast(), 10) };
    assert!(
        buffer.iter().all(|&byte| byte == 0x55),
        "short buffer was written"
    );
    unsafe { (plugin.detect)(buffer.as_mut_ptr().cast(), 2048) };
    let end = buffer
        .iter()
        .position(|&byte| byte == 0)
        .expect("no terminating zero");
    println!("detect string: {}", String::from_utf8_lossy(&buffer[..end]));
}

/// Waits until the plugin is out of memory: its file can be replaced then.
fn wait_until_gone(name: &OsStr) {
    let name = wide(name);
    let started = Instant::now();
    // SAFETY: the name is zero-terminated.
    while !unsafe { GetModuleHandleW(name.as_ptr()) }.is_null() {
        assert!(started.elapsed() < PATIENCE, "the plugin stays in memory");
        pump_messages();
        thread::sleep(Duration::from_millis(1));
    }
}

/// Total Commander can load and unload the plugin with every file, while threads
/// of the plugin are still busy. Nothing may be left of it.
fn check_reloading(dll: &Path, scratch: &Path, parent: HWND, book: &Path) {
    const ROUNDS: usize = 300;
    let copy = scratch.join("reloaded.dll");
    fs::copy(dll, &copy).expect("cannot copy the plugin");
    let name = copy.file_name().expect("a file");
    // SAFETY: the slot is given back at once.
    let free_slot = || unsafe {
        let slot = TlsAlloc();
        TlsFree(slot);
        slot
    };
    let mut before = (0, 0, 0);
    for round in 0..ROUNDS {
        // The first rounds load what Windows itself keeps.
        if round == ROUNDS / 10 {
            before = (free_slot(), private_bytes(), gdi_objects());
        }
        let plugin = Plugin::load(&copy);
        // Now and then the threads need much longer than the window.
        if round % 50 == 7 {
            (plugin.delay)(2, 300);
        }
        let window = plugin.open(parent, book);
        assert!(!window.is_null());
        if round % 3 == 0 {
            wait(window);
            push(window, b"TB"[round % 2]);
            wait(window);
        }
        if round % 5 == 0 {
            plugin.find(window, "а", 0);
        }
        plugin.close(window);
        // SAFETY: nothing of the plugin is used after this.
        unsafe { FreeLibrary(plugin.module) };
        wait_until_gone(name);
        // What an update of the plugin does.
        if round % 50 == 7 {
            fs::copy(dll, &copy).expect("cannot replace the plugin");
        }
    }
    let after = (free_slot(), private_bytes(), gdi_objects());
    println!(
        "loaded {ROUNDS} times: thread slots {} -> {}, memory {} -> {} KB",
        before.0,
        after.0,
        before.1 >> 10,
        after.1 >> 10
    );
    // The 32-bit runtime of mingw-w64 leaves one behind. Total Commander unloads
    // the plugin only to replace it, so that does not add up.
    let left = if usize::BITS == 32 { ROUNDS as u32 } else { 1 };
    assert!(after.0 <= before.0 + left, "thread slots leak");
    assert_eq!(after.2, before.2, "GDI objects leak");
    let limit = before.1 + (8 << 20);
    assert!(after.1 < limit, "memory leaks");
    fs::remove_file(&copy).expect("the file is still in use");
}

fn private_bytes() -> usize {
    // SAFETY: the structure is as large as it says.
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS = zeroed();
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
        counters.PagefileUsage
    }
}

pub fn run() {
    let mut args = env::args_os().skip(1).map(PathBuf::from);
    let (Some(dll), Some(directory)) = (args.next(), args.next()) else {
        panic!(
            "usage: wlx-host <plugin DLL> <directory with .djvu files> [directory for pictures]"
        );
    };
    let pictures = args.next();
    let mut samples: Vec<_> = fs::read_dir(directory)
        .expect("cannot list the directory")
        .map(|entry| entry.expect("cannot list the directory").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "djvu")
        })
        .collect();
    samples.sort();
    assert!(!samples.is_empty(), "no .djvu files");

    // Total Commander has these controls loaded all the time. Here, the windows of
    // the host itself use them too and must not lose them with the plugin.
    // SAFETY: the name is a constant.
    unsafe { LoadLibraryW(w!("comctl32.dll")) };
    let plugin = Plugin::load(&dll);
    println!("loaded, {}-bit", usize::BITS);
    check_detect_string(&plugin);
    assert_eq!((plugin.panic)(), -1, "the panic was not caught");
    println!("panic caught");

    // SAFETY: a plain hidden window of a system class. It has no border, so its
    // client area and the picture have the same size.
    let parent = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!parent.is_null(), "no parent window");

    let scratch = env::temp_dir().join(format!("wlx-host-{}", std::process::id()));
    fs::create_dir_all(&scratch).expect("cannot create a scratch directory");

    for sample in &samples {
        check_document(&plugin, parent, sample, pictures.as_deref());
        check_modes(&plugin, parent, sample, pictures.as_deref());

        // The same document cut at several places: an error or a partial
        // document is fine, a crash or an endless wait is not.
        let data = fs::read(sample).expect("cannot read the sample");
        for part in [8, 16, data.len() / 4, data.len() / 2, data.len() - 1] {
            let cut = scratch.join("cut Ёж 漢.djvu");
            fs::write(&cut, &data[..part]).expect("cannot write a scratch file");
            let (window, text) = plugin.open_and_wait(parent, &cut);
            assert!(text.starts_with("cut Ёж 漢.djvu - "), "{text}");
            if part == data.len() - 1 {
                assert!(text.contains(" - 1/"), "one byte is not much: {text}");
                assert!(plugin.preview(&cut, (160, 120), &[]).is_some());
            }
            plugin.preview(&cut, (160, 120), &[]);
            println!("  {part} bytes: {text}");
            for (key, name) in [(VK_HOME, "cut-start"), (VK_END, "cut-end")] {
                press(window, key);
                wait(window);
                let picture = picture(window);
                if let (true, Some(pictures)) = (part == data.len() / 2, &pictures) {
                    let sample = sample.file_name().expect("a file").to_string_lossy();
                    save_bmp(&pictures.join(format!("{sample}-{name}.bmp")), &picture);
                }
            }
            plugin.close(window);
        }

        // Garbage in the middle: some of these still open, with pages that
        // cannot be decoded whole.
        let mut seen = [0; 3];
        for round in 1..=40 {
            let mut damaged = data.clone();
            // The signature stays whole, otherwise there is no window.
            let start = (data.len() * round / 41).max(16);
            let end = (start + 1 + data.len() / 500).min(data.len());
            for (step, byte) in damaged[start..end].iter_mut().enumerate() {
                *byte ^= (step * 37 + round * 11 + 1) as u8;
            }
            let file = scratch.join("damaged.djvu");
            fs::write(&file, &damaged).expect("cannot write a scratch file");
            plugin.preview(&file, (160, 120), &[]);
            let (window, mut text) = plugin.open_and_wait(parent, &file);
            for _ in 0..12 {
                let kind = match &text {
                    text if text.contains("damaged: ") => 1,
                    text if text.contains("error: ") => 2,
                    _ => 0,
                };
                seen[kind] += 1;
                picture(window);
                press_ctrl(window, VK_NEXT);
                text = wait(window);
            }
            plugin.close(window);
        }
        println!(
            "  damaged copies: {} pages whole, {} in part, {} not shown",
            seen[0], seen[1], seen[2]
        );
    }
    println!("samples, cut and damaged files opened");
    check_previews(&plugin, &samples, &scratch, pictures.as_deref());
    check_search(&plugin, parent, &samples, pictures.as_deref());
    check_reading(&plugin, parent, &samples, pictures.as_deref());
    check_full_screen(&plugin, &samples[0], pictures.as_deref());
    check_opening(&plugin, &samples[0]);

    let other = scratch.join("not djvu.djvu");
    fs::write(&other, "plain text").expect("cannot write a scratch file");
    assert!(plugin.open(parent, &other).is_null(), "opened a text file");
    assert!(
        plugin.open(parent, &scratch.join("missing")).is_null(),
        "opened a missing file"
    );
    // SAFETY: null is a valid argument by the contract of the plugin.
    assert!(unsafe { (plugin.load)(parent, null(), 0) }.is_null());
    println!("other files refused");

    let pages = |file: &&PathBuf| fs::metadata(file).map_or(0, |data| data.len());
    let book = samples.iter().max_by_key(pages).expect("not empty");
    check_other_windows(&plugin, parent, book);
    check_slow_pages(&plugin, parent, book, pictures.as_deref());

    let ansi = scratch.join("ansi.djvu");
    fs::copy(&samples[0], &ansi).expect("cannot copy the sample");
    let mut name = ansi.into_os_string().into_encoded_bytes();
    name.push(0);
    // SAFETY: the name is zero-terminated.
    let window = unsafe { (plugin.load_ansi)(parent, name.as_ptr().cast(), 0) };
    assert!(!window.is_null(), "ListLoad does not work");
    plugin.close(window);

    // Close without waiting for the workers, with several windows at a time and
    // in the middle of turning pages.
    let objects = gdi_objects();
    for round in 0..100 {
        let windows: Vec<_> = samples
            .iter()
            .map(|file| plugin.open(parent, file))
            .collect();
        for window in windows {
            assert!(!window.is_null());
            if round % 4 == 0 {
                wait(window);
            }
            for key in [VK_NEXT, VK_ADD, VK_END, VK_SUBTRACT, VK_PRIOR, VK_HOME] {
                press(window, key);
            }
            push(window, b"EHMRDTBJKSV"[round % 11]);
            plugin.find(window, "а", 0);
            plugin.close(window);
        }
    }
    assert_eq!(gdi_objects(), objects, "GDI objects leak");
    println!("quick closing survived");
    let own = dll.file_name().expect("a file").to_os_string();
    // SAFETY: nothing of the plugin is used after this.
    unsafe { FreeLibrary(plugin.module) };
    wait_until_gone(&own);
    check_reloading(&dll, &scratch, parent, book);

    // SAFETY: the window belongs to this thread.
    unsafe { DestroyWindow(parent) };
    let _ = fs::remove_dir_all(&scratch);
    println!("OK");
}
