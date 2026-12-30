//! The table of contents in the side panel. Long entries take several lines,
//! which the tree of Windows cannot do.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK, HDC};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetParent, SCROLLBAR_COMMAND, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_PAINT, WM_PRINTCLIENT, WM_SIZE, WM_VSCROLL, WS_CHILD, WS_CLIPSIBLINGS, WS_VSCROLL,
};
use windows_sys::w;

use crate::gdi::{self, Font, Palette};
use crate::icons::Icon;
use crate::outline::Entry;
use crate::scroll::{self, Move};
use crate::view::{View, with_view};
use crate::{guard, point_of};

pub const CLASS_NAME: *const u16 = w!("TCRamzesDjvuViewerContents");

/// How the lines of an entry are broken, also inside of very long words.
const BREAKS: u32 = DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;

/// An entry that is not hidden in a closed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    entry: usize,
    top: i32,
    height: i32,
}

/// Lengths in pixels.
#[derive(Clone, Copy)]
struct Sizes {
    /// How far an entry is to the right of the one that it belongs to.
    step: i32,
    /// The place of the arrow that opens an entry.
    arrow: i32,
    /// Between the text and the right edge.
    margin: i32,
    /// Above the text of an entry, and below.
    above: i32,
    /// One line of text.
    line: i32,
}

pub struct Toc {
    window: HWND,
    entries: RefCell<Vec<Entry>>,
    /// Which entries show what belongs to them.
    open: RefCell<Vec<bool>>,
    rows: RefCell<Vec<Row>>,
    sizes: Cell<Sizes>,
    scroll: Cell<i32>,
    /// The entry that has been clicked last.
    chosen: Cell<Option<usize>>,
}

