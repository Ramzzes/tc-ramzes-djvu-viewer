//! State and behaviour of one plugin window: position, zoom, and what to ask
//! of the workers. The window procedures are in `window.rs`.

use std::cell::{Cell, OnceCell, RefCell};
use std::ops::Range;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, HDC, ScreenToClient,
};
use windows_sys::Win32::UI::Controls::SetWindowTheme;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_ADD,
    VK_BACK, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F3, VK_F11, VK_HOME, VK_LEFT, VK_NEXT,
    VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT,
    VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWLP_USERDATA, GetParent, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HWND_TOP,
    IDC_ARROW, IDC_HAND, IDC_IBEAM, KillTimer, MoveWindow, PostMessageW, SCROLLBAR_COMMAND,
    SM_CYHSCROLL, SPI_GETWHEELSCROLLLINES, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetTimer, SetWindowPos, SetWindowTextW, SystemParametersInfoW, WHEEL_DELTA, WM_COMMAND,
    WM_TIMER,
};
use windows_sys::w;

use crate::dialog::Look;
use crate::document::Document;
use crate::gdi::{self, Font, Palette, wide};
use crate::info::{self, Section};
use crate::lang::{self, strings};
use crate::layout::{Anchor, Arrangement, Layout, Strip, Zoom, zoom_step};
use crate::links::{self, Link, Target};
use crate::menu::{self, Action, Menu, Place};
use crate::module::Classes;
use crate::print::{self, Printing};
use crate::scale::Smoothing;
use crate::screen::{self, Cloak};
use crate::scroll::{self, Move};
use crate::search::{Number, Query, Search, Step};
use crate::settings::{self, Opening, Settings};
use crate::side::{Panel, Side};
use crate::text::{self, Area, Selection, Word};
use crate::toolbar::{Bar, Command, State};
use crate::window::{
    DOCUMENT, LEAVING_TIMER, OPENING_TIMER, PROGRAM, SCREEN_TIMER, SELECT_TIMER, SETTINGS, Start,
    WATCH_TIMER, WM_INFO, WM_MENU, WM_PRINTING, WM_SEARCH, WM_WORKER, request_later,
};
use crate::worker::{Contents, Renderer, Status, Wanted};
use crate::{clipboard, guard};

/// Bits of `ShowFlags` in the WLX interface.
const LCP_FIT_TO_WINDOW: i32 = 2;
const LCP_DARK_MODE: i32 = 128;
const LCP_DARK_MODE_NATIVE: i32 = 256;
/// Tells Lister which percentage to show in its menu bar.
const ITM_PERCENT: usize = 0xFFFE;

const PAPER: u32 = 0xFF_FFFF;
const INK: u32 = 0;
/// What a search has found, and the match that the window has gone to.
const MATCH: u32 = 0x00_FFFF;
const THIS_MATCH: u32 = 0x00_A0FF;
/// Text that the user has selected, and a link under the mouse.
const SELECTED: u32 = 0xFF_D0A0;
const LINK: u32 = 0xF0_FFD0;

/// How many places the "back" button knows.
const MAX_SPOTS: usize = 100;

/// How long the window of Lister may stay out of sight while it is being opened.
const OPENING_PATIENCE: Duration = Duration::from_millis(500);
/// The same if it does not get the keyboard.
const QUICK_VIEW_PATIENCE: Duration = Duration::from_millis(80);

/// How long Lister waits for its search. After that the search goes on alone.
const SEARCH_PATIENCE: Duration = Duration::from_secs(1);

/// State of one window. Reached through `GWLP_USERDATA` of the frame, always by
/// shared reference, because window messages can be nested.
pub struct View {
    frame: HWND,
    name: String,
    renderer: Result<Renderer, String>,
    children: OnceCell<Children>,
    dpi: Cell<u32>,
    flags: Cell<i32>,
    settings: RefCell<Settings>,
    smoothing: Cell<Smoothing>,
    /// What to do with the window of Lister when it is there.
    opening: Cell<Option<Starting>>,
    cloak: RefCell<Option<Cloak>>,
    /// Whether the document has been seen to be ready.
    started: Cell<bool>,
    zoom: Cell<Zoom>,
    /// Pages side by side, 1 or 2.
    columns: Cell<usize>,
    /// Whether the window shows one row of pages at a time, not the ribbon.
    paged: Cell<bool>,
    /// Quarter turns clockwise, for all pages.
    turns: Cell<u8>,
    layout: RefCell<Option<Rc<Layout>>>,
    /// Position of the window over the ribbon of pages.
    scroll: Cell<(i32, i32)>,
    /// The horizontal scroll bar as it was seen last.
    scroll_bar_height: Cell<i32>,
    page: Cell<usize>,
    /// Which way the reader goes, to render that side first.
    forward: Cell<bool>,
    /// Strips of pages and of thumbnails that were not ready at the last
    /// repaint.
    missing: Cell<(usize, usize)>,
    /// Movement of the wheel that has not zoomed or turned the page yet.
    wheel: Cell<i32>,
    /// The start of the movement while the page is dragged with the mouse.
    drag: Cell<Option<Drag>>,
    percent: Cell<Option<i32>>,
    /// Whether `WATCH_TIMER` runs.
    watching: Cell<bool>,
    /// Distance of the mouse from the border of the side panel, while the user
    /// moves it.
    border: Cell<Option<i32>>,
    search: RefCell<Option<Search>>,
    /// The match that the window has gone to.
    found: Cell<Option<Number>>,
    /// A step to the next match (or to the one before it, if `false`) that
    /// waits for the search.
    pending: Cell<Option<bool>>,
    /// A search that waits for the document.
    asked: RefCell<Option<(Query, bool)>>,
    /// Whether the mouse selects text instead of moving the pages.
    selecting: Cell<bool>,
    selection: Cell<Option<Selection>>,
    words: Recent<Word>,
    links: Recent<Link>,
    /// The page and the number of the link under the mouse.
    hovered: Cell<Option<(usize, usize)>>,
    /// Places to go back to, and those to go forward to.
    history: RefCell<[Vec<Spot>; 2]>,
    printing: RefCell<Option<Printing>>,
    /// Whether Lister fills the screen, or `None` if it cannot. Then the toolbar
    /// is hidden until the mouse comes to the upper edge.
    full_screen: Cell<Option<bool>>,
    bar_hidden: Cell<bool>,
    /// Whether the menu is open.
    in_menu: Cell<bool>,
    /// How many rows of the frame are above the screen.
    above: Cell<i32>,
    /// Where the remark on the printing is, which can be clicked.
    note: Cell<RECT>,
    _classes: Classes,
}

/// What is known while Lister is being started.
#[derive(Clone, Copy)]
struct Starting {
    opening: Opening,
    /// Since when the window of Lister is there.
    since: Option<Instant>,
    /// Whether Lister knows what to do.
    is_sent: bool,
}

/// The movement of the mouse with the left button down.
#[derive(Clone, Copy)]
struct Drag {
    /// Where the mouse and the window over the pages were at the start.
    mouse: (i32, i32),
    scroll: (i32, i32),
    /// Whether the mouse has moved so far that it is not a click.
    moved: bool,
    /// The page and the word where the selection starts, if text is selected.
    word: Option<(usize, usize)>,
    /// Where the mouse is.
    last: (i32, i32),
}

/// A place in the document, for the "back" button.
#[derive(Clone, Copy)]
struct Spot {
    page: usize,
    /// The upper left corner of the window.
    corner: Anchor,
}

/// What is known about the pages that have been needed last.
struct Recent<T>(RefCell<Vec<(usize, Rc<[T]>)>>);

impl<T> Recent<T> {
    const LIMIT: usize = 16;

    fn get(&self, page: usize, read: impl FnOnce() -> Vec<T>) -> Rc<[T]> {
        let mut pages = self.0.borrow_mut();
        let old = pages.iter().position(|(number, _)| *number == page);
        let known = match old {
            Some(index) => pages.remove(index).1,
            None => read().into(),
        };
        if pages.len() >= Self::LIMIT {
            pages.remove(0);
        }
        pages.push((page, known.clone()));
        known
    }
}

struct Children {
    bar: Bar,
    side: Side,
    canvas: HWND,
}

/// Calls `action` with the state of a frame window, if it still has one.
pub fn with_view<T>(frame: HWND, action: impl FnOnce(&View) -> T) -> Option<T> {
    // SAFETY: the value is null or the pointer stored on WM_NCCREATE, which
    // stays valid until WM_NCDESTROY clears it. Only this thread uses it.
    unsafe {
        let view = GetWindowLongPtrW(frame, GWLP_USERDATA) as *const View;
        view.as_ref().map(action)
    }
}

pub fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: no memory is involved.
    unsafe { GetKeyState(key.into()) < 0 }
}

