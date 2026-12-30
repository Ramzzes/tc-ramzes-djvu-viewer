//! Printing, started from the menu of Lister. The pages are drawn in a thread of
//! its own, which goes on when the window is closed.

use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use djvu_rs::djvu_render::CancelToken;
use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_PRINT_CANCELLED, GlobalFree, HGLOBAL, HWND, RECT,
};
use windows_sys::Win32::Graphics::Gdi::{
    DT_NOPREFIX, DT_WORDBREAK, DeleteDC, GetDeviceCaps, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY,
    PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, VERTRES,
};
use windows_sys::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, DEVNAMES, PD_ALLPAGES, PD_NOSELECTION, PD_PAGENUMS, PD_RETURNDC,
    PD_USEDEVMODECOPIESANDCOLLATE, PRINTDLGW, PrintDlgW,
};

use crate::document::Document;
use crate::gdi::{self, Font, wide};
use crate::layout::{Sheet, Strip};
use crate::render::{Failure, render, sheet};
use crate::scale::Smoothing;
use crate::{guard, module};

/// Pages are drawn in strips of about this size.
const STRIP_BYTES: u32 = 8 << 20;

/// What the window gives to the printer.
pub struct Request {
    pub document: Arc<Document>,
    pub title: String,
    /// The page on the screen, from 0.
    pub current: usize,
    /// Quarter turns clockwise that the user has chosen.
    pub turns: u8,
}

/// A device context that belongs to one thread at a time.
struct Printer(HDC);

// SAFETY: the context is made in one thread and then used only in another.
unsafe impl Send for Printer {}

impl Drop for Printer {
    fn drop(&mut self) {
        // SAFETY: made by the dialog for us.
        unsafe { DeleteDC(self.0) };
    }
}

/// What the user has chosen in the dialog.
pub struct Job {
    printer: Printer,
    pages: Range<usize>,
}

/// Asks for the printer and the pages. `None` if the user does not want to
/// print. `name` is the printer to offer, which may be empty.
pub fn choose(owner: HWND, name: &[u16], request: &Request) -> Option<Job> {
    let pages = request.document.page_count();
    let last = u16::try_from(pages).unwrap_or(u16::MAX);
    let current = u16::try_from(request.current + 1).unwrap_or(1).min(last);
    // SAFETY: the structure is complete. The memory that the dialog leaves is
    // given back.
    unsafe {
        let mut dialog = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: owner,
            hDevNames: device_names(name),
            Flags: PD_RETURNDC | PD_ALLPAGES | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE,
            nFromPage: current,
            nToPage: current,
            nMinPage: 1,
            nMaxPage: last,
            nCopies: 1,
            ..PRINTDLGW::default()
        };
        let mut chosen = PrintDlgW(&mut dialog);
        // The printer may be gone. After a cancel there is no error.
        if chosen == 0 && !name.is_empty() && CommDlgExtendedError() != 0 {
            GlobalFree(dialog.hDevNames);
            dialog.hDevNames = std::ptr::null_mut();
            chosen = PrintDlgW(&mut dialog);
        }
        for memory in [dialog.hDevNames, dialog.hDevMode] {
            GlobalFree(memory);
        }
        if dialog.hDC.is_null() {
            return None;
        }
        let printer = Printer(dialog.hDC);
        let pages = match dialog.Flags & PD_PAGENUMS {
            0 => 0..pages,
            _ => {
                let (from, to) = (usize::from(dialog.nFromPage), usize::from(dialog.nToPage));
                from.min(to).saturating_sub(1)..from.max(to).min(pages)
            }
        };
        (chosen != 0 && !pages.is_empty()).then_some(Job { printer, pages })
    }
}

/// What the dialog takes for the name of a printer.
fn device_names(name: &[u16]) -> HGLOBAL {
    if name.is_empty() {
        return std::ptr::null_mut();
    }
    let header = size_of::<DEVNAMES>() / 2;
    // The names of the driver and of the port are left empty.
    let mut names = vec![0u16; header + 1];
    names[0] = header as u16;
    names[1] = names.len() as u16;
    names.extend(name);
    names.push(0);
    names[2] = header as u16;
    // SAFETY: the memory is as large as what goes there.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, names.len() * 2);
        let place = GlobalLock(memory);
        if !place.is_null() {
            place
                .cast::<u16>()
                .copy_from_nonoverlapping(names.as_ptr(), names.len());
            GlobalUnlock(memory);
        }
        memory
    }
}

/// The part of the paper that can be printed on, in pixels of the printer.
#[derive(Clone, Copy)]
struct Paper {
    area: RECT,
    dpi: (i32, i32),
}

