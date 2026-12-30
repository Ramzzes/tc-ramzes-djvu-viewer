//! The window that tells about a document or the program. It waits for the user
//! like a message box, and its text can be selected and copied.

use std::cell::{Cell, RefCell};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{
    DC_BRUSH, GetDC, GetDeviceCaps, GetMonitorInfoW, GetStockObject, HDC, LOGPIXELSX,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC, ScreenToClient,
    SetBkColor, SetDCBrushColor,
};
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::UI::Controls::SetWindowTheme;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CallWindowProcW, CreateWindowExW, DLGC_HASSETSEL,
    DLGC_WANTALLKEYS, DLGC_WANTTAB, DLGTEMPLATE, DM_SETDEFID, DefWindowProcW,
    DialogBoxIndirectParamW, ES_MULTILINE, ES_READONLY, EndDialog, GWLP_USERDATA, GWLP_WNDPROC,
    GetCursorPos, GetParent, GetWindowLongPtrW, GetWindowRect, HTCLIENT, IDC_HAND, IDCANCEL, IDOK,
    LoadCursorW, MINMAXINFO, MoveWindow, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetCursor,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN,
    WM_CTLCOLORDLG, WM_DPICHANGED, WM_ERASEBKGND, WM_GETDLGCODE, WM_GETMINMAXINFO, WM_INITDIALOG,
    WM_LBUTTONUP, WM_SETCURSOR, WM_SETFONT, WM_SETREDRAW, WM_SIZE, WM_USER, WNDPROC, WS_CAPTION,
    WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_THICKFRAME, WS_VISIBLE,
    WS_VSCROLL,
};
use windows_sys::{core::PCWSTR, w};

use crate::gdi::{self, Font, Palette, wide};
use crate::info::{self, Section};
use crate::lang::strings;
use crate::{clipboard, guard, links, module};

const COPY: i32 = 100;

/// How the window over the pages looks.
#[derive(Clone, Copy)]
pub struct Look {
    pub dark: bool,
    /// Whether the buttons and scroll bars of Windows are dark, too.
    pub native: bool,
    pub dpi: u32,
}

struct Dialog<'a> {
    title: &'a str,
    sections: &'a [Section],
    look: Look,
    dpi: Cell<u32>,
    font: RefCell<Font>,
    window: Cell<HWND>,
    text: Cell<HWND>,
    /// To copy and to close.
    buttons: Cell<[HWND; 2]>,
    has_links: bool,
    /// The addresses and where they are in the text.
    links: RefCell<Vec<((i32, i32), String)>>,
}

/// Shows the window until the user closes it. Other windows of this thread get
/// messages meanwhile.
///
/// An address at the end of a value can be clicked if `has_links`. That is not for
/// the texts of a document, which can say anything.
pub fn show(owner: HWND, title: &str, sections: &[Section], look: Look, has_links: bool) {
    // Stays in memory for good: when the user copies text, the control leaves an
    // object on the clipboard whose code is in this library.
    // SAFETY: the name is a constant. Only the folder of Windows is searched.
    unsafe { LoadLibraryExW(w!("Msftedit.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    let dialog = Dialog {
        title,
        sections,
        look,
        dpi: Cell::new(look.dpi),
        font: RefCell::new(Font::message(look.dpi)),
        window: Cell::new(null_mut()),
        text: Cell::new(null_mut()),
        buttons: Cell::new([null_mut(); 2]),
        has_links,
        links: RefCell::default(),
    };
    open(
        owner,
        WS_THICKFRAME,
        dialog_proc,
        &raw const dialog as LPARAM,
    );
}

type Procedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> isize;

/// Shows an empty window until its procedure ends it. `param` comes to that with
/// WM_INITDIALOG.
pub fn open(owner: HWND, style: u32, procedure: Procedure, param: LPARAM) {
    /// No menu, no class and no title follow the template.
    #[repr(C, align(4))]
    struct Template(DLGTEMPLATE, [u16; 3]);
    let template = Template(
        DLGTEMPLATE {
            style: WS_POPUP | WS_CAPTION | WS_SYSMENU | style,
            dwExtendedStyle: WS_EX_DLGMODALFRAME,
            cdit: 0,
            x: 0,
            y: 0,
            cx: 100,
            cy: 100,
        },
        [0; 3],
    );
    // SAFETY: the template lives until the window is closed.
    unsafe {
        DialogBoxIndirectParamW(module::handle(), &template.0, owner, Some(procedure), param);
    }
}

/// Gives the window its title, which is dark like the rest.
pub fn set_title(window: HWND, title: &str, look: Look) {
    let (title, dark) = (wide(title), i32::from(look.dark));
    // SAFETY: the text is zero-terminated, the attribute is one number.
    unsafe {
        SetWindowTextW(window, title.as_ptr());
        DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark).cast(),
            size_of::<i32>() as u32,
        );
    }
}