impl View {
    pub fn new(frame: HWND, start: Start, dpi: u32) -> Self {
        let Start {
            path,
            flags,
            classes,
        } = start;
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = name.to_string_lossy().into_owned();
        let handle = frame as isize;
        let renderer = Renderer::start(path, move || {
            // SAFETY: called only until the view is dropped on WM_NCDESTROY, so
            // the window still exists.
            unsafe { PostMessageW(handle as HWND, WM_WORKER, 0, 0) };
        });
        let settings = settings::load();
        lang::choose(settings.language);
        Self {
            frame,
            name,
            renderer: renderer.map_err(|error| format!("{}: {error}", strings().no_thread)),
            children: OnceCell::new(),
            dpi: Cell::new(dpi),
            flags: Cell::new(flags),
            smoothing: Cell::new(smoothing(&settings)),
            opening: Cell::new(None),
            cloak: RefCell::default(),
            started: Cell::new(false),
            zoom: Cell::new(settings.zoom),
            columns: Cell::new(settings.columns),
            paged: Cell::new(settings.paged),
            settings: RefCell::new(settings),
            turns: Cell::new(0),
            layout: RefCell::default(),
            scroll: Cell::default(),
            // SAFETY: no memory is involved.
            scroll_bar_height: Cell::new(unsafe { GetSystemMetrics(SM_CYHSCROLL) }),
            page: Cell::new(0),
            forward: Cell::new(true),
            missing: Cell::default(),
            wheel: Cell::new(0),
            drag: Cell::new(None),
            percent: Cell::new(None),
            watching: Cell::new(false),
            border: Cell::new(None),
            search: RefCell::default(),
            found: Cell::new(None),
            pending: Cell::new(None),
            asked: RefCell::default(),
            selecting: Cell::new(false),
            selection: Cell::new(None),
            words: Recent(RefCell::default()),
            links: Recent(RefCell::default()),
            hovered: Cell::new(None),
            history: RefCell::default(),
            printing: RefCell::default(),
            full_screen: Cell::new(None),
            bar_hidden: Cell::new(false),
            in_menu: Cell::new(false),
            above: Cell::new(0),
            note: Cell::default(),
            _classes: classes,
        }
    }

    /// Takes over the child windows, which are created after the view.
    pub fn attach(&self, bar: Bar, side: Side, canvas: HWND) {
        let settings = self.settings.borrow().clone();
        bar.set_icons(settings.icons);
        side.set_thumbnails(settings.thumbnails);
        side.set_toc_font(settings.toc_font.as_deref(), settings.toc_points);
        let _ = self.children.set(Children { bar, side, canvas });
        self.apply_theme();
        self.check_screen();
        self.arrange();
        self.update();
        // Lister shows its window when the plugin has returned.
        if settings.opening != Opening::Usual && screen::is_starting(self.frame) {
            self.opening.set(Some(Starting {
                opening: settings.opening,
                since: None,
                is_sent: false,
            }));
            self.cloak.replace(Cloak::new(self.frame));
            // SAFETY: the timer belongs to the frame and dies with it.
            unsafe { SetTimer(self.frame, OPENING_TIMER, 10, None) };
            self.look_again();
        }
    }

    /// Calls `open_window` before the next picture.
    fn look_again(&self) {
        // SAFETY: no memory is involved.
        unsafe { PostMessageW(self.frame, WM_TIMER, OPENING_TIMER, 0) };
    }

    /// Runs while Lister is being started. Its window is seen only when it is as
    /// the user has chosen, with the page in it.
    pub fn open_window(&self) {
        let Some(mut start) = self.opening.get() else {
            return;
        };
        if screen::is_starting(self.frame) {
            return;
        }
        let waited = start.since.get_or_insert_with(Instant::now).elapsed();
        if !start.is_sent && screen::is_active(self.frame) {
            screen::open(self.frame, start.opening);
            start.is_sent = true;
            // After what Lister has been told.
            self.look_again();
        } else if start.is_sent {
            let is_open = screen::is_open(self.frame, start.opening);
            if is_open {
                self.request();
            }
            let has_page = match self.status() {
                Status::Failed(_) => true,
                Status::Ready(_) => self.layout().is_some() && self.count_missing().0 == 0,
                _ => false,
            };
            if is_open && has_page || waited > OPENING_PATIENCE {
                return self.show_window();
            }
        } else if waited > OPENING_PATIENCE {
            return self.show_window();
        } else if waited > QUICK_VIEW_PATIENCE {
            // Another window has the keyboard, probably on purpose.
            self.cloak.take();
        }
        self.opening.set(Some(start));
    }

    fn show_window(&self) {
        self.opening.set(None);
        // SAFETY: the timer belongs to the frame.
        unsafe { KillTimer(self.frame, OPENING_TIMER) };
        if screen::state(self.frame) != Some(true) {
            screen::forget_automatic(self.frame);
        }
        self.cloak.take();
    }

    /// Esc, which Lister gets as well. It leaves the full screen, but if the user
    /// has never been out of there, that means to close the window.
    pub fn escape(&self) {
        let is_full = screen::state(self.frame) == Some(true);
        if is_full && is_down(VK_ESCAPE) && screen::is_automatic(self.frame) {
            self.leave();
        }
    }

    fn leave(&self) {
        screen::forget_automatic(self.frame);
        screen::close(self.frame);
        // SAFETY: the timer belongs to the frame and dies with it.
        unsafe { SetTimer(self.frame, LEAVING_TIMER, 1000, None) };
    }

    /// Lister has not been closed.
    pub fn stay(&self) {
        // SAFETY: the timer belongs to the frame.
        unsafe { KillTimer(self.frame, LEAVING_TIMER) };
        screen::reveal(self.frame);
    }

    pub fn bar(&self) -> Option<&Bar> {
        self.children.get().map(|children| &children.bar)
    }

    pub fn side(&self) -> Option<&Side> {
        self.children.get().map(|children| &children.side)
    }

    pub fn renderer(&self) -> Option<&Renderer> {
        self.renderer.as_ref().ok()
    }

    /// Null while the window is being created.
    pub fn canvas(&self) -> HWND {
        self.children
            .get()
            .map_or(null_mut(), |children| children.canvas)
    }

    pub fn palette(&self) -> Palette {
        let palette = Palette::new(self.flags.get() & LCP_DARK_MODE != 0);
        palette.with_backdrop(self.settings.borrow().background)
    }

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// Shows how other settings look. How documents open concerns only the next
    /// ones.
    pub fn apply(&self, new: &Settings) {
        let old = self.settings.replace(new.clone());
        self.smoothing.set(smoothing(new));
        let (Some(bar), Some(side)) = (self.bar(), self.side()) else {
            return;
        };
        lang::choose(new.language);
        if old.language != new.language {
            bar.set_language();
            self.update();
        }
        let other_icons = old.icons != new.icons;
        if other_icons {
            bar.set_icons(new.icons);
        }
        // The user may have moved the border of the panel.
        let other_thumbnails = old.thumbnails != new.thumbnails;
        if other_thumbnails {
            side.set_thumbnails(new.thumbnails);
        }
        let font = |settings: &Settings| (settings.toc_font.clone(), settings.toc_points);
        let other_font = font(&old) != font(new);
        if other_font {
            side.set_toc_font(new.toc_font.as_deref(), new.toc_points);
        }
        if other_icons || other_thumbnails {
            self.arrange();
        }
        if other_thumbnails || other_font {
            self.side_resized();
        }
        if old.subpixel != new.subpixel {
            self.lay_out((0, 0));
            self.request();
            self.update();
        }
        side.redraw();
        gdi::redraw(self.canvas());
    }

    fn unit(&self, length: i32) -> i32 {
        length * self.dpi.get() as i32 / 96
    }

    /// Gives the keyboard to the frame. The other windows never keep it, except
    /// the fields of the toolbar.
    pub fn take_focus(&self) {
        // SAFETY: the window belongs to this thread.
        unsafe { SetFocus(self.frame) };
    }

    /// Places the child windows in the frame.
    pub fn arrange(&self) {
        let Some(Children { bar, side, canvas }) = self.children.get() else {
            return;
        };
        let area = gdi::client_rect(self.frame);
        let above = self.above.get().min(area.bottom);
        let height = bar.height().min(area.bottom - above);
        // On a full screen the toolbar comes and goes over the pages, which
        // stay where they are.
        let top = match self.full_screen.get() {
            Some(true) => above,
            _ => above + height,
        };
        let width = side.width(area.right);
        let left = if width > 0 { width + self.unit(5) } else { 0 };
        // SAFETY: the windows belong to this thread.
        unsafe {
            let show = match self.bar_hidden.get() {
                true => SWP_HIDEWINDOW,
                false => SWP_SHOWWINDOW,
            };
            let flags = show | SWP_NOACTIVATE;
            SetWindowPos(bar.window(), HWND_TOP, 0, above, area.right, height, flags);
        }
        if width > 0 {
            side.place(RECT {
                right: width,
                top,
                ..area
            });
        }
        // SAFETY: as above.
        unsafe {
            MoveWindow(
                *canvas,
                left,
                top,
                (area.right - left).max(0),
                area.bottom - top,
                1,
            )
        };
        gdi::redraw(self.frame);
    }

