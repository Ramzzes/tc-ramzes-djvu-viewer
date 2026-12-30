//! The window with the settings. How the plugin looks changes at once behind it,
//! and changes back if the user cancels.

use std::cell::{Cell, RefCell};
use std::ops::RangeInclusive;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC, SetTextColor,
};
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, DRAWITEMSTRUCT, ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    ODS_FOCUS, ODS_NOFOCUSRECT, SetWindowTheme, TBM_SETPAGESIZE, TBM_SETPOS, TBM_SETRANGEMAX,
    TBM_SETRANGEMIN, TBM_SETTHUMBLENGTH, TBS_FIXEDLENGTH, TBS_NOTICKS, TRACKBAR_CLASSW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BN_KILLFOCUS, BN_SETFOCUS, BS_AUTOCHECKBOX,
    BS_DEFPUSHBUTTON, BS_NOTIFY, BS_OWNERDRAW, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL,
    CB_GETDROPPEDSTATE, CB_RESETCONTENT, CB_SETCURSEL, CBN_CLOSEUP, CBN_SELCHANGE,
    CBS_DROPDOWNLIST, DM_SETDEFID, EndDialog, GWLP_USERDATA, GetDlgCtrlID, GetDlgItem,
    GetWindowLongPtrW, GetWindowRect, IDCANCEL, IDOK, MB_ICONWARNING, MB_OK, MessageBoxW,
    MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    UISF_HIDEFOCUS, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORDLG, WM_CTLCOLORLISTBOX,
    WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_HSCROLL, WM_INITDIALOG,
    WM_QUERYUISTATE, WM_SETFONT, WM_USER, WS_CLIPCHILDREN, WS_TABSTOP, WS_VSCROLL,
};
use windows_sys::w;

use crate::dialog::{self, Look};
use crate::gdi::{self, Font, Palette, wide};
use crate::guard;
use crate::lang::{self, KEYS, LANGUAGES, Strings, strings};
use crate::layout::Zoom;
use crate::settings::{self, ICONS, OPENINGS, PANELS, POINTS, Settings, THUMBNAILS};
use crate::view::{View, with_view};

// Numbers of the controls. Each page of the window has a tab.
const TABS: [i32; 3] = [100, 101, 103];
const RESET: i32 = 102;
const ZOOM: i32 = 110;
const SEQUENCE: i32 = 111;
const COLUMNS: i32 = 112;
const PANEL: i32 = 113;
const OPENING: i32 = 114;
const THUMBNAIL: i32 = 120;
const BACKGROUND: i32 = 121;
const ICON: i32 = 122;
const FACE: i32 = 123;
const SIZE: i32 = 124;
const SUBPIXEL: i32 = 125;
const LANGUAGE: i32 = 126;
/// The name of a row and its value have the number of the control plus these.
const NAME: i32 = 100;
const VALUE: i32 = 200;
const NOTES: [i32; 2] = [400, 401];
const FILE: i32 = 402;
/// The first of the keys and the first of what they do.
const HOTKEY: i32 = 500;
const ACTION: i32 = 600;
/// The page with the keys. It has nothing to change.
const HOTKEYS: usize = 2;

enum Kind {
    List,
    Slider(RangeInclusive<i32>),
    Check,
}

/// One line of the window.
struct Row {
    page: usize,
    id: i32,
    name: fn(&Strings) -> &'static str,
    kind: Kind,
}

const fn row(page: usize, id: i32, name: fn(&Strings) -> &'static str, kind: Kind) -> Row {
    Row {
        page,
        id,
        name,
        kind,
    }
}

const ROWS: [Row; 12] = [
    row(0, ZOOM, |text| text.zoom, Kind::List),
    row(0, SEQUENCE, |text| text.sequence, Kind::List),
    row(0, COLUMNS, |text| text.side_by_side, Kind::List),
    row(0, PANEL, |text| text.side_panel, Kind::List),
    row(0, OPENING, |text| text.first_window, Kind::List),
    row(1, LANGUAGE, |text| text.language, Kind::List),
    row(
        1,
        THUMBNAIL,
        |text| text.thumbnail_size,
        Kind::Slider(THUMBNAILS),
    ),
    // From white to black.
    row(
        1,
        BACKGROUND,
        |text| text.page_background,
        Kind::Slider(0..=255),
    ),
    row(1, ICON, |text| text.icon_size, Kind::Slider(ICONS)),
    row(1, FACE, |text| text.contents_font, Kind::List),
    row(
        1,
        SIZE,
        |text| text.contents_font_size,
        Kind::Slider(POINTS),
    ),
    row(1, SUBPIXEL, |text| text.subpixel, Kind::Check),
];