impl Toc {
    /// Creates the window, hidden. Its class must be registered.
    pub fn new(frame: HWND, instance: HINSTANCE) -> Option<Self> {
        // SAFETY: the class exists.
        let window = unsafe {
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
        (!window.is_null()).then(|| Self {
            window,
            entries: RefCell::default(),
            open: RefCell::default(),
            rows: RefCell::default(),
            sizes: Cell::new(Sizes {
                step: 0,
                arrow: 0,
                margin: 0,
                above: 0,
                line: 0,
            }),
            scroll: Cell::new(0),
            chosen: Cell::new(None),
        })
    }

    pub fn window(&self) -> HWND {
        self.window
    }

    /// Takes over the entries when they are shown for the first time.
    pub fn fill(&self, outline: &[Entry]) {
        if self.entries.borrow().is_empty() {
            self.open.replace(first_open(outline));
            self.entries.replace(outline.to_vec());
        }
    }

    /// Breaks the lines for the present width of the window.
    pub fn lay_out(&self, font: &Font, dpi: u32) {
        let window = gdi::client_rect(self.window);
        if window.right <= 0 || window.bottom <= 0 {
            return;
        }
        let unit = |length: i32| length * dpi as i32 / 96;
        let line = font.measure(self.window, "0").1;
        let sizes = Sizes {
            step: unit(16),
            arrow: unit(20),
            margin: unit(6),
            above: ((unit(22) - line) / 2).max(unit(2)),
            line,
        };
        self.sizes.set(sizes);

        // The entry at the top stays there.
        let old = self.rows.borrow();
        let first = old.partition_point(|row| row.top + row.height <= self.scroll.get());
        let first = old.get(first).copied();
        drop(old);

        let entries = self.entries.borrow();
        let shown = visible(&entries, &self.open.borrow());
        let texts = shown.iter().map(|&entry| {
            let Entry { title, depth, .. } = &entries[entry];
            let left = sizes.text_from(*depth, window.right);
            (title.as_str(), window.right - sizes.margin - left)
        });
        let mut top = 0;
        let rows = shown.iter().zip(font.heights(self.window, texts, BREAKS));
        let rows: Vec<_> = rows
            .map(|(&entry, height)| {
                let height = height.max(line) + 2 * sizes.above;
                top += height;
                Row {
                    entry,
                    top: top - height,
                    height,
                }
            })
            .collect();
        let position = first.and_then(|first| {
            let row = rows.iter().find(|row| row.entry == first.entry)?;
            Some(row.top + (self.scroll.get() - first.top).min(row.height - 1))
        });
        self.rows.replace(rows);
        self.scroll_to(position.unwrap_or(self.scroll.get()));
    }

    pub fn scroll_by(&self, distance: i32) {
        self.scroll_to(self.scroll.get().saturating_add(distance));
    }

    fn scroll_to(&self, position: i32) {
        let seen = gdi::client_rect(self.window).bottom;
        let last = self.rows.borrow().last().copied();
        let height = last.map_or(0, |row| row.top + row.height);
        self.scroll.set(position.min(height - seen).max(0));
        // The bar is always there, otherwise it would change the width that the
        // lines are broken at.
        scroll::show(self.window, true, height.max(1), seen, self.scroll.get());
        self.redraw();
    }

    pub fn redraw(&self) {
        gdi::redraw(self.window);
    }

    /// A click opens or closes an entry, or gives the page that it leads to.
    fn click(&self, (x, y): (i32, i32), font: &Font, dpi: u32) -> Option<usize> {
        let row = {
            let (rows, y) = (self.rows.borrow(), y + self.scroll.get());
            let index = rows.partition_point(|row| row.top + row.height <= y);
            *rows.get(index).filter(|row| y >= row.top)?
        };
        let (page, left, is_parent) = {
            let entries = self.entries.borrow();
            let width = gdi::client_rect(self.window).right;
            let Entry { page, depth, .. } = entries[row.entry];
            let left = self.sizes.get().text_from(depth, width);
            (page, left, is_parent(&entries, row.entry))
        };
        // The arrow, or a heading that leads nowhere.
        let arrow = left - self.sizes.get().arrow..left;
        if is_parent && (arrow.contains(&x) || page.is_none()) {
            let mut open = self.open.borrow_mut();
            open[row.entry] = !open[row.entry];
            drop(open);
            self.lay_out(font, dpi);
            return None;
        }
        self.chosen.set(Some(row.entry));
        self.redraw();
        page
    }

    fn paint(&self, dc: HDC, palette: &Palette, font: &Font) {
        let window = gdi::client_rect(self.window);
        gdi::fill(dc, window, palette.field);
        let (rows, entries, open) = (
            self.rows.borrow(),
            self.entries.borrow(),
            self.open.borrow(),
        );
        let (sizes, scroll) = (self.sizes.get(), self.scroll.get());
        let first = rows.partition_point(|row| row.top + row.height <= scroll);
        let seen = rows[first..].iter();
        for row in seen.take_while(|row| row.top < scroll + window.bottom) {
            let entry = &entries[row.entry];
            let top = row.top - scroll;
            let area = RECT {
                top,
                bottom: top + row.height,
                ..window
            };
            let background = match self.chosen.get() == Some(row.entry) {
                true => palette.active,
                false => palette.field,
            };
            gdi::fill(dc, area, background);
            let left = sizes.text_from(entry.depth, window.right);
            if is_parent(&entries, row.entry) {
                let icon = match open[row.entry] {
                    true => Icon::Down,
                    false => Icon::Next,
                };
                // Beside the first line.
                let size = sizes.arrow / 2;
                let corner = (
                    left - (sizes.arrow + size) / 2,
                    top + sizes.above + (sizes.line - size) / 2,
                );
                let values = icon.coverage(size as u32);
                gdi::mask(dc, corner, size as u32, values, palette.muted, background);
            }
            let text = RECT {
                left,
                top: area.top + sizes.above,
                right: area.right - sizes.margin,
                bottom: area.bottom - sizes.above,
            };
            font.with(dc, || {
                gdi::text(dc, text, &entry.title, BREAKS, palette.field_text)
            });
        }
    }
}

impl Sizes {
    /// Where the text of an entry starts. Very deep ones keep half of the width.
    fn text_from(&self, depth: usize, width: i32) -> i32 {
        let left = self.arrow + self.step * depth as i32;
        left.min(width / 2).max(self.arrow)
    }
}

/// Whether there are entries that belong to this one.
fn is_parent(entries: &[Entry], entry: usize) -> bool {
    let next = entries.get(entry + 1);
    next.is_some_and(|next| next.depth > entries[entry].depth)
}

/// Which entries are open at first: those of the first level if that does not
/// make the list too long, or if there is nothing else on that level.
fn first_open(entries: &[Entry]) -> Vec<bool> {
    let first = entries.iter().filter(|entry| entry.depth == 0).count();
    let is_open = first == 1 || entries.len() < 100;
    let open = entries.iter().map(|entry| entry.depth == 0 && is_open);
    open.collect()
}

/// The entries that are not hidden in closed ones.
fn visible(entries: &[Entry], open: &[bool]) -> Vec<usize> {
    let mut all = Vec::new();
    // The depth of the closed entry around the present one.
    let mut closed = None;
    for (index, entry) in entries.iter().enumerate() {
        if closed.is_some_and(|depth| entry.depth > depth) {
            continue;
        }
        closed = (!open[index]).then_some(entry.depth);
        all.push(index);
    }
    all
}

/// Window procedure of the table of contents.
pub unsafe extern "system" fn toc_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = guard(None, || {
        // SAFETY: the parent is the frame.
        let frame = unsafe { GetParent(window) };
        with_view(frame, |view| handle(view, message, wparam, lparam))?
    });
    // SAFETY: the arguments come from Windows.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

fn handle(view: &View, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let side = view.side()?;
    let toc = side.toc();
    let paint = |dc: HDC| side.with_toc_font(|font| toc.paint(dc, &view.palette(), font));
    match message {
        WM_PAINT => gdi::paint(toc.window, paint),
        WM_PRINTCLIENT => paint(wparam as HDC),
        WM_ERASEBKGND => return Some(1),
        WM_SIZE => view.side_resized(),
        WM_VSCROLL => {
            let action = (wparam & 0xffff) as SCROLLBAR_COMMAND;
            let sizes = toc.sizes.get();
            let line = sizes.line + 2 * sizes.above;
            let screen = (gdi::client_rect(toc.window).bottom - line).max(line);
            match scroll::read(toc.window, true, action, line, screen)? {
                Move::By(distance) => toc.scroll_by(distance),
                Move::To(position) => toc.scroll_to(position),
            }
        }
        WM_LBUTTONDOWN => {
            view.take_focus();
            let point = point_of(lparam);
            view.jump(side.with_toc_font(|font| toc.click(point, font, view.dpi()))?);
        }
        _ => return None,
    }
    Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(depths: &[usize]) -> Vec<Entry> {
        let entry = |&depth| Entry {
            title: String::new(),
            page: None,
            depth,
        };
        depths.iter().map(entry).collect()
    }

    #[test]
    fn closed_entries_hide_what_belongs_to_them() {
        let entries = outline(&[0, 1, 2, 1, 0, 1]);
        assert_eq!(visible(&entries, &[true; 6]), [0, 1, 2, 3, 4, 5]);
        assert_eq!(visible(&entries, &[false; 6]), [0, 4]);
        let open = [true, false, true, false, false, true];
        assert_eq!(visible(&entries, &open), [0, 1, 3, 4]);
        let parents = (0..6).filter(|&entry| is_parent(&entries, entry));
        assert_eq!(parents.collect::<Vec<_>>(), [0, 1, 4]);
    }

    #[test]
    fn long_lists_start_closed() {
        let short = outline(&[0, 1, 2, 0]);
        assert_eq!(first_open(&short), [true, false, false, true]);
        let mut depths = vec![1; 200];
        depths[0] = 0;
        assert!(first_open(&outline(&depths))[0], "nothing else to see");
        depths[100] = 0;
        assert!(!first_open(&outline(&depths)).contains(&true));
    }

    #[test]
    fn deep_entries_keep_some_room() {
        let sizes = Sizes {
            step: 16,
            arrow: 20,
            margin: 6,
            above: 3,
            line: 15,
        };
        assert_eq!(sizes.text_from(0, 260), 20);
        assert_eq!(sizes.text_from(2, 260), 52);
        assert_eq!(sizes.text_from(20, 260), 130);
        assert_eq!(sizes.text_from(3, 10), 20);
    }
}
