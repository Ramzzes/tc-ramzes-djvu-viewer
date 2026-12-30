//! The panel beside the pages: thumbnails or the table of contents.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::ptr::{null, null_mut};
use std::rc::Rc;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HDC};
use windows_sys::Win32::UI::Controls::SetWindowTheme;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetParent, GetWindowRect, MoveWindow, SCROLLBAR_COMMAND,
    SW_HIDE, SW_SHOWNA, ShowWindow, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_PAINT, WM_PRINTCLIENT,
    WM_SIZE, WM_VSCROLL, WS_CHILD, WS_CLIPSIBLINGS, WS_VSCROLL,
};
use windows_sys::w;

use crate::gdi::{self, Font, Palette};
use crate::layout::{Arrangement, Layout, Sheet, Strip, Zoom};
use crate::outline::Entry;
use crate::scale::Smoothing;
use crate::scroll::{self, Move};
use crate::toc::Toc;
use crate::view::{View, with_view};
use crate::worker::Renderer;
use crate::{guard, point_of};

pub const CLASS_NAME: *const u16 = w!("TCRamzesDjvuViewerSide");

/// The smallest width, at 96 dpi.
const NARROWEST: i32 = 90;
/// Between a thumbnail and the sides of the panel, at 96 dpi.
const MARGIN: i32 = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Thumbnails,
    Outline,
}

pub struct Side {
    thumbnails: HWND,
    toc: Toc,
    shown: Cell<Option<Panel>>,
    /// Width of both panels, at 96 dpi.
    widths: Cell<[i32; 2]>,
    dpi: Cell<u32>,
    font: RefCell<Font>,
    /// The font of the table of contents, and what is special about it.
    toc_font: RefCell<Font>,
    toc_look: RefCell<(Option<String>, Option<i32>)>,
    layout: RefCell<Option<Rc<Layout>>>,
    scroll: Cell<i32>,
}