    /// Looks whether Lister fills the screen, and whether the toolbar has to be
    /// seen. Returns whether anything is different from before.
    pub fn check_screen(&self) -> bool {
        let full = screen::state(self.frame);
        let above = match full {
            Some(true) => screen::rows_above(self.frame),
            _ => 0,
        };
        let was_full = self.full_screen.replace(full);
        if was_full == Some(true) && full == Some(false) && screen::is_automatic(self.frame) {
            // Esc has gone to Lister alone, or the user has left in another way.
            match is_down(VK_ESCAPE) {
                true => self.leave(),
                false => screen::forget_automatic(self.frame),
            }
        }
        let same = self.above.replace(above) == above && was_full == full;
        if let Some(bar) = self.bar() {
            bar.set_full_screen(full);
        }
        // SAFETY: the timer belongs to the frame and dies with it.
        match (was_full == Some(true), full == Some(true)) {
            (false, true) => _ = unsafe { SetTimer(self.frame, SCREEN_TIMER, 100, None) },
            (true, false) => _ = unsafe { KillTimer(self.frame, SCREEN_TIMER) },
            _ => {}
        }
        let hidden = full == Some(true) && !self.needs_bar();
        self.bar_hidden.replace(hidden) != hidden || !same
    }

    /// Whether the full screen has to show the toolbar.
    fn needs_bar(&self) -> bool {
        let Some(bar) = self.bar() else {
            return false;
        };
        if bar.is_in_use() {
            return true;
        }
        let hidden = self.bar_hidden.get();
        if self.drag.get().is_some() || self.border.get().is_some() || self.in_menu.get() {
            return !hidden;
        }
        let (x, y) = screen::mouse(self.frame);
        let height = match hidden {
            true => 2,
            false => bar.height() + self.unit(4),
        };
        let above = self.above.get();
        (0..gdi::client_rect(self.frame).right).contains(&x)
            && (above - 1..above + height).contains(&y)
    }

    /// The toolbar, to give the keyboard to one of its fields.
    fn bar_in_sight(&self) -> Option<&Bar> {
        if self.bar_hidden.replace(false) {
            self.arrange();
        }
        self.bar()
    }

    pub fn can_fill_screen(&self) -> bool {
        self.full_screen.get().is_some()
    }

    /// Shows a panel beside the pages, or hides it if it is shown.
    fn toggle(&self, panel: Panel) {
        let (Some(side), Some(contents)) = (self.side(), self.contents()) else {
            return;
        };
        let shown = side.shown() == Some(panel);
        if panel == Panel::Outline && contents.outline.is_empty() {
            return;
        }
        side.show((!shown).then_some(panel), &contents.outline);
        self.arrange();
        side.lay_out(&contents.sheets, self.turns.get());
        side.follow(self.page.get());
        self.request();
        self.update();
    }

    /// The side panel has another size.
    pub fn side_resized(&self) {
        if let (Some(side), Some(contents)) = (self.side(), self.contents()) {
            side.lay_out(&contents.sheets, self.turns.get());
            request_later(self.frame);
        }
    }

    /// Whether the mouse can move the border of the side panel. Only that part
    /// of the frame is not covered by other windows.
    pub fn has_border(&self) -> bool {
        self.side().is_some_and(|side| side.shown().is_some())
    }

    pub fn border_start(&self, mouse: i32) {
        if let Some(side) = self.side() {
            let width = side.width(gdi::client_rect(self.frame).right);
            self.border.set(Some(mouse - width));
        }
    }

    pub fn border_move(&self, mouse: i32) {
        if let (Some(distance), Some(side)) = (self.border.get(), self.side()) {
            side.set_width(mouse - distance);
            self.arrange();
        }
    }

    pub fn border_end(&self) {
        self.border.set(None);
    }

    pub fn dpi(&self) -> u32 {
        self.dpi.get()
    }

    /// The window has moved to a screen with another scale.
    pub fn set_dpi(&self, dpi: u32) {
        if self.dpi.replace(dpi) == dpi {
            return;
        }
        if let Some(bar) = self.bar() {
            bar.set_dpi(dpi);
        }
        if let Some(side) = self.side() {
            side.set_dpi(dpi);
        }
        self.arrange();
        self.side_resized();
        self.resized();
        self.request();
    }

    /// Handles changes in the menu of Lister.
    pub fn set_flags(&self, flags: i32) {
        let changed = self.flags.replace(flags) ^ flags;
        if changed & (LCP_DARK_MODE | LCP_DARK_MODE_NATIVE) != 0 {
            self.apply_theme();
        }
        if changed & LCP_FIT_TO_WINDOW != 0 {
            self.command(match flags & LCP_FIT_TO_WINDOW {
                0 => Command::Ribbon,
                _ => Command::WholePage,
            });
        }
        self.update();
    }

    /// Makes the scroll bars dark or light. The rest is drawn by the plugin.
    fn apply_theme(&self) {
        let dark = self.flags.get() & LCP_DARK_MODE != 0;
        let native = self.flags.get() & LCP_DARK_MODE_NATIVE != 0;
        let theme = match dark && native {
            true => w!("DarkMode_Explorer"),
            false => w!("Explorer"),
        };
        // SAFETY: the strings are constants.
        unsafe { SetWindowTheme(self.canvas(), theme, null()) };
        if let Some(bar) = self.bar() {
            bar.redraw();
        }
        if let Some(side) = self.side() {
            side.set_theme(dark, native);
        }
        gdi::redraw(self.frame);
    }

    fn status(&self) -> Status {
        match &self.renderer {
            Ok(renderer) => renderer.status(),
            Err(error) => Status::Failed(error.clone()),
        }
    }

    fn contents(&self) -> Option<Arc<Contents>> {
        match self.status() {
            Status::Ready(contents) => Some(contents),
            _ => None,
        }
    }

    /// The layout is replaced and never changed, so a copy of the pointer stays
    /// valid through nested messages.
    fn layout(&self) -> Option<Rc<Layout>> {
        self.layout.borrow().clone()
    }

    fn window_size(&self) -> (i32, i32) {
        let area = gdi::client_rect(self.canvas());
        (area.right, area.bottom)
    }

    /// Height of the window over the pages together with its horizontal scroll
    /// bar, and that of the bar, whether it is there or not.
    fn full_height(&self) -> (i32, i32) {
        let mut area = RECT::default();
        // SAFETY: `area` is writable.
        unsafe { GetWindowRect(self.canvas(), &mut area) };
        let full = area.bottom - area.top;
        // Its height can depend on the screen, so it is remembered.
        match full - self.window_size().1 {
            0 => {}
            bar => self.scroll_bar_height.set(bar),
        }
        (full, self.scroll_bar_height.get())
    }

    /// Computes the layout again. The page under `point` of the window stays
    /// there.
    fn lay_out(&self, point: (i32, i32)) {
        let Some(contents) = self.contents() else {
            return;
        };
        let size = self.window_size();
        if size.0 <= 0 || size.1 <= 0 {
            // Minimized: keep the position until the window is back.
            return;
        }
        let (full, bar) = self.full_height();
        let layout = Layout::with_bar(
            &contents.sheets,
            Arrangement {
                zoom: self.zoom.get(),
                turns: self.turns.get(),
                columns: self.columns.get(),
                paged: self.paged.get(),
                window: size,
                margin: self.unit(8),
                gap: self.unit(8),
                dpi: self.dpi.get(),
                smoothing: self.smoothing.get(),
            },
            full,
            bar,
        );
        let scroll = match self.layout() {
            Some(old) => {
                let (x, y) = self.scroll.get();
                let anchor = old.anchor((x + point.0, y + point.1));
                let (x, y) = layout.position(anchor);
                (x - point.0, y - point.1)
            }
            None => ((layout.width - size.0) / 2, 0),
        };
        // One page at a time: another size does not turn the page.
        let page = layout.is_paged().then_some(self.page.get());
        let scroll = layout.clamp(scroll, page);
        let page = page.unwrap_or_else(|| self.page_seen(&layout, scroll.1));
        self.scroll.set(scroll);
        self.layout.replace(Some(Rc::new(layout)));
        self.set_page(page);
        self.show_scroll_bars();
    }

    /// The page to name when the window is at `top`. Of pages side by side, it
    /// is the one that has been chosen.
    fn page_seen(&self, layout: &Layout, top: i32) -> usize {
        let (page, row) = (self.page.get(), layout.row(layout.current(top)));
        if row.contains(&page) { page } else { row.start }
    }

    fn set_page(&self, page: usize) {
        if self.page.replace(page) != page
            && let Some(side) = self.side()
        {
            side.follow(page);
            side.redraw();
        }
    }

    /// The current page and those beside it.
    pub fn current_pages(&self) -> Range<usize> {
        let layout = self.layout();
        layout.map_or(0..0, |layout| layout.row(self.page.get()))
    }

    /// The window has another size. The strips are asked for a little later,
    /// see `RESIZE_TIMER`.
    pub fn resized(&self) {
        let first = self.layout().is_none();
        self.lay_out((0, 0));
        if first {
            self.request();
        }
        self.update();
    }

    /// Something is ready.
    pub fn worker_done(&self) {
        let contents = self.contents();
        if contents.is_some() && !self.started.replace(true) {
            let has_outline = contents.is_some_and(|contents| !contents.outline.is_empty());
            let panel = self.settings.borrow().panel.choose(has_outline);
            let side = self.side().filter(|side| side.shown().is_none());
            if let (Some(panel), Some(_)) = (panel, side) {
                self.toggle(panel);
            }
        }
        if self.layout().is_none() {
            self.lay_out((0, 0));
            self.request();
            self.update();
        } else if self.count_missing() != self.missing.get() {
            self.update();
        }
        if self.layout().is_some()
            && let Some((query, forward)) = self.asked.take()
        {
            self.find(query, forward, Duration::ZERO);
        }
    }