impl Paper {
    /// `margins` are in tenths of a millimetre from the edges of the paper.
    fn new(printer: HDC, margins: RECT) -> Self {
        // SAFETY: a wrong context gives 0.
        let get = |index: u32| unsafe { GetDeviceCaps(printer, index as i32) };
        let dpi = (get(LOGPIXELSX).max(1), get(LOGPIXELSY).max(1));
        let size = (get(HORZRES), get(VERTRES));
        // What the printer itself cannot reach counts as a part of the margin.
        let hidden = (get(PHYSICALOFFSETX), get(PHYSICALOFFSETY));
        let beyond = (
            get(PHYSICALWIDTH) - size.0 - hidden.0,
            get(PHYSICALHEIGHT) - size.1 - hidden.1,
        );
        let margin = |length: i32, dpi: i32, hidden: i32| {
            let length = i64::from(length.clamp(0, 10_000)) * i64::from(dpi) / 254;
            (length as i32 - hidden.max(0)).max(0)
        };
        let area = RECT {
            left: margin(margins.left, dpi.0, hidden.0),
            top: margin(margins.top, dpi.1, hidden.1),
            right: size.0 - margin(margins.right, dpi.0, beyond.0),
            bottom: size.1 - margin(margins.bottom, dpi.1, beyond.1),
        };
        let whole = RECT {
            left: 0,
            top: 0,
            right: size.0,
            bottom: size.1,
        };
        let has_room = area.right > area.left && area.bottom > area.top;
        Self {
            area: if has_room { area } else { whole },
            dpi,
        }
    }

    /// Where a page goes: in its real size, or smaller if it does not fit. A
    /// page that fits better lying on its side is turned once more. Returns the
    /// place and the turns.
    fn place(&self, page: Sheet, turns: u8) -> (RECT, u8) {
        let room = (
            f64::from(self.area.right - self.area.left),
            f64::from(self.area.bottom - self.area.top),
        );
        let size = |turns: u8| {
            let (width, height) = match turns % 2 {
                0 => (page.width, page.height),
                _ => (page.height, page.width),
            };
            let inches = |side: u32| f64::from(side) / f64::from(page.dpi);
            let width = inches(width) * f64::from(self.dpi.0);
            let height = inches(height) * f64::from(self.dpi.1);
            let scale = (room.0 / width).min(room.1 / height).min(1.0);
            (width * scale, height * scale, scale)
        };
        let (mut turns, mut fitted) = (turns, size(turns));
        if size(turns + 1).2 > fitted.2 * 1.01 {
            turns = (turns + 1) % 4;
            fitted = size(turns);
        }
        let (width, height) = (fitted.0.round().max(1.0), fitted.1.round().max(1.0));
        let left = self.area.left + ((room.0 - width) / 2.0) as i32;
        let top = self.area.top + ((room.1 - height) / 2.0) as i32;
        let place = RECT {
            left,
            top,
            right: left + width as i32,
            bottom: top + height as i32,
        };
        (place, turns)
    }
}

/// Draws one page.
fn draw(
    printer: HDC,
    paper: &Paper,
    document: &Document,
    number: usize,
    turns: u8,
    cancel: &CancelToken,
) {
    let message = match draw_strips(printer, paper, document, number, turns, cancel) {
        Err(Failure::Message(message)) => message,
        _ => return,
    };
    // Better than an empty page.
    let font = Font::message(paper.dpi.1 as u32);
    let format = DT_WORDBREAK | DT_NOPREFIX;
    font.with(printer, || {
        gdi::text(printer, paper.area, &message, format, 0);
    });
}

fn draw_strips(
    printer: HDC,
    paper: &Paper,
    document: &Document,
    number: usize,
    turns: u8,
    cancel: &CancelToken,
) -> Result<(), Failure> {
    let page = document.page(number).map_err(Failure::Message)?;
    let sheet = sheet(page);
    let (place, turns) = paper.place(sheet, turns);
    let target = (
        (place.right - place.left) as u32,
        (place.bottom - place.top) as u32,
    );
    let own = match turns % 2 {
        0 => (sheet.width, sheet.height),
        _ => (sheet.height, sheet.width),
    };
    // More pixels than the page has would only take time.
    let size = if own.0 < target.0 { own } else { target };
    let step = (STRIP_BYTES / (4 * size.0)).max(64);
    for top in (0..size.1).step_by(step as usize) {
        let rows = step.min(size.1 - top);
        let strip = Strip {
            page: number,
            turns,
            size,
            top,
            rows,
            smoothing: Smoothing::Grey,
        };
        let picture = guard(Err(Failure::Cancelled), || render(page, strip, cancel))?;
        let edge = |row: u32| {
            let row = u64::from(row) * u64::from(target.1) / u64::from(size.1);
            place.top + row as i32
        };
        let area = RECT {
            top: edge(top),
            bottom: edge(top + rows),
            ..place
        };
        gdi::pixels(printer, area, (picture.width, rows), &picture.pixels);
    }
    Ok(())
}

/// How far the printing is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The page in work, counted from 1, and how many there are.
    Page(usize, usize),
    Done,
    Failed(String),
}