/// Creates a control, without a place. `class` is a constant.
pub fn child(window: HWND, class: PCWSTR, text: &str, style: u32, id: i32, look: Look) -> HWND {
    let text = wide(text);
    // SAFETY: the texts are zero-terminated, the window belongs to this thread.
    unsafe {
        let child = CreateWindowExW(
            0,
            class,
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            0,
            0,
            window,
            id as usize as *mut _,
            module::handle(),
            null(),
        );
        let theme = match look.dark && look.native {
            true => w!("DarkMode_Explorer"),
            false => w!("Explorer"),
        };
        SetWindowTheme(child, theme, null());
        child
    }
}

/// The brush for the background of a control, after WM_CTLCOLOR….
pub fn brush(dc: HDC, color: COLORREF) -> isize {
    // SAFETY: the stock brush takes its colour from the context.
    unsafe {
        SetBkColor(dc, color);
        SetDCBrushColor(dc, color);
        GetStockObject(DC_BRUSH) as isize
    }
}

unsafe extern "system" fn dialog_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    guard(0, || {
        // SAFETY: the pointer comes from `show`, which waits for the window.
        let dialog = unsafe {
            if message == WM_INITDIALOG {
                SetWindowLongPtrW(window, GWLP_USERDATA, lparam as _);
            }
            (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Dialog).as_ref()
        };
        let handled = dialog.and_then(|dialog| {
            // SAFETY: the arguments come from Windows.
            unsafe { dialog.handle(window, message, wparam, lparam) }
        });
        handled.unwrap_or(0)
    })
}