    /// `point` is a place in the window that should not move, the middle if it
    /// is not given.
    pub fn set_zoom(&self, zoom: Zoom, point: Option<(i32, i32)>) {
        let (width, height) = self.window_size();
        self.zoom.set(zoom);
        self.lay_out(point.unwrap_or((width / 2, height / 2)));
        self.request();
        self.update();
    }

    fn change_zoom(&self, up: bool, point: Option<(i32, i32)>) {
        if let Some(percent) = self.page_percent() {
            self.set_zoom(Zoom::Percent(zoom_step(percent, up)), point);
        }
    }

    /// Size of the current page in percent of the paper.
    fn page_percent(&self) -> Option<f64> {
        Some(self.layout()?.place(self.page.get()).percent)
    }

    /// Moves the window over the pages. `page` is the page to name in the
    /// toolbar, by default the one that is seen most.
    fn scroll_to(&self, position: (i32, i32), page: Option<usize>) {
        let Some(layout) = self.layout() else {
            return;
        };
        let (old, new) = (self.scroll.get(), layout.clamp(position, page));
        let page = match page {
            Some(page) => page,
            None if new.1 == old.1 => self.page.get(),
            None => self.page_seen(&layout, new.1),
        };
        if (new, page) == (old, self.page.get()) {
            return;
        }
        if new.1 != old.1 {
            self.forward.set(new.1 > old.1);
        }
        self.scroll.set(new);
        self.set_page(page);
        self.show_scroll_bars();
        self.request();
        self.update();
        // The link may no longer be under the mouse.
        if self.hovered.get().is_some() {
            self.hover(Some(self.mouse()));
        }
    }

    /// Scrolls, and turns the page at its end if the window shows one page at a
    /// time.
    fn scroll_by(&self, x: i32, y: i32) {
        let (Some(layout), page) = (self.layout(), self.page.get()) else {
            return;
        };
        let (old_x, old_y) = self.scroll.get();
        if y != 0 && layout.is_at_edge(old_y, page, y > 0) {
            return self.turn(y > 0);
        }
        let position = (old_x.saturating_add(x), old_y.saturating_add(y));
        self.scroll_to(position, layout.is_paged().then_some(page));
    }

    /// Goes on reading on the next page, or at the end of the previous one.
    fn turn(&self, forward: bool) {
        if let Some(layout) = self.layout() {
            let page = layout.beside(self.page.get(), forward);
            if !layout.row(page).contains(&self.page.get()) {
                let y = match forward {
                    true => layout.top_of(page),
                    false => layout.end_of(page),
                };
                self.scroll_to((self.scroll.get().0, y), Some(page));
            }
        }
    }

    /// Shows a page from its top, or the last one if there is no such page.
    pub fn go_to(&self, page: usize) {
        if let (Some(layout), Some(contents)) = (self.layout(), self.contents()) {
            let page = page.min(contents.sheets.len() - 1);
            self.scroll_to((self.scroll.get().0, layout.top_of(page)), Some(page));
        }
    }

    fn go_by(&self, forward: bool) {
        if let Some(layout) = self.layout() {
            let (old, new) = (self.page.get(), layout.beside(self.page.get(), forward));
            match forward && layout.row(new).contains(&old) {
                true => self.scroll_to((self.scroll.get().0, layout.end_of(old)), Some(old)),
                false => self.go_to(new),
            }
        }
    }

    /// One screen up or down, with a little overlap.
    fn scroll_screen(&self, forward: bool) {
        let overlap = match self.zoom.get() {
            // Exactly the next page.
            Zoom::Height => self.unit(8),
            _ => self.unit(48),
        };
        let step = (self.window_size().1 - overlap).max(self.unit(16));
        self.scroll_by(0, if forward { step } else { -step });
    }

    /// Changes the way the pages follow each other.
    fn set_mode(&self, zoom: Zoom, paged: bool, columns: usize) {
        let page = self.page.get();
        let same = self.paged.replace(paged) == paged;
        self.columns.set(columns);
        self.zoom.set(zoom);
        self.lay_out((0, 0));
        if !same || paged {
            self.go_to(page);
        }
        self.request();
        self.update();
    }

    pub fn command(&self, command: Command) {
        match command {
            Command::First => self.jump(0),
            Command::Previous => self.go_by(false),
            Command::Next => self.go_by(true),
            Command::Last => self.jump(usize::MAX),
            Command::Back => self.travel(false),
            Command::Forward => self.travel(true),
            Command::TurnLeft => self.turn_pages(3),
            Command::TurnRight => self.turn_pages(1),
            Command::Select => self.set_selecting(!self.selecting.get()),
            Command::ZoomOut => self.change_zoom(false, None),
            Command::ZoomIn => self.change_zoom(true, None),
            Command::Actual => self.set_zoom(Zoom::Percent(100.0), None),
            Command::Width => self.set_zoom(Zoom::Width, None),
            Command::Height => {
                let page = self.page.get();
                self.set_mode(Zoom::Height, self.paged.get(), self.columns.get());
                self.go_to(page);
            }
            Command::WholePage => self.set_mode(Zoom::Page, true, self.columns.get()),
            Command::Ribbon => {
                let zoom = match self.zoom.get() {
                    Zoom::Page => Zoom::Auto,
                    zoom => zoom,
                };
                self.set_mode(zoom, false, self.columns.get());
            }
            Command::Pair => {
                self.set_mode(self.zoom.get(), self.paged.get(), 3 - self.columns.get());
            }
            Command::Thumbnails => self.toggle(Panel::Thumbnails),
            Command::Outline => self.toggle(Panel::Outline),
            // Later, because these windows handle messages.
            // SAFETY: no memory is involved.
            Command::Info => _ = unsafe { PostMessageW(self.frame, WM_INFO, DOCUMENT, 0) },
            // SAFETY: as above.
            Command::About => _ = unsafe { PostMessageW(self.frame, WM_INFO, PROGRAM, 0) },
            // SAFETY: as above.
            Command::Settings => _ = unsafe { PostMessageW(self.frame, WM_INFO, SETTINGS, 0) },
            Command::FullScreen => screen::toggle(self.frame),
            // SAFETY: as above.
            Command::More => _ = unsafe { PostMessageW(self.frame, WM_MENU, 0, 0) },
            Command::FindNext => self.find_typed(true),
            Command::FindPrevious => self.find_typed(false),
        }
    }

    /// The menu, before it opens. `point` is on the screen, by default it opens
    /// from the last button of the toolbar.
    pub fn menu(&self, point: Option<POINT>) -> Option<(Menu, Place)> {
        let bar = self.bar()?;
        let place = match point {
            Some(point) => Place::At(point),
            None => Place::LeftOf(bar.menu_corner()?),
        };
        let menu = Menu::new(|action| match action {
            Action::Copy => menu::Look {
                enabled: self.selection.get().is_some(),
                checked: false,
            },
            Action::SelectAll => menu::Look {
                enabled: self.has_text(),
                checked: false,
            },
            Action::Button(command) => bar.look(command),
        })?;
        self.in_menu.set(true);
        Some((menu, place))
    }

    /// The menu is closed, maybe without a choice.
    pub fn menu_closed(&self, action: Option<Action>) {
        self.in_menu.set(false);
        match action {
            Some(Action::Copy) => _ = self.copy(),
            Some(Action::SelectAll) => _ = self.select_all(),
            Some(Action::Button(command)) => self.command(command),
            None => {}
        }
    }

    /// Where the menu opens that was asked for with a key.
    pub fn menu_point(&self) -> POINT {
        let mut point = POINT {
            x: self.unit(8),
            y: self.unit(8),
        };
        // SAFETY: `point` is writable.
        unsafe { ClientToScreen(self.canvas(), &mut point) };
        point
    }

    /// Returns whether the key means something here.
    pub fn key(&self, key: VIRTUAL_KEY) -> bool {
        const G: VIRTUAL_KEY = b'G' as u16;
        // For programs that do not take these for commands of their own.
        const F: VIRTUAL_KEY = b'F' as u16;
        const C: VIRTUAL_KEY = b'C' as u16;
        const A: VIRTUAL_KEY = b'A' as u16;
        if is_down(VK_CONTROL) {
            match key {
                VK_NEXT => self.go_by(true),
                VK_PRIOR => self.go_by(false),
                VK_HOME => self.command(Command::First),
                VK_END => self.command(Command::Last),
                VK_ADD | VK_OEM_PLUS => self.command(Command::ZoomIn),
                VK_SUBTRACT | VK_OEM_MINUS => self.command(Command::ZoomOut),
                G => {
                    if let Some(bar) = self.bar_in_sight() {
                        bar.edit_page_number();
                    }
                }
                C => return self.copy(),
                A => return self.select_all(),
                F => return self.bar_in_sight().is_some_and(Bar::edit_search),
                _ => return false,
            }
            return true;
        }
        let line = self.unit(48);
        let wide = self.layout().is_some_and(|layout| layout.is_wide());
        match key {
            VK_NEXT | VK_SPACE => self.scroll_screen(true),
            VK_PRIOR | VK_BACK => self.scroll_screen(false),
            VK_DOWN => self.scroll_by(0, line),
            VK_UP => self.scroll_by(0, -line),
            VK_RIGHT if wide => self.scroll_by(line, 0),
            VK_LEFT if wide => self.scroll_by(-line, 0),
            VK_RIGHT => self.go_by(true),
            VK_LEFT => self.go_by(false),
            VK_HOME => self.command(Command::First),
            // The very end, not the top of the last page.
            VK_END => self.jumping(|| self.scroll_to((self.scroll.get().0, i32::MAX), None)),
            VK_ADD | VK_OEM_PLUS => self.command(Command::ZoomIn),
            VK_SUBTRACT | VK_OEM_MINUS => self.command(Command::ZoomOut),
            VK_F11 if self.can_fill_screen() => self.command(Command::FullScreen),
            VK_F3 if self.search.borrow().is_some() => self.find_typed(!is_down(VK_SHIFT)),
            _ => return false,
        }
        true
    }