impl Side {
    /// Creates the panel, hidden. Its classes must be registered.
    pub fn new(frame: HWND, instance: HINSTANCE, dpi: u32) -> Option<Self> {
        // SAFETY: the class exists.
        let thumbnails = unsafe {
            CreateWindowExW(
                0,
                CLASS_NAME,
                null(),
                WS_CHILD | WS_VSCROLL | WS_CLIPSIBLINGS,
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
        if thumbnails.is_null() {
            return None;
        }
        Some(Self {
            thumbnails,
            toc: Toc::new(frame, instance)?,
            shown: Cell::new(None),
            widths: Cell::new([170, 260]),
            dpi: Cell::new(dpi),
            font: RefCell::new(Font::message(dpi)),
            toc_font: RefCell::new(Font::message(dpi)),
            toc_look: RefCell::default(),
            layout: RefCell::default(),
            scroll: Cell::new(0),
        })
    }

    pub fn shown(&self) -> Option<Panel> {
        self.shown.get()
    }

    fn unit(&self, length: i32) -> i32 {
        length * self.dpi.get() as i32 / 96
    }

    /// Shows one of the panels, or none.
    pub fn show(&self, panel: Option<Panel>, outline: &[Entry]) {
        if panel == Some(Panel::Outline) {
            self.toc.fill(outline);
        }
        self.shown.set(panel);
        for (window, own) in [
            (self.thumbnails, Panel::Thumbnails),
            (self.toc.window(), Panel::Outline),
        ] {
            let show = if panel == Some(own) {
                SW_SHOWNA
            } else {
                SW_HIDE
            };
            // SAFETY: the windows belong to this thread or are null.
            unsafe { ShowWindow(window, show) };
        }
    }

    /// Width of the panel in a frame of this width, 0 if none is shown.
    pub fn width(&self, frame: i32) -> i32 {
        let Some(panel) = self.shown.get() else {
            return 0;
        };
        let width = self.unit(self.widths.get()[panel as usize]);
        width.min(frame / 2)
    }

    /// The user has moved the border of the panel.
    pub fn set_width(&self, width: i32) {
        if let Some(panel) = self.shown.get() {
            let mut widths = self.widths.get();
            let width = width * 96 / self.dpi.get() as i32;
            widths[panel as usize] = width.clamp(NARROWEST, 2000);
            self.widths.set(widths);
        }
    }

    pub fn place(&self, area: RECT) {
        for window in [self.thumbnails, self.toc.window()] {
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            // SAFETY: as above.
            unsafe { MoveWindow(window, area.left, area.top, width, height, 1) };
        }
    }

    pub fn set_dpi(&self, dpi: u32) {
        self.dpi.set(dpi);
        self.font.replace(Font::message(dpi));
        self.make_toc_font();
    }

    /// Sets the width of the thumbnails, at 96 dpi.
    pub fn set_thumbnails(&self, width: i32) {
        let [_, toc] = self.widths.get();
        self.widths
            .set([width + 2 * MARGIN + gdi::scroll_bar_width(), toc]);
    }

    /// Sets the name and the size in points of the font in the table of
    /// contents, if they are not to be those of Windows.
    pub fn set_toc_font(&self, name: Option<&str>, points: Option<i32>) {
        self.toc_look.replace((name.map(str::to_string), points));
        self.make_toc_font();
    }

    fn make_toc_font(&self) {
        let look = self.toc_look.borrow();
        let font = Font::new(look.0.as_deref(), look.1, self.dpi.get());
        self.toc_font.replace(font);
    }

    pub fn toc(&self) -> &Toc {
        &self.toc
    }

    pub fn with_toc_font<T>(&self, action: impl FnOnce(&Font) -> T) -> T {
        action(&self.toc_font.borrow())
    }

    /// Makes the scroll bars dark or light. The rest is drawn by the plugin.
    pub fn set_theme(&self, dark: bool, native: bool) {
        let theme = match dark && native {
            true => w!("DarkMode_Explorer"),
            false => w!("Explorer"),
        };
        for window in [self.thumbnails, self.toc.window()] {
            // SAFETY: the strings are constants.
            unsafe { SetWindowTheme(window, theme, null()) };
        }
        self.redraw();
    }

    pub fn redraw(&self) {
        gdi::redraw(self.thumbnails);
        self.toc.redraw();
    }

    // Thumbnails.

    fn size(&self) -> (i32, i32) {
        let area = gdi::client_rect(self.thumbnails);
        (area.right, area.bottom)
    }

    /// Places what is in the panel after its size has changed.
    pub fn lay_out(&self, sheets: &[Sheet], turns: u8) {
        if self.shown.get() == Some(Panel::Outline) {
            self.toc.lay_out(&self.toc_font.borrow(), self.dpi.get());
        }
        let window = self.size();
        if self.shown.get() != Some(Panel::Thumbnails) || window.0 <= 0 || window.1 <= 0 {
            return;
        }
        let layout = Layout::new(
            sheets,
            Arrangement {
                zoom: Zoom::Width,
                turns,
                columns: 1,
                paged: false,
                window,
                margin: self.unit(MARGIN),
                // With room for the number of the page.
                gap: self.unit(30),
                dpi: self.dpi.get(),
                smoothing: Smoothing::Grey,
            },
        );
        let old = self.layout.replace(None);
        let position = old.map_or(0, |old| {
            layout.position(old.anchor((0, self.scroll.get()))).1
        });
        self.layout.replace(Some(Rc::new(layout)));
        self.scroll_to(position);
    }

    fn layout(&self) -> Option<Rc<Layout>> {
        self.layout.borrow().clone()
    }

    fn scroll_to(&self, position: i32) {
        if let Some(layout) = self.layout() {
            let (_, y) = layout.clamp((0, position), None);
            self.scroll.set(y);
            scroll::show(self.thumbnails, true, layout.height, self.size().1, y);
            self.redraw();
        }
    }

    fn scroll_by(&self, distance: i32) {
        self.scroll_to(self.scroll.get().saturating_add(distance));
    }

    /// Brings the thumbnail of a page into sight.
    pub fn follow(&self, page: usize) {
        let Some(layout) = self.layout() else {
            return;
        };
        let (place, height) = (layout.place(page), self.size().1);
        let (top, bottom) = (self.scroll.get(), self.scroll.get() + height);
        if place.top < top || place.top + place.height > bottom {
            let above = ((height - place.height) / 2).max(self.unit(14));
            self.scroll_to(place.top - above);
        }
    }

    /// The strips of the thumbnails that are seen.
    pub fn strips(&self) -> Vec<Strip> {
        let layout = self.layout();
        let layout = layout.filter(|_| self.shown.get() == Some(Panel::Thumbnails));
        let rows = self.scroll.get()..self.scroll.get().saturating_add(self.size().1);
        layout.map_or(Vec::new(), |layout| layout.strips(rows))
    }

    fn page_at(&self, (x, y): (i32, i32)) -> Option<usize> {
        let point = (x, y + self.scroll.get());
        self.layout().map(|layout| layout.page_at(point))
    }

    /// Scrolls the panel if this point of the screen is over it. Returns whether
    /// it is.
    pub fn wheel(&self, (x, y): (i32, i32), distance: i32) -> bool {
        let window = match self.shown.get() {
            Some(Panel::Thumbnails) => self.thumbnails,
            Some(Panel::Outline) => self.toc.window(),
            None => return false,
        };
        let mut area = RECT::default();
        // SAFETY: `area` is writable.
        unsafe { GetWindowRect(window, &mut area) };
        let inside = (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y);
        if inside {
            match window == self.thumbnails {
                true => self.scroll_by(distance),
                false => self.toc.scroll_by(distance),
            }
        }
        inside
    }

    fn paint(
        &self,
        dc: HDC,
        palette: &Palette,
        renderer: Option<&Renderer>,
        current: Range<usize>,
    ) {
        let window = gdi::client_rect(self.thumbnails);
        gdi::fill(dc, window, palette.backdrop);
        let (Some(layout), Some(renderer)) = (self.layout(), renderer) else {
            return;
        };
        let scroll = self.scroll.get();
        let strips = self.strips();
        // The number of the page above belongs to the gap.
        let from = scroll.saturating_sub(self.unit(30));
        for page in layout.pages(from..scroll.saturating_add(window.bottom)) {
            let place = layout.place(page);
            let top = place.top - scroll;
            let area = RECT {
                left: place.left,
                top,
                right: place.left + place.width,
                bottom: top + place.height,
            };
            let is_current = current.contains(&page);
            if is_current {
                let border = self.unit(3);
                let around = RECT {
                    left: area.left - border,
                    top: area.top - border,
                    right: area.right + border,
                    bottom: area.bottom + border,
                };
                gdi::fill(dc, around, palette.accent);
            } else if let Some(color) = palette.page_edge() {
                gdi::frame_around(dc, area, self.unit(1).max(1), color);
            }
            gdi::fill(dc, area, 0xFF_FFFF);
            for &strip in strips.iter().filter(|strip| strip.page == page) {
                let outcome = renderer.get(strip);
                let picture = outcome.as_deref().and_then(|outcome| outcome.as_ref().ok());
                if let Some(picture) = picture {
                    let part = RECT {
                        top: top + strip.top as i32,
                        bottom: top + (strip.top + strip.rows) as i32,
                        ..area
                    };
                    gdi::pixels(dc, part, (picture.width, picture.height), &picture.pixels);
                }
            }
            let label = RECT {
                left: 0,
                top: area.bottom + self.unit(4),
                right: window.right,
                bottom: area.bottom + self.unit(24),
            };
            let format = DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX;
            let number = (page + 1).to_string();
            self.font.borrow().with(dc, || {
                gdi::text(dc, label, &number, format, palette.backdrop_text)
            });
        }
    }
}

/// Window procedure of the thumbnails.
pub unsafe extern "system" fn side_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = guard(None, || {
        // SAFETY: the parent is the frame.
        let frame = unsafe { GetParent(window) };
        with_view(frame, |view| {
            handle(view, view.side()?, message, wparam, lparam)
        })?
    });
    // SAFETY: the arguments come from Windows.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

fn handle(
    view: &View,
    side: &Side,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    let paint = |dc: HDC| side.paint(dc, &view.palette(), view.renderer(), view.current_pages());
    match message {
        WM_PAINT => gdi::paint(side.thumbnails, paint),
        WM_PRINTCLIENT => paint(wparam as HDC),
        WM_ERASEBKGND => return Some(1),
        WM_SIZE => view.side_resized(),
        WM_VSCROLL => {
            let action = (wparam & 0xffff) as SCROLLBAR_COMMAND;
            let (line, screen) = (side.unit(48), side.size().1);
            match scroll::read(side.thumbnails, true, action, line, screen)? {
                Move::By(distance) => side.scroll_by(distance),
                Move::To(position) => side.scroll_to(position),
            }
            view.request();
            view.update();
        }
        WM_LBUTTONDOWN => {
            view.take_focus();
            view.jump(side.page_at(point_of(lparam))?);
        }
        _ => return None,
    }
    Some(0)
}