impl Dialog<'_> {
    fn unit(&self, length: i32) -> i32 {
        length * self.dpi.get() as i32 / 96
    }

    fn palette(&self) -> Palette {
        Palette::new(self.look.dark)
    }

    /// Height of the strip with the buttons.
    fn strip(&self) -> i32 {
        self.button_height() + self.unit(20)
    }

    fn button_height(&self) -> i32 {
        let (_, text) = self.font.borrow().measure(self.window.get(), "0");
        self.unit(26).max(text + self.unit(10))
    }

    /// # Safety
    /// The arguments are those of a dialog procedure.
    unsafe fn handle(
        &self,
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<isize> {
        match message {
            WM_INITDIALOG => {
                self.window.set(window);
                self.create();
                // The focus is set already.
                return Some(0);
            }
            WM_COMMAND => match (wparam & 0xffff) as i32 {
                COPY => {
                    if clipboard::put(window, &info::copy(self.sections)) {
                        let done = wide(strings().copied);
                        // SAFETY: the text is zero-terminated.
                        unsafe { SetWindowTextW(self.buttons.get()[0], done.as_ptr()) };
                    }
                }
                // SAFETY: the window belongs to this thread.
                IDOK | IDCANCEL => _ = unsafe { EndDialog(window, 0) },
                _ => return None,
            },
            // SAFETY: as above.
            WM_CLOSE => _ = unsafe { EndDialog(window, 0) },
            WM_SIZE => self.arrange(),
            WM_DPICHANGED => {
                self.dpi.set((wparam & 0xffff) as u32);
                let old = self.font.replace(Font::message(self.dpi.get()));
                // SAFETY: Windows suggests a place on the other screen.
                unsafe {
                    let place = *(lparam as *const RECT);
                    self.format();
                    move_to(window, place);
                }
                self.arrange();
                drop(old);
            }
            WM_GETMINMAXINFO => {
                // SAFETY: the structure belongs to this message.
                let limits = unsafe { &mut *(lparam as *mut MINMAXINFO) };
                let (x, y) = (self.unit(320), self.unit(200));
                limits.ptMinTrackSize = POINT { x, y };
            }
            WM_ERASEBKGND => {
                let (dc, palette) = (wparam as HDC, self.palette());
                let mut area = gdi::client_rect(window);
                area.bottom -= self.strip();
                gdi::fill(dc, area, palette.field);
                (area.top, area.bottom) = (area.bottom, area.bottom + self.strip());
                gdi::fill(dc, area, palette.bar);
            }
            WM_CTLCOLORDLG | WM_CTLCOLORBTN => {
                return Some(brush(wparam as HDC, self.palette().bar));
            }
            _ => return None,
        }
        Some(1)
    }

    fn create(&self) {
        let (window, words) = (self.window.get(), strings());
        set_title(window, self.title, self.look);
        let child = |class, text: &str, style, id| {
            child(window, class, text, WS_TABSTOP | style, id, self.look)
        };
        // SAFETY: the windows belong to this thread.
        unsafe {
            let style = WS_VSCROLL | (ES_MULTILINE | ES_READONLY) as u32;
            let text = child(w!("RICHEDIT50W"), "", style, 0);
            let original = GetWindowLongPtrW(text, GWLP_WNDPROC);
            SetWindowLongPtrW(text, GWLP_USERDATA, original);
            SetWindowLongPtrW(text, GWLP_WNDPROC, text_proc as *const () as _);
            self.text.set(text);
            self.buttons.set([
                child(w!("BUTTON"), words.copy_all, BS_PUSHBUTTON as u32, COPY),
                child(w!("BUTTON"), words.close, BS_DEFPUSHBUTTON as u32, IDCANCEL),
            ]);
            SendMessageW(window, DM_SETDEFID, IDCANCEL as WPARAM, 0);
            // The lines are broken at the width that the window will have.
            let width = self.unit(480);
            MoveWindow(text, 0, 0, width - self.unit(16), self.unit(400), 0);
            let height = self.format() + self.unit(28) + self.strip();
            place(window, width, height.min(self.unit(640)));
            self.arrange();
            SetFocus(text);
        }
    }

    /// Places what is in the window.
    fn arrange(&self) {
        let area = gdi::client_rect(self.window.get());
        let (strip, edge) = (self.strip(), self.unit(16));
        let height = self.button_height();
        let font = self.font.borrow();
        let measure = |text: &str| font.measure(self.window.get(), text).0;
        let words = strings();
        let wide = |texts: &[&str]| {
            let text = texts.iter().map(|text| measure(text)).max().unwrap_or(0);
            (text + self.unit(24)).max(self.unit(88))
        };
        let top = area.bottom - strip + (strip - height) / 2;
        let close = wide(&[words.close]);
        let copy = wide(&[words.copy_all, words.copied]);
        let right = area.right - edge;
        let left = right - close - self.unit(8) - copy;
        // SAFETY: the windows belong to this thread.
        unsafe {
            let [copy_button, close_button] = self.buttons.get();
            let text = self.text.get();
            let above = self.unit(14);
            // As far as the edge of the window, where the scroll bar belongs.
            let size = (area.right - edge, area.bottom - strip - above);
            MoveWindow(text, edge, above, size.0.max(0), size.1.max(0), 1);
            MoveWindow(copy_button, left, top, copy, height, 1);
            MoveWindow(close_button, right - close, top, close, height, 1);
        }
        gdi::redraw(self.window.get());
    }

    /// Writes the text in the present font, the values below each other. Returns
    /// the height of the text.
    fn format(&self) -> i32 {
        let (text, palette) = (self.text.get(), self.palette());
        let font = self.font.borrow();
        let measure = |line: &str| font.measure(text, line).0;
        let names = self.sections.iter().flat_map(|section| &section.rows);
        let widest = names.map(|(name, _)| measure(name)).max().unwrap_or(0);
        let column = widest.min(self.unit(220)) + self.unit(16);

        // Places in the text, which has one sign at the end of a line.
        let mut whole: Vec<u16> = Vec::new();
        let (mut titles, mut labels) = (Vec::new(), Vec::new());
        let (mut paragraphs, mut links) = (Vec::new(), Vec::new());
        let mut add = |line: &str| {
            let start = whole.len() as i32;
            whole.extend(line.encode_utf16());
            (start, whole.len() as i32)
        };
        for section in self.sections {
            if !titles.is_empty() {
                add("\r");
            }
            titles.push(add(&section.title));
            for (name, value) in &section.rows {
                add("\r");
                if name.is_empty() {
                    paragraphs.push(add(value));
                    continue;
                }
                labels.push(add(name));
                add("\t");
                let (start, end) = add(value);
                if let (true, Some(place)) = (self.has_links, value.find("https://")) {
                    let (before, address) = value.split_at(place);
                    let start = start + before.encode_utf16().count() as i32;
                    links.push(((start, end), address.to_string()));
                }
            }
        }
        let end = whole.len();
        whole.push(0);

        // SAFETY: the structures have the sizes that they say, the text is
        // zero-terminated, and the font lives until the next one is set.
        unsafe {
            let send = |message: u32, wparam: usize, lparam: LPARAM| {
                SendMessageW(text, message, wparam, lparam)
            };
            let place_of = |index: i32| {
                let mut point: POINT = zeroed();
                send(EM_POSFROMCHAR, &raw mut point as WPARAM, index as LPARAM);
                point
            };
            let letters = |scope: usize, mask: u32, effects: u32, color: COLORREF| {
                let format = CharFormat {
                    size: size_of::<CharFormat>() as u32,
                    mask,
                    effects,
                    color,
                    ..zeroed()
                };
                send(EM_SETCHARFORMAT, scope, &raw const format as LPARAM);
            };
            let select = |(start, end): (i32, i32)| {
                let range = [start, end];
                send(EM_EXSETSEL, 0, range.as_ptr() as LPARAM);
            };
            let lines = |format: ParaFormat| {
                send(EM_SETPARAFORMAT, 0, &raw const format as LPARAM);
            };
            let empty = ParaFormat {
                size: size_of::<ParaFormat>() as u32,
                ..zeroed()
            };
            send(WM_SETREDRAW, 0, 0);
            send(EM_SETBKGNDCOLOR, 0, palette.field as LPARAM);
            send(WM_SETFONT, font.handle() as usize, 0);
            for button in self.buttons.get() {
                SendMessageW(button, WM_SETFONT, font.handle() as usize, 1);
            }
            SetWindowTextW(text, whole.as_ptr());
            letters(SCF_ALL, CFM_COLOR, 0, palette.field_text);

            // Lengths are in twentieths of a point, by the resolution that the
            // control believes in. It is not always that of the window, so the
            // result is checked and corrected.
            let dc = GetDC(text);
            let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32).max(1);
            ReleaseDC(text, dc);
            let twips = |length: i32| length * 1440 / dpi;
            let mut indent = twips(column);
            for _ in 0..2 {
                select((0, -1));
                let mut format = empty;
                format.mask = PFM_RIGHTINDENT | PFM_OFFSET | PFM_TABSTOPS | PFM_SPACEAFTER;
                format.right_indent = twips(self.unit(8));
                format.offset = indent;
                format.tab_count = 1;
                format.tabs[0] = indent;
                format.space_after = twips(self.unit(3));
                lines(format);
                let Some(&(start, end)) = labels.first() else {
                    break;
                };
                let real = place_of(end + 1).x - place_of(start).x;
                if real <= 0 || (real - column).abs() <= 1 {
                    break;
                }
                indent = indent * column / real;
            }
            for (number, &title) in titles.iter().enumerate() {
                select(title);
                letters(SCF_SELECTION, CFM_BOLD, CFE_BOLD, 0);
                if number > 0 {
                    let mut format = empty;
                    format.mask = PFM_SPACEBEFORE;
                    format.space_before = twips(self.unit(10));
                    lines(format);
                }
            }
            for &paragraph in &paragraphs {
                select(paragraph);
                let mut format = empty;
                format.mask = PFM_OFFSET;
                lines(format);
            }
            for &label in &labels {
                select(label);
                letters(SCF_SELECTION, CFM_COLOR, 0, palette.muted);
            }
            for &(place, _) in &links {
                select(place);
                let mask = CFM_COLOR | CFM_UNDERLINE;
                letters(SCF_SELECTION, mask, CFE_UNDERLINE, palette.accent);
            }
            self.links.replace(links);
            select((0, 0));
            send(WM_SETREDRAW, 1, 0);
            gdi::redraw(text);
            place_of(end as i32).y - place_of(0).y + font.measure(text, "0").1
        }
    }
}