struct Options {
    /// The window of the plugin.
    frame: HWND,
    look: Look,
    /// What the window of the plugin had before.
    old: Settings,
    new: RefCell<Settings>,
    /// The zooms to choose from.
    zooms: Vec<Zoom>,
    /// The fonts to choose from, after the one of Windows.
    fonts: Vec<String>,
    /// Name and size of the font of Windows.
    usual_font: (String, i32),
    window: Cell<HWND>,
    dpi: Cell<u32>,
    font: RefCell<Font>,
    page: Cell<usize>,
    /// Whether the window is made lower, because the screen is.
    tight: Cell<bool>,
    /// Whether the window is about to close.
    done: Cell<bool>,
}

/// Shows the window until the user closes it. Other windows of this thread get
/// messages meanwhile, and `frame` may be gone afterwards.
pub fn show(owner: HWND, frame: HWND, look: Look) {
    let Some(mut old) = with_view(frame, View::settings) else {
        return;
    };
    // Another window may have changed it for all of them.
    old.language = lang::chosen();
    let new = settings::load();
    let options = Options {
        frame,
        look,
        old,
        zooms: zooms(new.zoom),
        fonts: fonts(new.toc_font.as_deref()),
        usual_font: gdi::message_font_name(),
        new: RefCell::new(new),
        window: Cell::new(null_mut()),
        dpi: Cell::new(look.dpi),
        font: RefCell::new(Font::message(look.dpi)),
        page: Cell::new(0),
        tight: Cell::new(false),
        done: Cell::new(false),
    };
    dialog::open(
        owner,
        WS_CLIPCHILDREN,
        options_proc,
        &raw const options as LPARAM,
    );
}

/// The zooms to choose from, with the present one.
fn zooms(present: Zoom) -> Vec<Zoom> {
    let mut percents = vec![50.0, 75.0, 100.0, 125.0, 150.0, 200.0, 300.0];
    if let Zoom::Percent(percent) = present
        && !percents.contains(&percent)
    {
        percents.push(percent);
        percents.sort_by(f64::total_cmp);
    }
    let mut all = vec![Zoom::Auto, Zoom::Width, Zoom::Height, Zoom::Page];
    all.extend(percents.into_iter().map(Zoom::Percent));
    all
}

/// The names of all fonts and the present one, which may be gone.
fn fonts(present: Option<&str>) -> Vec<String> {
    let mut names = gdi::font_names();
    if let Some(present) = present
        && !names.iter().any(|name| name == present)
    {
        names.insert(0, present.to_string());
    }
    names
}

unsafe extern "system" fn options_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    guard(0, || {
        // SAFETY: the pointer comes from `show`, which waits for the window.
        let options = unsafe {
            if message == WM_INITDIALOG {
                SetWindowLongPtrW(window, GWLP_USERDATA, lparam as _);
            }
            (GetWindowLongPtrW(window, GWLP_USERDATA) as *const Options).as_ref()
        };
        let handled = options.and_then(|options| {
            // SAFETY: the arguments come from Windows.
            unsafe { options.handle(window, message, wparam, lparam) }
        });
        handled.unwrap_or(0)
    })
}

impl Options {
    fn unit(&self, length: i32) -> i32 {
        length * self.dpi.get() as i32 / 96
    }

    fn palette(&self) -> Palette {
        Palette::new(self.look.dark)
    }

    fn control(&self, id: i32) -> HWND {
        // SAFETY: a wrong number gives null.
        unsafe { GetDlgItem(self.window.get(), id) }
    }

    fn send(&self, id: i32, message: u32, wparam: usize, lparam: LPARAM) -> isize {
        // SAFETY: only used with messages whose texts outlive the call.
        unsafe { SendMessageW(self.control(id), message, wparam, lparam) }
    }