type Notify = Box<dyn Fn() + Send>;

struct Shared {
    state: Mutex<(Status, Option<Notify>)>,
    cancel: CancelToken,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, (Status, Option<Notify>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, status: Status) {
        let mut state = self.lock();
        state.0 = status;
        if let Some(notify) = &state.1 {
            notify();
        }
    }
}

/// A running or finished printing. Dropping it does not stop the printer.
pub struct Printing(Arc<Shared>);

impl Printing {
    /// Prints in a thread. `notify` is called from it.
    pub fn start(
        request: Request,
        job: Job,
        margins: RECT,
        notify: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let status = Status::Page(1, job.pages.len());
        let shared = Arc::new(Shared {
            state: Mutex::new((status, Some(Box::new(notify)))),
            cancel: CancelToken::new(),
        });
        let printing = Self(shared.clone());
        let margins = [margins.left, margins.top, margins.right, margins.bottom];
        module::spawn(move || {
            let [left, top, right, bottom] = margins;
            let margins = RECT {
                left,
                top,
                right,
                bottom,
            };
            let failed = Err("internal error".into());
            let result = guard(failed, || print(&request, &job, margins, &shared));
            shared.tell(match result {
                Ok(()) => Status::Done,
                Err(message) => Status::Failed(message),
            });
        })?;
        Ok(printing)
    }

    pub fn status(&self) -> Status {
        self.0.lock().0.clone()
    }

    pub fn cancel(&self) {
        self.0.cancel.cancel();
    }
}

impl Drop for Printing {
    fn drop(&mut self) {
        self.0.lock().1 = None;
    }
}

fn print(request: &Request, job: &Job, margins: RECT, shared: &Shared) -> Result<(), String> {
    let printer = job.printer.0;
    let paper = Paper::new(printer, margins);
    let title = wide(&request.title);
    let error = || io::Error::last_os_error().to_string();
    // SAFETY: the printer belongs to this thread, and the title is
    // zero-terminated.
    unsafe {
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: title.as_ptr(),
            ..DOCINFOW::default()
        };
        if StartDocW(printer, &info) <= 0 {
            // A printer that writes to a file asks for its name here.
            let code = io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
            return match code {
                ERROR_CANCELLED | ERROR_PRINT_CANCELLED => Ok(()),
                _ => Err(error()),
            };
        }
        for (done, page) in job.pages.clone().enumerate() {
            shared.tell(Status::Page(done + 1, job.pages.len()));
            let mut good = StartPage(printer) > 0;
            if good {
                let (document, turns) = (&request.document, request.turns);
                draw(printer, &paper, document, page, turns, &shared.cancel);
                good = shared.cancel.is_cancelled() || EndPage(printer) > 0;
            }
            if !good || shared.cancel.is_cancelled() {
                let error = error();
                AbortDoc(printer);
                return if good { Ok(()) } else { Err(error) };
            }
        }
        match EndDoc(printer) > 0 {
            true => Ok(()),
            false => Err(error()),
        }
    }
}

/// Draws a page on any device context, for the test host.
#[cfg(feature = "selftest")]
pub fn draw_for_test(dc: HDC, request: &Request, margins: RECT) {
    let paper = Paper::new(dc, margins);
    let (document, turns) = (&request.document, request.turns);
    draw(
        dc,
        &paper,
        document,
        request.current,
        turns,
        &CancelToken::new(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A4 at 600 dpi.
    const PAPER: Paper = Paper {
        area: RECT {
            left: 100,
            top: 100,
            right: 4860,
            bottom: 6916,
        },
        dpi: (600, 600),
    };

    #[test]
    fn a_small_page_keeps_its_size_in_the_middle() {
        let (place, turns) = PAPER.place(Sheet::new(300, 600, 300), 0);
        assert_eq!(turns, 0);
        assert_eq!(
            (place.right - place.left, place.bottom - place.top),
            (600, 1200)
        );
        assert_eq!(place.left - PAPER.area.left, PAPER.area.right - place.right);
        assert_eq!(place.top - PAPER.area.top, PAPER.area.bottom - place.bottom);
    }

    #[test]
    fn a_large_page_is_fitted_and_a_wide_one_turned() {
        let (place, turns) = PAPER.place(Sheet::new(2480, 3508, 300), 0);
        assert_eq!(turns, 0);
        assert_eq!((place.left, place.right), (100, 4860));
        assert!(place.top > 100 && place.bottom < 6916);
        let (place, turns) = PAPER.place(Sheet::new(3508, 2480, 300), 0);
        assert_eq!(turns, 1);
        assert!(place.bottom - place.top > place.right - place.left);
        // The user has turned a tall page.
        assert_eq!(PAPER.place(Sheet::new(2480, 3508, 300), 1).1, 2);
        // It would not be larger on its side.
        assert_eq!(PAPER.place(Sheet::new(600, 300, 300), 0).1, 0);
    }
}