impl Dialog<'_> {
    /// The address under a point of the text.
    fn link_at(&self, x: i32, y: i32) -> Option<String> {
        let (text, point) = (self.text.get(), POINT { x, y });
        let mut start = POINT::default();
        // SAFETY: the control reads the one point and writes the other.
        let index = unsafe {
            let point = &raw const point as LPARAM;
            let index = SendMessageW(text, EM_CHARFROMPOS, 0, point);
            SendMessageW(text, EM_POSFROMCHAR, &raw mut start as WPARAM, index);
            index as i32
        };
        // Beside the text the control names the nearest letter.
        let line = self.font.borrow().measure(text, "0").1;
        let is_near = (x - start.x).abs() <= line && (0..=line).contains(&(y - start.y));
        let links = self.links.borrow();
        let mut links = links.iter().filter(|_| is_near);
        let link = links.find(|((start, end), _)| (*start..*end).contains(&index));
        link.map(|(_, address)| address.clone())
    }
}

/// Puts the window over the middle of its owner, but not beyond the screen.
pub fn place(window: HWND, width: i32, height: i32) {
    let frame = frame_of(window);
    let (width, height) = (width + frame.0, height + frame.1);
    let mut around = RECT::default();
    // SAFETY: the rectangle is writable.
    let owner = unsafe {
        let owner = GetParent(window);
        GetWindowRect(owner, &mut around);
        owner
    };
    let left = around.left + (around.right - around.left - width) / 2;
    let top = around.top + (around.bottom - around.top - height) / 2;
    move_onto_screen(window, owner, (left, top), (width, height));
}