    fn write(&self, id: i32, text: &str) {
        // SAFETY: the text is zero-terminated.
        unsafe { SetWindowTextW(self.control(id), wide(text).as_ptr()) };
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
            WM_COMMAND => self.command((wparam & 0xffff) as i32, (wparam >> 16) as u32),
            WM_HSCROLL => {
                // SAFETY: a wrong handle gives 0.
                self.changed(unsafe { GetDlgCtrlID(lparam as HWND) });
            }
            WM_CLOSE => self.command(IDCANCEL, BN_CLICKED),
            WM_DPICHANGED => {
                self.dpi.set((wparam & 0xffff) as u32);
                let old = self.font.replace(Font::message(self.dpi.get()));
                self.set_font();
                // SAFETY: Windows suggests a place on the other screen.
                let mut place = unsafe { *(lparam as *const RECT) };
                dialog::move_to(window, place);
                let (frame, size) = (dialog::frame_of(window), self.size());
                place.right = place.left + size.0 + frame.0;
                place.bottom = place.top + size.1 + frame.1;
                dialog::move_to(window, place);
                self.arrange();
                drop(old);
            }
            WM_ERASEBKGND => self.paint(wparam as HDC),
            WM_DRAWITEM => {
                // SAFETY: the structure belongs to this message.
                let item = unsafe { &*(lparam as *const DRAWITEMSTRUCT) };
                match TABS.iter().position(|&id| id == item.CtlID as i32) {
                    Some(page) => self.paint_tab(item, page),
                    None => self.paint_backdrop(item),
                }
            }
            WM_CTLCOLORDLG | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => {
                let palette = self.palette();
                // SAFETY: a wrong handle gives 0.
                let id = unsafe { GetDlgCtrlID(lparam as HWND) };
                let color = match NOTES.contains(&id) || id == FILE {
                    true => palette.muted,
                    false => palette.field_text,
                };
                // SAFETY: Windows passes the device context of the control.
                unsafe { SetTextColor(wparam as HDC, color) };
                return Some(dialog::brush(wparam as HDC, palette.field));
            }
            WM_CTLCOLORBTN => return Some(dialog::brush(wparam as HDC, self.palette().bar)),
            _ => return None,
        }
        Some(1)
    }

    fn create(&self) {
        let (window, words) = (self.window.get(), strings());
        dialog::set_title(window, words.settings, self.look);
        let child = |class, text: &str, style: u32, id| {
            dialog::child(window, class, text, style, id, self.look)
        };
        // SAFETY: the structure is complete.
        unsafe {
            InitCommonControlsEx(&INITCOMMONCONTROLSEX {
                dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
                dwICC: ICC_BAR_CLASSES,
            });
        }
        let (button, label) = (w!("BUTTON"), w!("STATIC"));
        for (id, name) in TABS.into_iter().zip(tab_names()) {
            child(
                button,
                name,
                WS_TABSTOP | (BS_OWNERDRAW | BS_NOTIFY) as u32,
                id,
            );
        }
        for row in &ROWS {
            // Screen readers take the text before a control for its name.
            let one_line = SS_NOPREFIX | SS_CENTERIMAGE;
            child(
                label,
                (row.name)(words),
                one_line | SS_NOTIFY,
                row.id + NAME,
            );
            match row.kind {
                Kind::List => {
                    let style = WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
                    let list = child(w!("COMBOBOX"), "", style, row.id);
                    if self.look.dark && self.look.native {
                        // SAFETY: the strings are constants.
                        unsafe { SetWindowTheme(list, w!("DarkMode_CFD"), null_mut()) };
                    }
                    self.add_choices(row.id);
                }
                Kind::Slider(ref range) => {
                    child(
                        TRACKBAR_CLASSW,
                        "",
                        WS_TABSTOP | TBS_NOTICKS | TBS_FIXEDLENGTH,
                        row.id,
                    );
                    let (first, last) = (*range.start(), *range.end());
                    self.send(row.id, TBM_SETRANGEMIN, 0, first as LPARAM);
                    self.send(row.id, TBM_SETRANGEMAX, 0, last as LPARAM);
                    let page = ((last - first) / 10).max(2);
                    self.send(row.id, TBM_SETPAGESIZE, 0, page as LPARAM);
                    let style = match row.id {
                        BACKGROUND => SS_OWNERDRAW,
                        _ => one_line,
                    };
                    child(label, "", style, row.id + VALUE);
                }
                Kind::Check => {
                    // Windows would draw its text black on black.
                    let style = WS_TABSTOP | (BS_AUTOCHECKBOX | BS_NOTIFY) as u32;
                    child(button, "", style, row.id);
                }
            }
        }
        for (id, note) in NOTES.into_iter().zip(notes()) {
            child(label, note, SS_NOPREFIX, id);
        }
        for (line, (key, action)) in (0..).zip(words.keys) {
            child(label, key, SS_NOPREFIX, HOTKEY + line);
            child(label, action, SS_NOPREFIX, ACTION + line);
        }
        let file = file_note();
        let style = match file.1 {
            true => SS_NOPREFIX | SS_PATHELLIPSIS,
            false => SS_NOPREFIX,
        };
        child(label, &file.0, style, FILE);
        let push = WS_TABSTOP | BS_PUSHBUTTON as u32;
        child(button, words.reset_page, push, RESET);
        child(
            button,
            words.accept,
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            IDOK,
        );
        child(button, words.cancel, push, IDCANCEL);

        self.set_font();
        self.fill();
        let (width, height) = self.size();
        dialog::place(window, width, height);
        self.arrange();
        self.show_page(0);
        // SAFETY: the windows belong to this thread.
        unsafe {
            SendMessageW(window, DM_SETDEFID, IDOK as WPARAM, 0);
            SetFocus(self.control(TABS[0]));
        }
    }

    fn add_choices(&self, id: i32) {
        for choice in self.choices(id) {
            let choice = wide(&choice);
            self.send(id, CB_ADDSTRING, 0, choice.as_ptr() as LPARAM);
        }
    }

    /// The entries of a list.
    fn choices(&self, id: i32) -> Vec<String> {
        let words = strings();
        let own = |texts: &[&str]| texts.iter().map(|text| text.to_string()).collect();
        match id {
            ZOOM => {
                let name = |zoom: &Zoom| match zoom {
                    Zoom::Auto => words.zoom_auto.into(),
                    Zoom::Width => words.zoom_width.into(),
                    Zoom::Height => words.zoom_height.into(),
                    Zoom::Page => words.zoom_page.into(),
                    Zoom::Percent(percent) => format!("{percent}%"),
                };
                self.zooms.iter().map(name).collect()
            }
            LANGUAGE => {
                // Every entry is in its own language, so that users find theirs.
                let usual = lang::of_windows();
                let usual = format!("{} ({})", usual.strings.as_in_windows, usual.name);
                let names = LANGUAGES.iter().map(|language| language.name.to_string());
                [usual].into_iter().chain(names).collect()
            }
            SEQUENCE => own(&[words.in_ribbon, words.one_by_one]),
            COLUMNS => own(&[words.one_page, words.two_pages]),
            PANEL => own(&[
                words.no_panel,
                words.thumbnails,
                words.contents_panel,
                words.contents_or_thumbnails,
            ]),
            OPENING => own(&[
                words.usual_window,
                words.maximized_window,
                words.full_screen_window,
            ]),
            _ => {
                let usual = match self.usual_font.0.as_str() {
                    "" => words.as_in_windows.to_string(),
                    name => format!("{} ({name})", words.as_in_windows),
                };
                [usual].into_iter().chain(self.fonts.clone()).collect()
            }
        }
    }

    /// Shows the settings in the controls.
    fn fill(&self) {
        let new = self.new.borrow().clone();
        let zoom = self.zooms.iter().position(|zoom| *zoom == new.zoom);
        let panel = PANELS.iter().position(|(_, panel)| *panel == new.panel);
        let opening = OPENINGS
            .iter()
            .position(|(_, opening)| *opening == new.opening);
        let language = LANGUAGES
            .iter()
            .position(|language| Some(language.code) == new.language);
        let face = new.toc_font.as_deref();
        let face = face.and_then(|face| self.fonts.iter().position(|name| name == face));
        for (id, choice) in [
            (ZOOM, zoom.unwrap_or(0)),
            (SEQUENCE, usize::from(new.paged)),
            (COLUMNS, new.columns - 1),
            (PANEL, panel.unwrap_or(0)),
            (OPENING, opening.unwrap_or(0)),
            (LANGUAGE, language.map_or(0, |language| language + 1)),
            (FACE, face.map_or(0, |face| face + 1)),
        ] {
            self.send(id, CB_SETCURSEL, choice, 0);
        }
        for (id, position) in [
            (THUMBNAIL, new.thumbnails),
            (BACKGROUND, 255 - i32::from(self.backdrop_level())),
            (ICON, new.icons),
            (SIZE, new.toc_points.unwrap_or(self.usual_font.1)),
        ] {
            self.send(id, TBM_SETPOS, 1, position as LPARAM);
        }
        self.send(SUBPIXEL, BM_SETCHECK, new.subpixel.into(), 0);
        self.show_values();
    }

    fn backdrop_level(&self) -> u8 {
        let palette = self.palette();
        let palette = palette.with_backdrop(self.new.borrow().background);
        palette.backdrop_level()
    }

    /// Writes the numbers beside the sliders.
    fn show_values(&self) {
        for id in [THUMBNAIL, ICON, SIZE] {
            let mut text = self.send(id, TBM_GETPOS, 0, 0).to_string();
            if id == SIZE {
                text = format!("{text} {}", strings().points);
            }
            self.write(id + VALUE, &text);
        }
        gdi::redraw(self.control(BACKGROUND + VALUE));
    }

    fn command(&self, id: i32, event: u32) {
        if self.done.get() {
            return;
        }
        match (id, event) {
            (IDOK, _) => {
                let new = self.new.borrow().clone();
                with_view(self.frame, |view| view.apply(&new));
                if let Err(problem) = settings::save(&new) {
                    let (problem, title) = (wide(&problem), wide(strings().settings));
                    // SAFETY: the texts are zero-terminated.
                    unsafe {
                        MessageBoxW(
                            self.window.get(),
                            problem.as_ptr(),
                            title.as_ptr(),
                            MB_OK | MB_ICONWARNING,
                        );
                    }
                }
                self.end();
            }
            (IDCANCEL, _) => {
                with_view(self.frame, |view| view.apply(&self.old));
                self.end();
            }
            (RESET, BN_CLICKED) if self.page.get() != HOTKEYS => {
                let usual = Settings::default();
                let new = self.new.borrow().clone();
                self.new.replace(match self.page.get() {
                    0 => Settings {
                        zoom: usual.zoom,
                        paged: usual.paged,
                        columns: usual.columns,
                        panel: usual.panel,
                        opening: usual.opening,
                        ..new
                    },
                    _ => Settings {
                        zoom: new.zoom,
                        paged: new.paged,
                        columns: new.columns,
                        panel: new.panel,
                        opening: new.opening,
                        ..usual
                    },
                });
                self.preview();
                self.fill();
            }
            (SUBPIXEL, BN_CLICKED) => self.changed(id),
            (SUBPIXEL, BN_SETFOCUS | BN_KILLFOCUS) => gdi::redraw(self.window.get()),
            (id, STN_CLICKED) if id == SUBPIXEL + NAME => {
                let old = self.send(SUBPIXEL, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED;
                self.send(SUBPIXEL, BM_SETCHECK, usize::from(!old), 0);
                self.changed(SUBPIXEL);
            }
            (id, BN_CLICKED) if TABS.contains(&id) => {
                let page = TABS.iter().position(|&tab| tab == id);
                self.show_page(page.unwrap_or(0));
            }
            // Another language moves the lists, so it waits until this one is
            // closed. Which of the two messages comes last is not certain.
            (LANGUAGE, CBN_SELCHANGE | CBN_CLOSEUP) => {
                if self.send(id, CB_GETDROPPEDSTATE, 0, 0) == 0 {
                    self.changed(id);
                }
            }
            (id, CBN_SELCHANGE) if id < NAME * 2 => self.changed(id),
            _ => {}
        }
    }

    fn end(&self) {
        self.done.set(true);
        // SAFETY: the window belongs to this thread.
        unsafe { EndDialog(self.window.get(), 0) };
    }

    /// The user has moved something.
    fn changed(&self, id: i32) {
        let choice = || self.send(id, CB_GETCURSEL, 0, 0).max(0) as usize;
        let position = || self.send(id, TBM_GETPOS, 0, 0) as i32;
        let mut new = self.new.borrow().clone();
        match id {
            ZOOM => new.zoom = self.zooms[choice()],
            SEQUENCE => new.paged = choice() == 1,
            COLUMNS => new.columns = choice() + 1,
            PANEL => new.panel = PANELS[choice()].1,
            OPENING => new.opening = OPENINGS[choice()].1,
            LANGUAGE => {
                let language = choice().checked_sub(1);
                new.language = language.map(|language| LANGUAGES[language].code);
            }
            THUMBNAIL => new.thumbnails = position(),
            // White is on the left.
            BACKGROUND => new.background = Some((255 - position()).clamp(0, 255) as u8),
            ICON => new.icons = position(),
            FACE => new.toc_font = choice().checked_sub(1).map(|face| self.fonts[face].clone()),
            SIZE => new.toc_points = Some(position()),
            SUBPIXEL => new.subpixel = self.send(id, BM_GETCHECK, 0, 0) as u32 == BST_CHECKED,
            _ => return,
        }
        // A slider also tells when the user lets it go.
        if new != *self.new.borrow() {
            self.new.replace(new);
            self.preview();
            self.show_values();
        }
    }

    /// Shows the settings in the window of the plugin.
    fn preview(&self) {
        let (new, old) = (self.new.borrow().clone(), lang::chosen());
        with_view(self.frame, |view| view.apply(&new));
        if lang::chosen() != old {
            self.set_language();
        }
    }

    /// Takes over the texts of another language, and the size that they need.
    fn set_language(&self) {
        let (window, words) = (self.window.get(), strings());
        dialog::set_title(window, words.settings, self.look);
        for row in &ROWS {
            self.write(row.id + NAME, (row.name)(words));
            // The user is in the list of the languages, and it stays the same.
            if matches!(row.kind, Kind::List) && row.id != LANGUAGE {
                self.send(row.id, CB_RESETCONTENT, 0, 0);
                self.add_choices(row.id);
            }
        }
        for (id, text) in TABS.into_iter().zip(tab_names()) {
            self.write(id, text);
        }
        for (id, text) in NOTES.into_iter().zip(notes()) {
            self.write(id, text);
        }
        for (line, (key, action)) in (0..).zip(words.keys) {
            self.write(HOTKEY + line, key);
            self.write(ACTION + line, action);
        }
        for (id, text) in [
            (FILE, file_note().0.as_str()),
            (RESET, words.reset_page),
            (IDOK, words.accept),
            (IDCANCEL, words.cancel),
        ] {
            self.write(id, text);
        }
        self.fill();
        let (width, height) = self.size();
        dialog::resize(window, width, height);
        self.arrange();
        for id in TABS {
            gdi::redraw(self.control(id));
        }
    }

    fn show_page(&self, page: usize) {
        self.page.set(page);
        let show = |id: i32, on: bool| {
            // SAFETY: a wrong handle makes the call fail, nothing else.
            unsafe { ShowWindow(self.control(id), if on { SW_SHOWNA } else { SW_HIDE }) };
        };
        for row in &ROWS {
            for id in [row.id, row.id + NAME, row.id + VALUE] {
                show(id, row.page == page);
            }
        }
        for (number, id) in NOTES.into_iter().enumerate() {
            show(id, number == page);
        }
        for line in 0..KEYS as i32 {
            show(HOTKEY + line, page == HOTKEYS);
            show(ACTION + line, page == HOTKEYS);
        }
        show(RESET, page != HOTKEYS);
        show(FILE, page != HOTKEYS);
        for id in TABS {
            gdi::redraw(self.control(id));
        }
        gdi::redraw(self.window.get());
    }

    // Places.

    fn set_font(&self) {
        let font = self.font.borrow().handle() as usize;
        let rows = ROWS.iter();
        let rows = rows.flat_map(|row| [row.id, row.id + NAME, row.id + VALUE]);
        let others = [RESET, IDOK, IDCANCEL, FILE].into_iter().chain(NOTES);
        let keys = (0..KEYS as i32).flat_map(|line| [HOTKEY + line, ACTION + line]);
        for id in rows.chain(others).chain(TABS).chain(keys) {
            self.send(id, WM_SETFONT, font, 1);
        }
    }

    fn measure(&self, text: &str) -> i32 {
        self.font.borrow().measure(self.window.get(), text).0
    }

    /// One line of text.
    fn line(&self) -> i32 {
        self.font.borrow().measure(self.window.get(), "0").1
    }

    fn row_height(&self) -> i32 {
        match self.tight.get() {
            true => self.unit(26).max(self.line() + self.unit(8)),
            false => self.unit(34).max(self.line() + self.unit(14)),
        }
    }

    fn tab_height(&self) -> i32 {
        self.line() + self.unit(20)
    }

    fn button_height(&self) -> i32 {
        self.unit(26).max(self.line() + self.unit(10))
    }

    /// Height of the strip with the buttons.
    fn strip(&self) -> i32 {
        self.button_height() + self.unit(20)
    }

    fn button_width(&self, text: &str) -> i32 {
        (self.measure(text) + self.unit(24)).max(self.unit(88))
    }

    /// Widths of the names, the controls and the values.
    fn columns(&self) -> [i32; 3] {
        let names = ROWS.iter().filter(|row| !matches!(row.kind, Kind::Check));
        let names = names.map(|row| self.measure((row.name)(strings())));
        let values = [format!("000 {}", strings().points), "0000".into()];
        let values = values.iter().map(|value| self.measure(value));
        let values = values.max().unwrap_or(0) + self.unit(10);
        let lists = ROWS.iter().filter(|row| matches!(row.kind, Kind::List));
        let choices = lists.flat_map(|row| {
            // Names of fonts may be longer than the closed list.
            let some = if row.id == FACE { 1 } else { usize::MAX };
            self.choices(row.id).into_iter().take(some)
        });
        let choices = choices.map(|choice| self.measure(&choice)).max();
        // A list is as wide as a control and its value, and has an arrow.
        let list = choices.unwrap_or(0) + self.unit(36);
        [
            names.max().unwrap_or(0) + self.unit(16),
            self.unit(230).max(list - values),
            values,
        ]
    }

    fn width(&self) -> i32 {
        let words = strings();
        let buttons = [words.reset_page, words.accept, words.cancel];
        let buttons: i32 = buttons.iter().map(|text| self.button_width(text)).sum();
        let columns: i32 = self.columns().iter().sum();
        let tabs = tab_names().map(|name| self.tab_width(name));
        let tabs: i32 = tabs.iter().sum();
        let width = columns.max(buttons + self.unit(40)).max(tabs) + self.unit(32);
        if !self.tight.get() {
            return width;
        }
        // In a wider window fewer lines of the keys are broken.
        let widest = |texts: [&str; KEYS]| texts.map(|text| self.measure(text)).into_iter().max();
        let keys = widest(words.keys.map(|(key, _)| key)).unwrap_or(0) + self.unit(16);
        let actions = widest(words.keys.map(|(_, action)| action)).unwrap_or(0) + self.unit(8);
        let room = dialog::room(self.window.get()).0;
        width.max((keys + actions + self.unit(48)).min(room))
    }

    /// Height of a text that may take several lines.
    fn note_height(&self, text: &str) -> i32 {
        // Some room is left, because the lines may be broken elsewhere.
        let width = self.width() - self.unit(40);
        let (window, format) = (self.window.get(), DT_WORDBREAK | DT_NOPREFIX);
        let heights = self
            .font
            .borrow()
            .heights(window, [(text, width)].into_iter(), format);
        heights[0]
    }

    fn tab_width(&self, name: &str) -> i32 {
        self.measure(name) + self.unit(24)
    }

    /// The width of the keys, and the height of every line in their list.
    fn key_lines(&self) -> (i32, Vec<i32>) {
        let words = strings();
        let (whole, gap) = (self.width() - self.unit(32), self.unit(16));
        let keys = words.keys.iter().map(|(key, _)| self.measure(key));
        let first = (keys.max().unwrap_or(0) + self.unit(8)).min(whole * 9 / 20);
        // Some room is left, because the lines may be broken elsewhere.
        let (narrow, wide) = (first - self.unit(6), whole - first - gap - self.unit(6));
        let texts = words.keys.iter();
        let texts = texts.flat_map(|&(key, action)| [(key, narrow), (action, wide)]);
        let (window, format) = (self.window.get(), DT_WORDBREAK | DT_NOPREFIX);
        let heights = self.font.borrow().heights(window, texts, format);
        let (lines, _) = heights.as_chunks::<2>();
        (
            first,
            lines.iter().map(|line| line[0].max(line[1])).collect(),
        )
    }

    /// The space between the lines with the keys.
    fn key_gap(&self) -> i32 {
        self.unit(if self.tight.get() { 2 } else { 6 })
    }

    /// Where the text about the file starts, and its height.
    fn file_place(&self) -> (i32, i32) {
        let pages = notes();
        let pages = pages.iter().enumerate().map(|(page, note)| {
            let rows = ROWS.iter().filter(|row| row.page == page).count() as i32;
            rows * self.row_height() + self.note_height(note)
        });
        let top = self.tab_height() + self.unit(26) + pages.max().unwrap_or(0);
        let height = match file_note() {
            (_, true) => self.line(),
            (text, false) => self.note_height(&text),
        };
        (top, height)
    }

    /// The size of the window. Everything moves together if the screen is too low.
    fn size(&self) -> (i32, i32) {
        self.tight.set(false);
        let room = dialog::room(self.window.get()).1;
        self.tight.set(self.height() > room);
        (self.width(), self.height())
    }

    fn height(&self) -> i32 {
        let (top, height) = self.file_place();
        let keys: i32 = self
            .key_lines()
            .1
            .iter()
            .map(|line| line + self.key_gap())
            .sum();
        let keys = self.tab_height() + self.unit(12) + keys;
        keys.max(top + height) + self.unit(12) + self.strip()
    }

    /// Places what is in the window, on all pages.
    fn arrange(&self) {
        let area = gdi::client_rect(self.window.get());
        let (edge, line, row_height) = (self.unit(16), self.line(), self.row_height());
        let [names, controls, values] = self.columns();
        let controls = controls.max(area.right - 2 * edge - names - values);
        let place = |id: i32, left: i32, top: i32, width: i32, height: i32| {
            // SAFETY: a wrong handle makes the call fail, nothing else.
            unsafe { MoveWindow(self.control(id), left, top, width, height, 1) };
        };
        let mut left = edge - self.unit(12);
        for (id, name) in TABS.into_iter().zip(tab_names()) {
            let width = self.tab_width(name);
            place(id, left, 0, width, self.tab_height());
            left += width;
        }
        for (page, note) in notes().into_iter().enumerate() {
            let mut top = self.tab_height() + self.unit(8);
            for row in ROWS.iter().filter(|row| row.page == page) {
                let control = edge + names;
                match row.kind {
                    Kind::Check => {
                        let box_size = self.unit(16);
                        let gap = box_size + self.unit(6);
                        let width = self.measure((row.name)(strings())) + self.unit(6);
                        let above = (row_height - box_size) / 2;
                        place(row.id, edge, top + above, box_size, box_size);
                        place(row.id + NAME, edge + gap, top, width, row_height);
                    }
                    Kind::List => {
                        place(row.id + NAME, edge, top, names, row_height);
                        // The height counts for the open list.
                        let whole = controls + values;
                        place(row.id, control, top, whole, self.unit(320));
                        let mut list = RECT::default();
                        // SAFETY: the rectangle is writable.
                        unsafe { GetWindowRect(self.control(row.id), &mut list) };
                        let above = (row_height - (list.bottom - list.top)) / 2;
                        place(row.id, control, top + above, whole, self.unit(320));
                    }
                    Kind::Slider(_) => {
                        // The rail starts a little inside of its control.
                        let start = control - self.unit(6);
                        place(row.id + NAME, edge, top, start - edge, row_height);
                        let height = self.unit(24);
                        let above = (row_height - height) / 2;
                        let thumb = self.unit(20) as usize;
                        self.send(row.id, TBM_SETTHUMBLENGTH, thumb, 0);
                        place(row.id, start, top + above, controls + self.unit(6), height);
                        let gap = self.unit(10);
                        let value = control + controls + gap;
                        match row.id {
                            BACKGROUND => {
                                let size = line.max(self.unit(16));
                                let above = (row_height - size) / 2;
                                let width = values - gap;
                                place(row.id + VALUE, value, top + above, width, size);
                            }
                            _ => place(row.id + VALUE, value, top, values - gap, row_height),
                        }
                    }
                }
                top += row_height;
            }
            let width = area.right - 2 * edge;
            place(
                NOTES[page],
                edge,
                top + self.unit(4),
                width,
                self.note_height(note),
            );
        }
        let (first, lines) = self.key_lines();
        let mut top = self.tab_height() + self.unit(12);
        for (line, height) in (0..).zip(lines) {
            let left = edge + first + self.unit(16);
            place(HOTKEY + line, edge, top, first, height);
            place(ACTION + line, left, top, area.right - edge - left, height);
            top += height + self.key_gap();
        }
        let (_, height) = self.file_place();
        let top = area.bottom - self.strip() - self.unit(12) - height;
        place(FILE, edge, top, area.right - 2 * edge, height);

        let height = self.button_height();
        let top = area.bottom - self.strip() + (self.strip() - height) / 2;
        let words = strings();
        place(
            RESET,
            edge,
            top,
            self.button_width(words.reset_page),
            height,
        );
        let cancel = self.button_width(words.cancel);
        let accept = self.button_width(words.accept);
        let left = area.right - edge - cancel;
        place(IDCANCEL, left, top, cancel, height);
        place(IDOK, left - self.unit(8) - accept, top, accept, height);
        gdi::redraw(self.window.get());
    }

    // Drawing.

    fn paint(&self, dc: HDC) {
        let (palette, border) = (self.palette(), self.unit(1).max(1));
        let mut area = gdi::client_rect(self.window.get());
        area.bottom -= self.strip();
        gdi::fill(dc, area, palette.field);
        let line = RECT {
            top: self.tab_height() - border,
            bottom: self.tab_height(),
            ..area
        };
        gdi::fill(dc, line, palette.active);
        (area.top, area.bottom) = (area.bottom, area.bottom + self.strip());
        gdi::fill(dc, area, palette.bar);
        // The box has no text of its own that could show the focus.
        // SAFETY: no memory is involved.
        let (focus, state) = unsafe {
            let state = SendMessageW(self.window.get(), WM_QUERYUISTATE, 0, 0);
            (GetFocus(), state as u32)
        };
        let is_seen = self.page.get() == 1 && state & UISF_HIDEFOCUS == 0;
        if is_seen && focus == self.control(SUBPIXEL) {
            let row = ROWS.iter().filter(|row| row.page == 1).count() as i32 - 1;
            let (edge, height) = (self.unit(16), self.row_height());
            let top = self.tab_height() + self.unit(8) + row * height;
            let name = self.measure(strings().subpixel);
            let around = RECT {
                left: edge - self.unit(4),
                top: top + self.unit(5),
                right: edge + self.unit(32) + name,
                bottom: top + height - self.unit(5),
            };
            gdi::frame(dc, around, border, palette.border);
        }
    }

    fn paint_tab(&self, item: &DRAWITEMSTRUCT, page: usize) {
        let (dc, area, palette) = (item.hDC, item.rcItem, self.palette());
        let is_open = self.page.get() == page;
        gdi::fill(dc, area, palette.field);
        let line = RECT {
            top: area.bottom - self.unit(1).max(1),
            ..area
        };
        gdi::fill(dc, line, palette.active);
        if is_open {
            let below = RECT {
                left: area.left + self.unit(12),
                right: area.right - self.unit(12),
                top: area.bottom - self.unit(3).max(2),
                ..area
            };
            gdi::fill(dc, below, palette.accent);
        }
        let text = match is_open {
            true => palette.field_text,
            false => palette.muted,
        };
        let name = tab_names()[page];
        let format = DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX;
        let font = self.font.borrow();
        font.with(dc, || gdi::text(dc, area, name, format, text));
        if item.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
            let inside = RECT {
                left: area.left + self.unit(4),
                top: area.top + self.unit(5),
                right: area.right - self.unit(4),
                bottom: area.bottom - self.unit(6),
            };
            gdi::frame(dc, inside, self.unit(1).max(1), palette.border);
        }
    }

    /// The chosen grey, beside its slider.
    fn paint_backdrop(&self, item: &DRAWITEMSTRUCT) {
        let palette = self.palette();
        let chosen = palette.with_backdrop(self.new.borrow().background);
        gdi::fill(item.hDC, item.rcItem, chosen.backdrop);
        gdi::frame(item.hDC, item.rcItem, self.unit(1).max(1), palette.border);
    }
}

/// What is written on the tabs.
fn tab_names() -> [&'static str; 3] {
    let words = strings();
    [words.defaults, words.appearance, words.hotkeys]
}

/// The remarks below the settings. The page with the keys has none.
fn notes() -> [&'static str; 2] {
    [strings().defaults_note, strings().subpixel_note]
}

/// Where the settings are, and whether that is the name of a file.
fn file_note() -> (String, bool) {
    match settings::file() {
        Some(file) => (
            format!("{} {}", strings().settings_file, file.display()),
            true,
        ),
        None => (strings().no_settings_file.into(), false),
    }
}

// From winuser.h, which the bindings leave out or hide among others.

const SS_NOPREFIX: u32 = 0x0080;
const SS_NOTIFY: u32 = 0x0100;
const SS_CENTERIMAGE: u32 = 0x0200;
const SS_OWNERDRAW: u32 = 0x000D;
const SS_PATHELLIPSIS: u32 = 0x8000;
const STN_CLICKED: u32 = 0;
const TBM_GETPOS: u32 = WM_USER;