    /// A key together with Alt.
    pub fn alt_key(&self, key: VIRTUAL_KEY) -> bool {
        match key {
            VK_LEFT => self.travel(false),
            VK_RIGHT => self.travel(true),
            VK_RETURN if self.can_fill_screen() => self.command(Command::FullScreen),
            _ => return false,
        }
        true
    }

    /// The wheel: scrolls, sideways with Shift, and zooms with Ctrl.
    pub fn wheel(&self, wparam: WPARAM, lparam: LPARAM, sideways: bool) {
        const MK_SHIFT: usize = 4;
        const MK_CONTROL: usize = 8;
        let delta = i32::from((wparam >> 16) as u16 as i16);
        let notch = WHEEL_DELTA as i32;
        let mouse = crate::point_of(lparam);
        if wparam & MK_CONTROL != 0 {
            let mut point = POINT {
                x: mouse.0,
                y: mouse.1,
            };
            // SAFETY: `point` is writable.
            unsafe { ScreenToClient(self.canvas(), &mut point) };
            for _ in 0..self.notches(delta) {
                self.change_zoom(delta > 0, Some((point.x, point.y)));
            }
            return;
        }
        let mut lines = 3u32;
        // SAFETY: the setting is one 32-bit number.
        unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0) };
        // More lines than fit mean a whole screen.
        let screen = self.window_size().1.max(1);
        let step = i32::try_from(lines)
            .unwrap_or(i32::MAX)
            .saturating_mul(self.unit(36));
        let distance = step.min(screen) * delta / notch;
        if sideways || wparam & MK_SHIFT != 0 {
            return self.scroll_by(if sideways { distance } else { -distance }, 0);
        }
        if self.side().is_some_and(|side| side.wheel(mouse, -distance)) {
            self.request();
            return self.update();
        }
        let (Some(layout), y) = (self.layout(), self.scroll.get().1) else {
            return;
        };
        if layout.is_at_edge(y, self.page.get(), delta < 0) {
            // Touch pads send many small steps, which must not turn many pages.
            for _ in 0..self.notches(delta) {
                self.turn(delta < 0);
            }
        } else {
            self.wheel.set(0);
            self.scroll_by(0, -distance);
        }
    }

    /// Adds a movement of the wheel to those before it. Returns how many whole
    /// steps they make.
    fn notches(&self, delta: i32) -> i32 {
        let notch = WHEEL_DELTA as i32;
        let old = self.wheel.get();
        let total = if old.signum() == -delta.signum() {
            delta
        } else {
            old + delta
        };
        self.wheel.set(total % notch);
        (total / notch).abs()
    }

    /// WM_VSCROLL and WM_HSCROLL.
    pub fn scroll_bar(&self, vertical: bool, action: SCROLLBAR_COMMAND) {
        let (x, y) = self.scroll.get();
        let (width, height) = self.window_size();
        let screen = if vertical { height } else { width };
        let action = scroll::read(self.canvas(), vertical, action, self.unit(48), screen);
        match (action, vertical) {
            (Some(Move::By(distance)), true) => self.scroll_by(0, distance),
            (Some(Move::By(distance)), false) => self.scroll_by(distance, 0),
            (Some(Move::To(y)), true) => self.scroll_to((x, y), None),
            (Some(Move::To(x)), false) => self.scroll_to((x, y), Some(self.page.get())),
            (None, _) => {}
        }
    }

    /// `lc_setpercent`: a position chosen in the menu of Lister.
    pub fn go_to_percent(&self, percent: i32) {
        if let Some(layout) = self.layout() {
            let (_, last) = layout.clamp((0, i32::MAX), None);
            let y = i64::from(last) * i64::from(percent.clamp(0, 100)) / 100;
            self.jumping(|| self.scroll_to((self.scroll.get().0, y as i32), None));
        }
    }

    /// Turns all pages by quarter turns clockwise.
    fn turn_pages(&self, turns: u8) {
        let page = self.page.get();
        self.turns.set((self.turns.get() + turns) % 4);
        self.lay_out((0, 0));
        self.go_to(page);
        if let (Some(side), Some(contents)) = (self.side(), self.contents()) {
            side.lay_out(&contents.sheets, self.turns.get());
            side.follow(page);
        }
        self.request();
        self.update();
    }

    // The way back.

    fn spot(&self) -> Option<Spot> {
        let layout = self.layout()?;
        Some(Spot {
            page: self.page.get(),
            corner: layout.anchor(self.scroll.get()),
        })
    }

    /// Remembers the present place if `action` goes to another one.
    fn jumping(&self, action: impl FnOnce()) {
        let place = || (self.scroll.get(), self.page.get());
        let (spot, old) = (self.spot(), place());
        action();
        if let Some(spot) = spot.filter(|_| place() != old) {
            let mut history = self.history.borrow_mut();
            let [back, forward] = &mut *history;
            back.push(spot);
            if back.len() > MAX_SPOTS {
                back.remove(0);
            }
            forward.clear();
            drop(history);
            self.update();
        }
    }

    pub fn jump(&self, page: usize) {
        self.jumping(|| self.go_to(page));
    }

    /// Goes back to where the last jump was made, or forward again.
    pub fn travel(&self, forward: bool) {
        let (from, to) = (usize::from(forward), usize::from(!forward));
        let (Some(layout), Some(here)) = (self.layout(), self.spot()) else {
            return;
        };
        let Some(spot) = self.history.borrow_mut()[from].pop() else {
            return;
        };
        self.history.borrow_mut()[to].push(here);
        self.scroll_to(layout.position(spot.corner), Some(spot.page));
        self.update();
    }

    // The mouse over the pages.

    fn document(&self) -> Option<Arc<Document>> {
        self.renderer()?.document()
    }

    fn has_text(&self) -> bool {
        self.contents().is_some_and(|contents| contents.has_text)
    }

    fn words(&self, page: usize) -> Rc<[Word]> {
        self.words.get(page, || {
            let document = self.document();
            let page = document
                .as_deref()
                .and_then(|document| document.page(page).ok());
            guard(Vec::new(), || page.map_or(Vec::new(), text::words))
        })
    }

    fn links(&self, page: usize) -> Rc<[Link]> {
        self.links.get(page, || {
            let (Some(document), Some(contents)) = (self.document(), self.contents()) else {
                return Vec::new();
            };
            guard(Vec::new(), || match document.page(page) {
                Ok(own) => links::read(own, page, &contents.names),
                Err(_) => Vec::new(),
            })
        })
    }

    /// The page at a point of the window, or the nearest one, and the point as
    /// a part of the page before the user has turned it.
    fn locate(&self, (x, y): (i32, i32)) -> Option<(usize, (f32, f32))> {
        let layout = self.layout()?;
        let scroll = self.scroll.get();
        let (x, mut y) = (x + scroll.0, y + scroll.1);
        if layout.is_paged() {
            // The other rows are not seen.
            let place = layout.place(self.page.get());
            y = y.clamp(place.top, place.top + place.height - 1);
        }
        let page = layout.page_at((x, y));
        let place = layout.place(page);
        let part = |offset: i32, side: i32| offset as f32 / side.max(1) as f32;
        let point = (
            part(x - place.left, place.width),
            part(y - place.top, place.height),
        );
        Some((page, text::turn_point(point, 4 - self.turns.get())))
    }

    /// The word at a point of the window or the nearest one, with its page.
    fn word_at(&self, point: (i32, i32)) -> Option<(usize, usize)> {
        let (page, point) = self.locate(point)?;
        let place = self.layout()?.place(page);
        let size = match self.turns.get() % 2 {
            0 => (place.width, place.height),
            _ => (place.height, place.width),
        };
        let size = (size.0 as f32, size.1 as f32);
        Some((page, text::nearest(&self.words(page), point, size)?))
    }

    fn link_at(&self, point: (i32, i32)) -> Option<(usize, usize)> {
        let (page, point) = self.locate(point)?;
        let links = self.links(page);
        // The last one lies on top.
        Some((page, links.iter().rposition(|link| link.contains(point))?))
    }

    fn is_on_note(&self, (x, y): (i32, i32)) -> bool {
        let note = self.note.get();
        (note.left..note.right).contains(&x) && (note.top..note.bottom).contains(&y)
    }

    /// Where the mouse is in the window over the pages.
    fn mouse(&self) -> (i32, i32) {
        screen::mouse(self.canvas())
    }

    /// The cursor for the place where the mouse is.
    pub fn cursor(&self) -> *const u16 {
        let point = self.mouse();
        if self.is_on_note(point) || self.link_at(point).is_some() {
            IDC_HAND
        } else if self.selecting.get() {
            IDC_IBEAM
        } else {
            IDC_ARROW
        }
    }

    /// The mouse is over the pages, or has left them.
    pub fn hover(&self, point: Option<(i32, i32)>) {
        let link = point.and_then(|point| self.link_at(point));
        if self.hovered.replace(link) != link {
            gdi::redraw(self.canvas());
        }
        if link.is_some() {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.canvas(),
                dwHoverTime: 0,
            };
            // SAFETY: the structure is complete.
            unsafe { TrackMouseEvent(&mut track) };
        }
    }

    pub fn drag_start(&self, mouse: (i32, i32)) {
        let word = self.selecting.get().then(|| self.word_at(mouse));
        self.drag.set(Some(Drag {
            mouse,
            scroll: self.scroll.get(),
            moved: false,
            word: word.flatten(),
            last: mouse,
        }));
    }

    pub fn drag_move(&self, mouse: (i32, i32)) {
        let Some(mut drag) = self.drag.get() else {
            return self.hover(Some(mouse));
        };
        let way = (drag.mouse.0 - mouse.0, drag.mouse.1 - mouse.1);
        if !drag.moved && way.0.abs().max(way.1.abs()) < self.unit(4) {
            return;
        }
        drag.moved = true;
        drag.last = mouse;
        self.drag.set(Some(drag));
        if drag.word.is_some() {
            return self.select_to(mouse);
        }
        let paged = self.paged.get();
        let position = (drag.scroll.0 + way.0, drag.scroll.1 + way.1);
        self.scroll_to(position, paged.then_some(self.page.get()));
    }

    pub fn drag_end(&self) {
        self.drag.set(None);
        // SAFETY: the timer belongs to the frame.
        unsafe { KillTimer(self.frame, SELECT_TIMER) };
    }

    /// The button has gone up. If the mouse has not moved, that was a click.
    pub fn click(&self, point: (i32, i32)) {
        if self.drag.get().is_none_or(|drag| drag.moved) {
            return;
        }
        if self.is_on_note(point) {
            return self.stop_printing();
        }
        if let Some((page, number)) = self.link_at(point) {
            let target = self.links(page)[number].target.clone();
            self.hovered.set(None);
            return match target {
                Target::Page(page) => self.jump(page),
                Target::Web(address) => links::open(self.frame, &address),
            };
        }
        if self.selection.take().is_some() {
            gdi::redraw(self.canvas());
        }
    }

    // Selected text.

    fn set_selecting(&self, on: bool) {
        self.selecting.set(on && self.has_text());
        self.update();
    }

    /// Selects from where the button went down to this point.
    fn select_to(&self, point: (i32, i32)) {
        let (width, height) = self.window_size();
        let inside = (point.0.clamp(0, width - 1), point.1.clamp(0, height - 1));
        let anchor = self.drag.get().and_then(|drag| drag.word);
        if let (Some(anchor), Some(focus)) = (anchor, self.word_at(inside)) {
            self.selection.set(Some(Selection { anchor, focus }));
            gdi::redraw(self.canvas());
        }
        // SAFETY: the timer belongs to the frame and dies with it.
        unsafe {
            match inside == point {
                true => _ = KillTimer(self.frame, SELECT_TIMER),
                false => _ = SetTimer(self.frame, SELECT_TIMER, 50, None),
            }
        }
    }

    /// Scrolls while the mouse is held outside of the window.
    pub fn select_on(&self) {
        let Some(drag) = self.drag.get().filter(|drag| drag.word.is_some()) else {
            return;
        };
        let (width, height) = self.window_size();
        let way = |place: i32, side: i32| match place {
            place if place < 0 => -self.unit(24),
            place if place >= side => self.unit(24),
            _ => 0,
        };
        let (x, y) = self.scroll.get();
        let position = (x + way(drag.last.0, width), y + way(drag.last.1, height));
        let paged = self.paged.get();
        self.scroll_to(position, paged.then_some(self.page.get()));
        self.select_to(drag.last);
    }

    pub fn select_all(&self) -> bool {
        let has_text = self.has_text();
        if has_text {
            self.selection.set(Some(Selection::ALL));
            gdi::redraw(self.canvas());
        }
        has_text
    }

    /// Puts the selected text on the clipboard. Returns whether there is any.
    pub fn copy(&self) -> bool {
        let (Some(selection), Some(contents)) = (self.selection.get(), self.contents()) else {
            return false;
        };
        let mut all = String::new();
        for page in selection.pages(contents.sheets.len()) {
            let words = self.words(page);
            let chosen = &words[selection.on_page(page, words.len())];
            if !chosen.is_empty() {
                if !all.is_empty() {
                    all += "\r\n";
                }
                all += &text::copy(chosen);
            }
        }
        !all.is_empty() && clipboard::put(self.frame, &all)
    }

    /// What to tell about the document and its page on the screen.
    pub fn info(&self) -> Option<Vec<Section>> {
        let (document, contents) = (self.document()?, self.contents()?);
        let (page, outline) = (self.page.get(), contents.outline.len());
        let sections = guard(Vec::new(), || {
            info::read(&document, &self.name, page, outline, &contents.names)
        });
        Some(sections)
    }

    /// How windows over this one look.
    pub fn look(&self) -> Look {
        Look {
            dark: self.flags.get() & LCP_DARK_MODE != 0,
            native: self.flags.get() & LCP_DARK_MODE_NATIVE != 0,
            dpi: self.dpi.get(),
        }
    }

    // Printing.

    /// What to print. `None` while there is no document.
    pub fn print_request(&self) -> Option<print::Request> {
        self.contents()?;
        Some(print::Request {
            document: self.document()?,
            title: self.name.clone(),
            current: self.page.get(),
            turns: self.turns.get(),
        })
    }

    pub fn print(&self, request: print::Request, job: print::Job, margins: RECT) {
        let handle = self.frame as isize;
        let printing = Printing::start(request, job, margins, move || {
            // SAFETY: called only until the view is dropped, so the window
            // still exists.
            unsafe { PostMessageW(handle as HWND, WM_PRINTING, 0, 0) };
        });
        self.printing.replace(printing.ok());
        gdi::redraw(self.canvas());
    }

    /// The printing has gone on.
    pub fn print_news(&self) {
        let status = self.printing.borrow().as_ref().map(Printing::status);
        if status == Some(print::Status::Done) {
            self.printing.replace(None);
        }
        gdi::redraw(self.canvas());
    }

    /// A click on the remark: cancels the printing, or accepts its error.
    fn stop_printing(&self) {
        if let Some(printing) = self.printing.take() {
            printing.cancel();
        }
        gdi::redraw(self.canvas());
    }

    fn printing_text(&self) -> Option<String> {
        let text = strings();
        match self.printing.borrow().as_ref()?.status() {
            print::Status::Page(page, pages) => Some(format!(
                "{} {page} / {pages}: {}",
                text.printing, text.cancel_printing
            )),
            print::Status::Failed(message) => Some(format!("{}: {message}", text.print_failed)),
            print::Status::Done => None,
        }
    }

    fn show_scroll_bars(&self) {
        let Some(layout) = self.layout() else {
            return;
        };
        let (canvas, (width, height)) = (self.canvas(), self.window_size());
        let (x, y) = self.scroll.get();
        // The second one can resize the window, which nests here.
        scroll::show(canvas, true, layout.height, height, y);
        scroll::show(canvas, false, layout.width, width, x);
    }

    /// Strips between two heights, relative to the window in screens.
    fn strips(&self, layout: &Layout, screens: Range<i32>) -> Vec<Strip> {
        let height = self.window_size().1;
        let row = |screen: i32| self.scroll.get().1.saturating_add(height * screen);
        layout.strips(row(screens.start)..row(screens.end))
    }

    /// Asks for what is seen, then for a screen ahead and a screen behind.
    pub fn request(&self) {
        let (Ok(renderer), Some(layout)) = (&self.renderer, self.layout()) else {
            return;
        };
        let (width, height) = self.window_size();
        if width <= 0 || height <= 0 {
            // Nothing to see, for example in a minimized window.
            return renderer.want(Wanted::default());
        }
        let ahead = match self.forward.get() {
            true => [1..2, -1..0],
            false => [-1..0, 1..2],
        };
        let ahead = ahead.into_iter();
        renderer.want(Wanted {
            visible: self.strips(&layout, 0..1),
            thumbnails: self.side().map_or(Vec::new(), Side::strips),
            ahead: ahead
                .flat_map(|screens| self.strips(&layout, screens))
                .collect(),
        });
    }

    fn count_missing(&self) -> (usize, usize) {
        let (Ok(renderer), Some(layout)) = (&self.renderer, self.layout()) else {
            return (0, 0);
        };
        let thumbnails = self.side().map_or(Vec::new(), Side::strips);
        (
            renderer.missing(&self.strips(&layout, 0..1)),
            renderer.missing(&thumbnails),
        )
    }

    fn problem(&self) -> Option<Result<String, String>> {
        self.renderer.as_ref().ok()?.problem(self.page.get())
    }

    /// Shows the present state in all windows and in Lister.
    pub fn update(&self) {
        let missing = self.count_missing();
        let is_missing = missing != (0, 0);
        let thumbnails_changed = self.missing.replace(missing).1 != missing.1;
        let status = self.status();
        let text = match (&status, self.layout()) {
            (Status::Failed(message), _) => format!("error: {message}"),
            (Status::Ready(contents), Some(layout)) => {
                let (page, pages) = (self.page.get(), contents.sheets.len());
                let percent = layout.place(page).percent.round() as u32;
                let found = self.found_text();
                self.show_percent(&layout);
                let mut text = format!("{}/{pages} {percent}%", page + 1);
                if !found.is_empty() {
                    text += &format!(", {found}");
                }
                if let Some(Ok(problem) | Err(problem)) = self.problem() {
                    text += &format!(", damaged: {problem}");
                }
                if self.is_slow(page) {
                    text += ", slow";
                }
                if is_missing {
                    text += "…";
                }
                self.show_state(&layout, contents, percent, found);
                text
            }
            _ => "…".into(),
        };
        self.watch(is_missing);
        // For screen readers and for the test host, in any language.
        let text = wide(&format!("{} - {text}", self.name));
        // SAFETY: the text is zero-terminated.
        unsafe { SetWindowTextW(self.frame, text.as_ptr()) };
        gdi::redraw(self.canvas());
        if let Some(side) = self.side().filter(|_| thumbnails_changed) {
            side.redraw();
        }
    }

    /// While something is missing, looks every second whether it takes too
    /// long.
    fn watch(&self, on: bool) {
        if self.watching.replace(on) == on {
            return;
        }
        // SAFETY: the timer belongs to the frame and dies with it.
        unsafe {
            match on {
                true => _ = SetTimer(self.frame, WATCH_TIMER, 1000, None),
                false => _ = KillTimer(self.frame, WATCH_TIMER),
            }
        }
    }

    /// Runs every second while something is missing.
    pub fn still_waiting(&self) {
        if let Ok(renderer) = &self.renderer {
            renderer.relieve();
        }
        self.update();
    }

    /// Whether the page takes long and is still not there.
    fn is_slow(&self, page: usize) -> bool {
        let renderer = self.renderer.as_ref();
        self.missing.get().0 > 0 && renderer.is_ok_and(|renderer| renderer.is_slow(page))
    }

    fn show_state(&self, layout: &Layout, contents: &Contents, percent: u32, found: String) {
        let (_, top) = self.scroll.get();
        let (_, last) = layout.clamp((0, i32::MAX), None);
        let zoom = match self.zoom.get() {
            Zoom::Width => Some(Command::Width),
            Zoom::Height => Some(Command::Height),
            _ if percent == 100 => Some(Command::Actual),
            // The page is wider than the window and has been reduced to fit.
            Zoom::Auto => Some(Command::Width),
            Zoom::Page | Zoom::Percent(_) => None,
        };
        let mode = match self.paged.get() {
            true => Command::WholePage,
            false => Command::Ribbon,
        };
        let pair = (self.columns.get() == 2).then_some(Command::Pair);
        let side = self.side().and_then(Side::shown).map(|panel| match panel {
            Panel::Thumbnails => Command::Thumbnails,
            Panel::Outline => Command::Outline,
        });
        let select = self.selecting.get().then_some(Command::Select);
        let history = self
            .history
            .borrow()
            .each_ref()
            .map(|spots| !spots.is_empty());
        if let Some(bar) = self.bar() {
            bar.set_state(State {
                page: self.page.get() + 1,
                pages: contents.sheets.len(),
                percent,
                active: [zoom, Some(mode), pair, side, select]
                    .into_iter()
                    .flatten()
                    .collect(),
                at_start: top == 0,
                at_end: top == last,
                has_text: contents.has_text,
                has_outline: !contents.outline.is_empty(),
                can_go_back: history[0],
                can_go_forward: history[1],
                found,
            });
        }
    }

    /// A remark on the current page, or else on the document.
    fn note(&self, contents: &Contents) -> Option<String> {
        let page = self.page.get();
        // Without a picture, the page itself says that it takes long.
        let any = Strip {
            page,
            turns: self.turns.get(),
            size: (0, 0),
            top: 0,
            rows: 0,
            smoothing: self.smoothing.get(),
        };
        let has_picture = |renderer: &Renderer| !renderer.get_other_size(any).is_empty();
        let is_slow = self.is_slow(page) && self.renderer().is_some_and(has_picture);
        if let Some((page, number)) = self.hovered.get() {
            return match &self.links(page).get(number)?.target {
                Target::Page(page) => Some(format!("{} {}", strings().go_to_page, page + 1)),
                Target::Web(address) => Some(address.clone()),
            };
        }
        match self.problem() {
            Some(Ok(problem)) => Some(format!("{}: {problem}", strings().damaged)),
            // The reason stands on the page.
            Some(Err(_)) => None,
            None if is_slow => Some(strings().slow_note.into()),
            None => contents.note.clone(),
        }
    }

    // Search.

    /// Enter in the search field, and the buttons beside it.
    pub fn find_typed(&self, forward: bool) {
        let Some(bar) = self.bar() else {
            return;
        };
        let text = bar.search_text().trim().to_string();
        if text.is_empty() {
            self.stop_search();
            bar.edit_search();
            return;
        }
        // The search of Lister may have had options.
        let old = self.search.borrow().as_ref().map(|old| old.query.clone());
        let query = old.filter(|old| old.text == text).unwrap_or(Query {
            text,
            ..Query::default()
        });
        self.find(query, forward, Duration::ZERO);
    }

    /// The search of Lister. Returns `false` if there is nothing to be found.
    pub fn find_for_lister(&self, query: Query, forward: bool, first: bool) -> bool {
        if query.text.trim().is_empty() {
            return false;
        }
        if first {
            self.stop_search();
        }
        if let Some(bar) = self.bar() {
            bar.set_search_text(query.text.trim());
        }
        let query = Query {
            text: query.text.trim().into(),
            ..query
        };
        self.find(query, forward, SEARCH_PATIENCE)
    }

    /// Goes to the next match, or to the one before. Starts another search if
    /// the query is not the same as before. Returns `false` if there is nothing
    /// to be found.
    fn find(&self, query: Query, forward: bool, patience: Duration) -> bool {
        let contents = match self.status() {
            Status::Ready(contents) => contents,
            Status::Opening => {
                self.asked.replace(Some((query, forward)));
                return true;
            }
            Status::Failed(_) => return false,
        };
        let document = self.renderer().and_then(Renderer::document);
        let Some(document) = document.filter(|_| contents.has_text) else {
            return false;
        };
        let same = |old: &Search| old.query == query;
        if !self.search.borrow().as_ref().is_some_and(same) {
            self.stop_search();
            let handle = self.frame as isize;
            let search = Search::start(document, query, self.page.get(), move || {
                // SAFETY: a wrong handle makes the call fail, nothing else.
                unsafe { PostMessageW(handle as HWND, WM_SEARCH, 0, 0) };
            });
            let Ok(search) = search else {
                return false;
            };
            self.search.replace(Some(search));
        }
        if let Some(search) = &*self.search.borrow() {
            let (page, number) = self.search_from();
            search.wait(patience, |matches| {
                matches.step(page, number, forward) != Step::Wait
            });
        }
        let step = self.step(forward);
        self.update();
        step != Step::Nothing
    }

    /// Where the next step of the search starts.
    fn search_from(&self) -> (usize, Option<usize>) {
        match self.found.get() {
            Some((page, number)) => (page, Some(number)),
            None => (self.page.get(), None),
        }
    }

    fn step(&self, forward: bool) -> Step {
        let (page, number) = self.search_from();
        let step = match &*self.search.borrow() {
            Some(search) => search.matches().step(page, number, forward),
            None => Step::Nothing,
        };
        self.pending.set((step == Step::Wait).then_some(forward));
        if let Step::Found(number) = step {
            match self.found.replace(Some(number)) {
                Some(_) => self.show_match(number),
                // The way back leads to where the search was started.
                None => self.jumping(|| self.show_match(number)),
            }
        }
        step
    }

    /// The search has found something or is done.
    pub fn search_news(&self) {
        if let Some(forward) = self.pending.get() {
            self.step(forward);
        }
        self.update();
    }

    /// Forgets the search and its marks.
    pub fn stop_search(&self) {
        let old = self.search.replace(None);
        self.found.set(None);
        self.pending.set(None);
        self.asked.replace(None);
        if old.is_some() {
            self.update();
        }
    }

    /// How far the search is, for the toolbar.
    fn found_text(&self) -> String {
        let search = self.search.borrow();
        let Some(search) = &*search else {
            return String::new();
        };
        let matches = search.matches();
        let more = if matches.done { "" } else { "…" };
        match self.found.get() {
            Some(number) => format!("{} / {}{more}", matches.position(number), matches.total),
            None if matches.done => strings().not_found.into(),
            None => more.into(),
        }
    }

    /// Brings a match into sight.
    fn show_match(&self, (page, number): Number) {
        let areas = match &*self.search.borrow() {
            Some(search) => search.matches().on_page(page)[number].areas.clone(),
            None => return,
        };
        let Some(layout) = self.layout() else {
            return;
        };
        let place = layout.place(page);
        let (width, height) = self.window_size();
        let (x, y) = self.scroll.get();
        let areas = areas.iter().map(|&area| {
            let area = text::turn(area, self.turns.get());
            let area = area_of(area, (place.width, place.height));
            (
                place.left + area.left..place.left + area.right,
                place.top + area.top..place.top + area.bottom,
            )
        });
        let all = areas.reduce(|one, other| {
            let join = |one: Range<i32>, other: Range<i32>| {
                one.start.min(other.start)..one.end.max(other.end)
            };
            (join(one.0, other.0), join(one.1, other.1))
        });
        let Some((across, down)) = all else {
            // The document does not say where its words are.
            if !self.current_pages().contains(&page) {
                self.go_to(page);
            }
            return;
        };
        let near = self.unit(24);
        let inside = |part: &Range<i32>, start: i32, length: i32| {
            part.start >= start + near && part.end <= start + length - near
        };
        let turn = layout.is_paged() && !self.current_pages().contains(&page);
        let new_x = match inside(&across, x, width) {
            true => x,
            false => (across.start + across.end - width) / 2,
        };
        let new_y = match inside(&down, y, height) && !turn {
            true => y,
            // A little above the middle.
            false => (down.start + down.end) / 2 - height * 2 / 5,
        };
        self.scroll_to((new_x, new_y), Some(page));
    }

    /// Tells Lister the position in the document.
    fn show_percent(&self, layout: &Layout) {
        let (_, last) = layout.clamp((0, i32::MAX), None);
        let percent = match last {
            0 => 100,
            last => (i64::from(self.scroll.get().1) * 100 / i64::from(last)) as i32,
        };
        if self.percent.replace(Some(percent)) != Some(percent) {
            let value = percent as usize | ITM_PERCENT << 16;
            // SAFETY: the parent is the window of Lister.
            unsafe {
                PostMessageW(
                    GetParent(self.frame),
                    WM_COMMAND,
                    value,
                    self.frame as LPARAM,
                )
            };
        }
    }

    /// The border of the side panel, everything else is covered.
    pub fn paint_frame(&self, dc: HDC) {
        gdi::fill(dc, gdi::client_rect(self.frame), self.palette().bar);
    }

    pub fn paint(&self, dc: HDC) {
        let palette = self.palette();
        let area = gdi::client_rect(self.canvas());
        gdi::fill(dc, area, palette.backdrop);
        match (self.status(), self.layout(), &self.renderer) {
            (Status::Failed(message), ..) => {
                self.paint_message(dc, area, &message, palette.backdrop_text);
            }
            (Status::Ready(contents), Some(layout), Ok(renderer)) => {
                let strips = self.strips(&layout, 0..1);
                for strips in strips.chunk_by(|one, other| one.page == other.page) {
                    self.paint_page(dc, &layout, renderer, strips);
                }
                let printing = self.printing_text();
                let note = printing.clone().or_else(|| self.note(&contents));
                let place = note.map(|note| self.paint_note(dc, area, &note, &palette));
                // Only the remark on the printing can be clicked.
                self.note
                    .set(place.filter(|_| printing.is_some()).unwrap_or_default());
            }
            _ => self.paint_message(dc, area, strings().opening, palette.backdrop_text),
        }
    }

    /// Draws the visible strips of one page.
    fn paint_page(&self, dc: HDC, layout: &Layout, renderer: &Renderer, strips: &[Strip]) {
        let page = strips[0].page;
        let place = layout.place(page);
        let (x, y) = self.scroll.get();
        let left = place.left - x;
        let top = place.top - y;
        let part = |start: i32, end: i32| RECT {
            left,
            top: top + start,
            right: left + place.width,
            bottom: top + end,
        };
        if let Some(color) = self.palette().page_edge() {
            gdi::frame_around(dc, part(0, place.height), self.unit(1).max(1), color);
        }
        // Messages stay in sight while the page scrolls.
        let sight = RECT {
            top: top.max(0),
            ..part(0, place.height)
        };
        let ready: Vec<_> = strips
            .iter()
            .map(|&strip| (strip, renderer.get(strip)))
            .collect();
        if ready
            .iter()
            .any(|(_, outcome)| !matches!(outcome.as_deref(), Some(Ok(_))))
        {
            gdi::fill(dc, part(0, place.height), PAPER);
        }
        if ready.iter().any(|(_, outcome)| outcome.is_none()) {
            // Until the page is ready: the same page as it was before the zoom.
            let other = renderer.get_other_size(strips[0]);
            if other.is_empty() && renderer.is_slow(page) {
                self.paint_message(dc, sight, strings().slow, INK);
            }
            for (strip, outcome) in other {
                let scaled = |row: u32| {
                    let row = i64::from(row) * i64::from(place.height);
                    (row / i64::from(strip.size.1)) as i32
                };
                let area = part(scaled(strip.top), scaled(strip.top + strip.rows));
                if let Ok(picture) = &*outcome {
                    gdi::pixels(dc, area, (picture.width, picture.height), &picture.pixels);
                }
            }
        }
        for (strip, outcome) in &ready {
            let area = part(strip.top as i32, (strip.top + strip.rows) as i32);
            match outcome.as_deref() {
                Some(Ok(picture)) => {
                    gdi::pixels(dc, area, (picture.width, picture.height), &picture.pixels);
                }
                // Once, although every strip of the page has failed.
                Some(Err(message)) if strip.top == strips[0].top => {
                    self.paint_message(dc, sight, message, INK);
                }
                _ => {}
            }
        }
        let sheet = part(0, place.height);
        self.paint_matches(dc, page, sheet);
        if let Some(selection) = self.selection.get().filter(|_| self.has_text()) {
            let words = self.words(page);
            let chosen = &words[selection.on_page(page, words.len())];
            for area in text::join(chosen.iter().filter_map(|word| word.area)) {
                self.mark(dc, sheet, area, SELECTED);
            }
        }
        if let Some((link_page, number)) = self.hovered.get()
            && link_page == page
            && let Some(link) = self.links(page).get(number)
        {
            self.mark(dc, sheet, link.area, LINK);
        }
    }

    /// Marks a part of a page.
    fn mark(&self, dc: HDC, sheet: RECT, area: Area, color: u32) {
        let size = (sheet.right - sheet.left, sheet.bottom - sheet.top);
        let area = area_of(text::turn(area, self.turns.get()), size);
        let border = self.unit(1).max(1);
        let area = RECT {
            left: (sheet.left + area.left - border).max(sheet.left),
            top: (sheet.top + area.top - border).max(sheet.top),
            right: (sheet.left + area.right + border).min(sheet.right),
            bottom: (sheet.top + area.bottom + border).min(sheet.bottom),
        };
        gdi::mark(dc, area, color);
    }

    fn paint_matches(&self, dc: HDC, page: usize, sheet: RECT) {
        let search = self.search.borrow();
        let Some(search) = &*search else {
            return;
        };
        for (number, found) in search.matches().on_page(page).iter().enumerate() {
            let color = match self.found.get() == Some((page, number)) {
                true => THIS_MATCH,
                false => MATCH,
            };
            for &area in &found.areas {
                self.mark(dc, sheet, area, color);
            }
        }
    }

    /// A remark in the lower left corner, over the pages.
    fn paint_note(&self, dc: HDC, window: RECT, note: &str, palette: &Palette) -> RECT {
        let font = Font::message(self.dpi.get());
        let (width, height) = font.measure(self.canvas(), note);
        let (padding, border) = (self.unit(8), self.unit(1).max(1));
        let area = RECT {
            left: 0,
            top: window.bottom - height - padding,
            right: (width + 2 * padding + border).min(window.right),
            bottom: window.bottom,
        };
        gdi::fill(dc, area, palette.bar);
        gdi::frame(dc, area, border, palette.border);
        let text = RECT {
            left: padding,
            right: area.right - padding,
            ..area
        };
        let format = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
        font.with(dc, || gdi::text(dc, text, note, format, palette.text));
        area
    }

    fn paint_message(&self, dc: HDC, area: RECT, message: &str, color: u32) {
        let margin = self.unit(24);
        let area = RECT {
            left: area.left + margin,
            top: area.top + margin,
            right: area.right - margin,
            bottom: area.bottom,
        };
        let format = DT_WORDBREAK | DT_CENTER | DT_NOPREFIX;
        let font = Font::message(self.dpi.get());
        font.with(dc, || gdi::text(dc, area, message, format, color));
    }
}

fn smoothing(settings: &Settings) -> Smoothing {
    match settings.subpixel {
        true => gdi::stripes(),
        false => Smoothing::Grey,
    }
}

/// A part of a page in pixels.
fn area_of([left, top, right, bottom]: Area, (width, height): (i32, i32)) -> RECT {
    let place = |part: f32, side: i32| (part * side as f32).round() as i32;
    RECT {
        left: place(left, width),
        top: place(top, height),
        right: place(right, width),
        bottom: place(bottom, height),
    }
}