/// Gives the window another size where it is, but not beyond the screen.
pub fn resize(window: HWND, width: i32, height: i32) {
    let (frame, mut old) = (frame_of(window), RECT::default());
    // SAFETY: the rectangle is writable.
    unsafe { GetWindowRect(window, &mut old) };
    let size = (width + frame.0, height + frame.1);
    move_onto_screen(window, window, (old.left, old.top), size);
}

/// The part of the screen that shows `near` without the task bar.
fn screen_of(near: HWND) -> RECT {
    // SAFETY: the structure is complete and writable.
    unsafe {
        let mut monitor: MONITORINFO = zeroed();
        monitor.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(
            MonitorFromWindow(near, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        );
        monitor.rcWork
    }
}

/// The largest size of what is inside of the window on this screen.
pub fn room(window: HWND) -> (i32, i32) {
    let (screen, frame) = (screen_of(window), frame_of(window));
    (
        screen.right - screen.left - frame.0,
        screen.bottom - screen.top - frame.1,
    )
}

/// Moves the window there, as far as the screen that shows `near` allows.
fn move_onto_screen(window: HWND, near: HWND, corner: (i32, i32), size: (i32, i32)) {
    let screen = screen_of(near);
    let fit = |start: i32, size: i32, low: i32, high: i32| {
        let size = size.min(high - low);
        let start = start.min(high - size).max(low);
        (start, start + size)
    };
    let (left, right) = fit(corner.0, size.0, screen.left, screen.right);
    let (top, bottom) = fit(corner.1, size.1, screen.top, screen.bottom);
    let place = RECT {
        left,
        top,
        right,
        bottom,
    };
    move_to(window, place);
}

/// How much larger the window is than what is inside. Computed for the scale of
/// the screen it can be wrong: Windows may draw the frame for another one.
pub fn frame_of(window: HWND) -> (i32, i32) {
    let (inside, mut outside) = (gdi::client_rect(window), RECT::default());
    // SAFETY: the rectangle is writable.
    unsafe { GetWindowRect(window, &mut outside) };
    (
        outside.right - outside.left - inside.right,
        outside.bottom - outside.top - inside.bottom,
    )
}

pub fn move_to(window: HWND, place: RECT) {
    // SAFETY: a wrong handle makes the call fail, nothing else.
    unsafe {
        SetWindowPos(
            window,
            null_mut(),
            place.left,
            place.top,
            place.right - place.left,
            place.bottom - place.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// Leaves Tab, Enter and Esc to the dialog, and opens links.
unsafe extern "system" fn text_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    // SAFETY: the address of the original procedure was put there, and the
    // arguments come from Windows.
    unsafe {
        let original = GetWindowLongPtrW(window, GWLP_USERDATA);
        if original == 0 {
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let link_at = |x: i32, y: i32| {
            guard(None, || {
                // The dialog waits for its window, and so for this one.
                let dialog = GetWindowLongPtrW(GetParent(window), GWLP_USERDATA);
                (dialog as *const Dialog).as_ref()?.link_at(x, y)
            })
        };
        if message == WM_SETCURSOR && (lparam & 0xffff) as u32 == HTCLIENT {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            ScreenToClient(window, &mut point);
            if link_at(point.x, point.y).is_some() {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                return 1;
            }
        }
        let original = std::mem::transmute::<isize, WNDPROC>(original as isize);
        let result = CallWindowProcW(original, window, message, wparam, lparam);
        match message {
            WM_LBUTTONUP => {
                let mut selection = [0i32; 2];
                SendMessageW(window, EM_EXGETSEL, 0, selection.as_mut_ptr() as LPARAM);
                let (x, y) = (lparam as i16, (lparam >> 16) as i16);
                // Who selects a part of the address does not want to go there.
                if selection[0] == selection[1]
                    && let Some(address) = link_at(x.into(), y.into())
                {
                    links::open(window, &address);
                }
                result
            }
            WM_GETDLGCODE => {
                result & !((DLGC_WANTALLKEYS | DLGC_WANTTAB | DLGC_HASSETSEL) as isize)
            }
            _ => result,
        }
    }
}

// From richedit.h, which the bindings leave out.

const EM_POSFROMCHAR: u32 = 0x00D6;
const EM_CHARFROMPOS: u32 = 0x00D7;
const EM_EXGETSEL: u32 = WM_USER + 52;
const EM_EXSETSEL: u32 = WM_USER + 55;
const EM_SETBKGNDCOLOR: u32 = WM_USER + 67;
const EM_SETCHARFORMAT: u32 = WM_USER + 68;
const EM_SETPARAFORMAT: u32 = WM_USER + 71;
const SCF_SELECTION: usize = 1;
const SCF_ALL: usize = 4;
const CFM_BOLD: u32 = 1;
const CFE_BOLD: u32 = 1;
const CFM_UNDERLINE: u32 = 4;
const CFE_UNDERLINE: u32 = 4;
const CFM_COLOR: u32 = 0x4000_0000;
const PFM_RIGHTINDENT: u32 = 0x02;
const PFM_OFFSET: u32 = 0x04;
const PFM_TABSTOPS: u32 = 0x10;
const PFM_SPACEBEFORE: u32 = 0x40;
const PFM_SPACEAFTER: u32 = 0x80;

/// `CHARFORMATW`.
#[repr(C)]
#[derive(Clone, Copy)]
struct CharFormat {
    size: u32,
    mask: u32,
    effects: u32,
    height: i32,
    raised: i32,
    color: COLORREF,
    charset: u8,
    pitch_and_family: u8,
    face: [u16; 32],
}

/// `PARAFORMAT2`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ParaFormat {
    size: u32,
    mask: u32,
    numbering: u16,
    effects: u16,
    start_indent: i32,
    right_indent: i32,
    /// How far the other lines of a paragraph are behind the first one.
    offset: i32,
    alignment: u16,
    tab_count: i16,
    tabs: [i32; 32],
    space_before: i32,
    space_after: i32,
    line_spacing: i32,
    style: i16,
    line_spacing_rule: u8,
    outline_level: u8,
    shading: [u16; 2],
    numbers: [u16; 3],
    border: [u16; 3],
}

const _: () = assert!(size_of::<CharFormat>() == 92 && size_of::<ParaFormat>() == 188);
