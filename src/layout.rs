//! Where the pages are: in rows of one or two, one below another in a long
//! ribbon. If the window shows one row at a time, the ribbon is the same, only
//! with room for the whole window around every row.
//!
//! Everything here is in pixels of the screen. `y` grows from the top of the
//! first page, the window shows a part of the ribbon.

use std::ops::Range;

use crate::scale::Smoothing;

/// The largest side of a page on the screen. Limits the zoom of big pages.
const MAX_SIDE: f64 = 16384.0;

/// A page is rendered in strips of about this size, so that a zoomed page does
/// not have to be in memory whole.
#[cfg(target_pointer_width = "64")]
const STRIP_BYTES: u32 = 8 << 20;
#[cfg(not(target_pointer_width = "64"))]
const STRIP_BYTES: u32 = 4 << 20;

/// Steps of the zoom buttons, in percent.
const ZOOM_STEPS: [f64; 17] = [
    10.0, 15.0, 25.0, 33.0, 50.0, 67.0, 75.0, 90.0, 100.0, 110.0, 125.0, 150.0, 200.0, 300.0,
    400.0, 600.0, 800.0,
];

/// Size of a page as it is stored, turned the way it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sheet {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
}

impl Sheet {
    /// Wrong resolutions are replaced by the usual one of scans, with the same
    /// limits as in DjVuLibre.
    pub fn new(width: u32, height: u32, dpi: u32) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            dpi: if (25..=6000).contains(&dpi) { dpi } else { 300 },
        }
    }
}

/// How large the pages are. 100% is the size of the paper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    /// 100%, but not wider than the window.
    Auto,
    Width,
    /// As high as the window, even if that is too wide for it.
    Height,
    Page,
    Percent(f64),
}

/// A piece of a page: `rows` rows from `top` of the page scaled to `size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strip {
    pub page: usize,
    /// Quarter turns clockwise that the user has chosen.
    pub turns: u8,
    /// Of the turned page.
    pub size: (u32, u32),
    pub top: u32,
    pub rows: u32,
    pub smoothing: Smoothing,
}

/// What decides where the pages are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrangement {
    pub zoom: Zoom,
    /// Quarter turns clockwise.
    pub turns: u8,
    /// Pages side by side, 1 or 2.
    pub columns: usize,
    /// Rows of pages do not follow each other: the window shows one of them.
    pub paged: bool,
    pub window: (i32, i32),
    /// Around the pages and between those side by side.
    pub margin: i32,
    /// Between the rows.
    pub gap: i32,
    pub dpi: u32,
    /// Only for the strips.
    pub smoothing: Smoothing,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// Size in percent of the paper, before rounding to pixels.
    pub percent: f64,
}

/// Pages side by side.
struct Row {
    top: i32,
    bottom: i32,
    /// The part of the ribbon that belongs to this row. When the window shows
    /// one row at a time, it is at least as high as the window.
    slot: Range<i32>,
}

/// A point of a page, independent of its size on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub page: usize,
    /// Parts of the width and the height of the page, from 0 to 1.
    part: (f64, f64),
    /// Distance from the page in margins, for a point beside it.
    beyond: (f64, f64),
}

pub struct Layout {
    places: Vec<Place>,
    rows: Vec<Row>,
    /// Size of the ribbon with its margins. Not smaller than the window.
    pub width: i32,
    pub height: i32,
    is: Arrangement,
}

impl Layout {
    /// `sheets` must not be empty.
    pub fn new(sheets: &[Sheet], is: Arrangement) -> Self {
        Self::with_height(sheets, is, is.window.1)
    }

    /// The same for a window with a horizontal scroll bar that comes and goes.
    /// The window is `full` high without the bar, which takes `bar` of it.
    ///
    /// For pages as high as the window it must not matter whether the bar is
    /// there now: the bar makes them smaller, so that they may not need it any
    /// more, and without it they are too wide again.
    pub fn with_bar(sheets: &[Sheet], is: Arrangement, full: i32, bar: i32) -> Self {
        let layout = Self::with_height(sheets, is, full);
        match is.zoom == Zoom::Height && layout.is_wide() {
            true => Self::with_height(sheets, is, full - bar),
            false => layout,
        }
    }

    /// `fitted` is the height that `Zoom::Height` fits the pages to.
    fn with_height(sheets: &[Sheet], is: Arrangement, fitted: i32) -> Self {
        let window = (is.window.0.max(1), is.window.1.max(1));
        let is = Arrangement { window, ..is };
        let between = is.margin * (is.columns as i32 - 1);
        let free = (
            f64::from((window.0 - 2 * is.margin - between).max(1)),
            f64::from((window.1 - 2 * is.margin).max(1)),
        );
        let mut places: Vec<Place> = Vec::with_capacity(sheets.len());
        let mut rows = Vec::with_capacity(sheets.len().div_ceil(is.columns));
        let mut widths = Vec::with_capacity(rows.capacity());
        let mut end = 0;
        for sheets in sheets.chunks(is.columns) {
            let paper = |sheet: &Sheet| f64::from(is.dpi) / f64::from(sheet.dpi);
            let size = |sheet: &Sheet| {
                let (mut width, mut height) = (f64::from(sheet.width), f64::from(sheet.height));
                if is.turns % 2 == 1 {
                    (width, height) = (height, width);
                }
                (width * paper(sheet), height * paper(sheet))
            };
            // The size of the row at 100%. A page without its neighbour gets
            // no more room than the others.
            let missing = is.columns as f64 / sheets.len() as f64;
            let width = missing * sheets.iter().map(|sheet| size(sheet).0).sum::<f64>();
            let height = sheets.iter().map(|sheet| size(sheet).1).fold(0.0, f64::max);
            let by_width = free.0 / width;
            let scale = match is.zoom {
                Zoom::Auto => by_width.min(1.0),
                Zoom::Width => by_width,
                Zoom::Height => f64::from((fitted - 2 * is.margin).max(1)) / height,
                Zoom::Page => by_width.min(free.1 / height),
                Zoom::Percent(percent) => percent / 100.0,
            };
            let longest = sheets.iter().map(|sheet| size(sheet).0.max(size(sheet).1));
            let scale = scale.min(MAX_SIDE / longest.fold(0.0, f64::max));

            let side = |side: f64| (side * scale).round().max(1.0) as i32;
            let height = side(height);
            let slot = match is.paged {
                true => end..end + (height + 2 * is.margin).max(window.1),
                // The gap below the last row belongs to the ribbon too.
                false => end..end + height + if end == 0 { is.margin + is.gap } else { is.gap },
            };
            let top = match (is.paged, end) {
                (true, _) => slot.start + (slot.end - slot.start - height) / 2,
                (_, 0) => is.margin,
                _ => slot.start,
            };
            // The edges are rounded and not the widths, which could make pages
            // side by side wider than the window by a pixel.
            let edge = |place: f64| (place * scale).round() as i32;
            let mut start = 0.0;
            for (number, sheet) in sheets.iter().enumerate() {
                let (width, height) = size(sheet);
                places.push(Place {
                    left: edge(start) + number as i32 * is.margin,
                    top,
                    width: (edge(start + width) - edge(start)).max(1),
                    height: side(height),
                    percent: scale * 100.0,
                });
                start += width;
            }
            widths.push(side(width) + between);
            end = slot.end;
            rows.push(Row {
                top,
                bottom: top + height,
                slot,
            });
        }

        // Rows are centred.
        let widest = widths.iter().copied().max().unwrap_or(1);
        let width = (widest + 2 * is.margin).max(window.0);
        for (places, row) in places.chunks_mut(is.columns).zip(widths) {
            for place in places {
                place.left += (width - row) / 2;
            }
        }
        Self {
            places,
            rows,
            width,
            height: end.max(window.1),
            is,
        }
    }

    pub fn place(&self, page: usize) -> Place {
        self.places[page]
    }

    /// Whether the window shows one row of pages at a time.
    pub fn is_paged(&self) -> bool {
        self.is.paged
    }

    /// Whether pages are wider than the window.
    pub fn is_wide(&self) -> bool {
        self.width > self.is.window.0
    }

    /// The highest and the lowest position of a window that shows this row.
    fn limits(&self, row: usize) -> (i32, i32) {
        let window = self.is.window.1;
        match self.is.paged {
            true => (self.rows[row].slot.start, self.rows[row].slot.end - window),
            false => (0, self.height - window),
        }
    }

    /// The nearest position that the window can have. `page` is the page to
    /// show, by default the one in the middle.
    pub fn clamp(&self, (x, y): (i32, i32), page: Option<usize>) -> (i32, i32) {
        let row = page.map(|page| page / self.is.columns).unwrap_or_else(|| {
            let middle = y.saturating_add(self.is.window.1 / 2);
            let row = self.rows.partition_point(|row| row.slot.end <= middle);
            row.min(self.rows.len() - 1)
        });
        let (first, last) = self.limits(row);
        (
            x.clamp(0, self.width - self.is.window.0),
            y.clamp(first, last),
        )
    }

    /// Whether the window has to go to another row to move on, which is only so
    /// when it shows one row at a time.
    pub fn is_at_edge(&self, y: i32, page: usize, forward: bool) -> bool {
        let (first, last) = self.limits(page / self.is.columns);
        self.is.paged && if forward { y >= last } else { y <= first }
    }

    /// The page and those beside it.
    pub fn row(&self, page: usize) -> Range<usize> {
        let start = page - page % self.is.columns;
        start..(start + self.is.columns).min(self.places.len())
    }

    /// The page to go to from `page`, in the next or the previous row.
    pub fn beside(&self, page: usize, forward: bool) -> usize {
        let (row, last) = (page / self.is.columns, self.rows.len() - 1);
        let row = match forward {
            true if row == last => return page,
            true => row + 1,
            false => row.saturating_sub(1),
        };
        row * self.is.columns
    }

    /// Position of the window that shows `page` from its top.
    pub fn top_of(&self, page: usize) -> i32 {
        let row = &self.rows[page / self.is.columns];
        match self.is.paged {
            true => row.slot.start,
            false => row.top - self.is.margin,
        }
    }

    /// The same for the end of the page.
    pub fn end_of(&self, page: usize) -> i32 {
        self.limits(page / self.is.columns).1
    }

    /// Pages in the rows with something between the two heights.
    pub fn pages(&self, heights: Range<i32>) -> Range<usize> {
        let rows = &self.rows;
        let start = rows.partition_point(|row| row.bottom <= heights.start);
        let end = rows.partition_point(|row| row.top < heights.end);
        let page = |row: usize| (row * self.is.columns).min(self.places.len());
        page(start)..page(end.max(start))
    }

    /// The page to name in the toolbar when the window is at `top`: the first
    /// one of the row that is half visible or takes half of the window.
    pub fn current(&self, top: i32) -> usize {
        let window = self.is.window.1;
        let bottom = top + window;
        let last = self.rows.len() - 1;
        let row = if top > 0 && bottom >= self.height {
            last
        } else {
            let mut rows = self.rows.iter().enumerate();
            let main = rows.position(|(_, row)| {
                let seen = row.bottom.min(bottom) - row.top.max(top);
                seen * 2 >= (row.bottom - row.top).min(window)
            });
            main.unwrap_or_else(|| self.rows.partition_point(|row| row.bottom <= top))
        };
        row.min(last) * self.is.columns
    }

    /// The page at a point of the ribbon or the one nearest to it.
    pub fn page_at(&self, (x, y): (i32, i32)) -> usize {
        let start = self.pages(y..i32::MAX).start.min(self.places.len() - 1);
        let row = self.row(start);
        let mut others = row.clone().skip(1).rev();
        others
            .find(|&page| x >= self.places[page].left - self.is.margin / 2)
            .unwrap_or(row.start)
    }

    /// The point at `x`, `y` of the ribbon.
    pub fn anchor(&self, (x, y): (i32, i32)) -> Anchor {
        let page = self.page_at((x, y));
        let place = self.places[page];
        let split = |offset: i32, side: i32| {
            let inside = offset.clamp(0, side);
            let beyond = f64::from(offset - inside) / f64::from(self.is.margin.max(1));
            (f64::from(inside) / f64::from(side), beyond)
        };
        let x = split(x - place.left, place.width);
        let y = split(y - place.top, place.height);
        Anchor {
            page,
            part: (x.0, y.0),
            beyond: (x.1, y.1),
        }
    }

    pub fn position(&self, anchor: Anchor) -> (i32, i32) {
        let place = self.places[anchor.page];
        let offset = |part: f64, side: i32, beyond: f64| {
            (part * f64::from(side) + beyond * f64::from(self.is.margin)).round() as i32
        };
        let (part, beyond) = (anchor.part, anchor.beyond);
        (
            place.left + offset(part.0, place.width, beyond.0),
            place.top + offset(part.1, place.height, beyond.1),
        )
    }

    /// The strips that are needed to draw the ribbon between two heights.
    pub fn strips(&self, heights: Range<i32>) -> Vec<Strip> {
        let mut strips = Vec::new();
        for page in self.pages(heights.clone()) {
            let place = self.places[page];
            let size = (place.width as u32, place.height as u32);
            let step = (STRIP_BYTES / (4 * size.0)).max(64);
            let first = (heights.start - place.top).max(0) as u32 / step;
            let end = (heights.end - place.top).clamp(0, place.height) as u32;
            strips.extend((first * step..end).step_by(step as usize).map(|top| Strip {
                page,
                turns: self.is.turns,
                size,
                top,
                rows: step.min(size.1 - top),
                smoothing: self.is.smoothing,
            }));
        }
        strips
    }
}

/// The zoom that the user has typed, within the limits of the buttons.
pub fn typed_zoom(text: &str) -> Option<Zoom> {
    let number = text
        .trim()
        .trim_end_matches('%')
        .trim_end()
        .replace(',', ".");
    let percent: f64 = number.parse().ok()?;
    let (first, last) = (ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1]);
    (percent > 0.0).then(|| Zoom::Percent(percent.clamp(first, last)))
}

/// The next step of zoom after `percent`, up or down.
pub fn zoom_step(percent: f64, up: bool) -> f64 {
    // Computed sizes can miss a step by a little.
    let (low, high) = (percent * 0.99, percent * 1.01);
    let last = ZOOM_STEPS[ZOOM_STEPS.len() - 1];
    match up {
        true => ZOOM_STEPS
            .into_iter()
            .find(|&step| step > high)
            .unwrap_or(last),
        false => {
            let mut steps = ZOOM_STEPS.into_iter().rev();
            steps.find(|&step| step < low).unwrap_or(ZOOM_STEPS[0])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A4 at 300 dpi: 794 × 1123 pixels on a screen with 96 dpi.
    const A4: Sheet = Sheet {
        width: 2480,
        height: 3508,
        dpi: 300,
    };

    const RIBBON: Arrangement = Arrangement {
        zoom: Zoom::Auto,
        turns: 0,
        columns: 1,
        paged: false,
        window: (1000, 700),
        margin: 10,
        gap: 10,
        dpi: 96,
        smoothing: Smoothing::Grey,
    };

    fn layout(zoom: Zoom, window: (i32, i32)) -> Layout {
        let is = Arrangement {
            zoom,
            window,
            ..RIBBON
        };
        Layout::new(&[A4; 5], is)
    }

    #[test]
    fn auto_is_paper_size_unless_the_window_is_narrow() {
        assert_eq!(layout(Zoom::Auto, (1000, 700)).place(0).width, 794);
        assert_eq!(layout(Zoom::Auto, (500, 700)).place(0).width, 480);
        assert_eq!(layout(Zoom::Percent(100.0), (500, 700)).place(0).width, 794);
        assert_eq!(layout(Zoom::Width, (1000, 700)).place(0).width, 980);
        assert_eq!(layout(Zoom::Page, (1000, 700)).place(0).height, 680);
        assert_eq!(layout(Zoom::Height, (1000, 700)).place(0).height, 680);
        // Too wide for the window, unlike the whole page.
        assert_eq!(layout(Zoom::Height, (300, 700)).place(0).height, 680);
        assert_eq!(layout(Zoom::Page, (300, 700)).place(0).width, 280);
    }

    #[test]
    fn pages_follow_each_other() {
        let layout = layout(Zoom::Auto, (1000, 700));
        assert_eq!(layout.place(0).top, 10);
        assert_eq!(layout.place(1).top, 10 + 1123 + 10);
        assert_eq!(layout.height, 5 * 1133 + 10);
        assert_eq!(layout.width, 1000);
        assert_eq!(layout.place(0).left, 103);
        assert_eq!(layout.pages(0..700), 0..1);
        assert_eq!(layout.pages(1000..1700), 0..2);
        assert_eq!(layout.pages(1133..1143), 1..1);
        assert_eq!(layout.pages(1_000_000..1_000_001), 5..5);
        assert_eq!(
            layout.clamp((50, 1_000_000), None),
            (0, layout.height - 700)
        );
    }

    #[test]
    fn names_the_page_that_is_seen_most() {
        let layout = layout(Zoom::Auto, (1000, 700));
        assert_eq!(layout.current(0), 0);
        assert_eq!(layout.current(layout.top_of(2)), 2);
        assert_eq!(layout.current(layout.top_of(2) - 200), 2);
        assert_eq!(layout.current(layout.top_of(2) - 500), 1);
        assert_eq!(layout.current(layout.height - 700), 4);
    }

    #[test]
    fn an_anchor_keeps_its_place_in_the_page() {
        let (small, large) = (
            layout(Zoom::Page, (1000, 700)),
            layout(Zoom::Percent(400.0), (1000, 700)),
        );
        let point = (small.place(3).left + 100, small.place(3).top + 170);
        let anchor = small.anchor(point);
        assert_eq!(anchor.page, 3);
        assert_eq!(small.position(anchor), point);
        let (_, y) = large.position(anchor);
        let part = f64::from(y - large.place(3).top) / f64::from(large.place(3).height);
        assert!((part - 0.25).abs() < 0.001, "{part}");
        // The margin above a page keeps its height.
        let anchor = small.anchor((0, small.top_of(2)));
        assert_eq!(large.position(anchor).1, large.top_of(2));
        // On a screen with another scale the margin has another height.
        let is = Arrangement {
            zoom: Zoom::Page,
            margin: 25,
            gap: 25,
            dpi: 240,
            ..RIBBON
        };
        let dense = Layout::new(&[A4; 5], is);
        assert_eq!(dense.position(anchor).1, dense.top_of(2));
    }

    #[test]
    fn strips_cover_what_is_asked() {
        let layout = layout(Zoom::Percent(400.0), (1000, 700));
        let place = layout.place(1);
        let whole = layout.strips(place.top..place.top + place.height);
        let mut top = 0;
        for strip in &whole {
            assert_eq!((strip.page, strip.top), (1, top));
            assert!(strip.rows * strip.size.0 * 4 <= STRIP_BYTES);
            top += strip.rows;
        }
        assert_eq!(top, place.height as u32);
        let some = layout.strips(place.top + 1000..place.top + 1001);
        assert_eq!(some.len(), 1);
        assert!(whole.contains(&some[0]));
        assert_eq!(layout.strips(0..5), []);
    }

    #[test]
    fn reads_a_typed_zoom() {
        for (text, percent) in [
            ("150", 150.0),
            (" 75 % ", 75.0),
            ("33,3%", 33.3),
            ("1", 10.0),
            ("99999", 800.0),
        ] {
            assert_eq!(typed_zoom(text), Some(Zoom::Percent(percent)), "{text}");
        }
        for text in ["", "%", "0", "-5", "big", "nan"] {
            assert_eq!(typed_zoom(text), None, "{text}");
        }
    }

    #[test]
    fn steps_through_the_zoom_levels() {
        assert_eq!(zoom_step(99.9, true), 110.0);
        assert_eq!(zoom_step(100.1, false), 90.0);
        assert_eq!(zoom_step(47.0, true), 50.0);
        assert_eq!(zoom_step(800.0, true), 800.0);
        assert_eq!(zoom_step(10.0, false), 10.0);
    }

    #[test]
    fn odd_sizes_do_no_harm() {
        let sheets = [
            Sheet::new(0, 0, 0),
            Sheet::new(65535, 1, 25),
            Sheet::new(1, 65535, 9999),
        ];
        for zoom in [Zoom::Auto, Zoom::Width, Zoom::Page, Zoom::Percent(800.0)] {
            for window in [(0, 0), (1, 1), (5, 5000)] {
                for (columns, paged) in [(1, false), (1, true), (2, false), (2, true)] {
                    let layout = Layout::new(
                        &sheets,
                        Arrangement {
                            zoom,
                            columns,
                            paged,
                            window,
                            ..RIBBON
                        },
                    );
                    for page in 0..3 {
                        let place = layout.place(page);
                        assert!((1..=16384).contains(&place.width));
                        assert!((1..=16384).contains(&place.height));
                        layout.clamp((0, 0), Some(page));
                    }
                    layout.strips(0..layout.height);
                    layout.current(layout.clamp((0, i32::MAX), None).1);
                    layout.position(layout.anchor((i32::MAX / 2, i32::MAX / 2)));
                }
            }
        }
    }

    #[test]
    fn a_scroll_bar_does_not_come_and_go_forever() {
        const FULL: i32 = 700;
        const BAR: i32 = 17;
        let mut ends = [0; 2];
        for width in 1..1000 {
            for start in [false, true] {
                // What Windows does: the bar changes the height of the window,
                // which asks for another layout.
                let layout = |bar: bool| {
                    let window = (width, FULL - if bar { BAR } else { 0 });
                    let is = Arrangement {
                        zoom: Zoom::Height,
                        window,
                        ..RIBBON
                    };
                    (Layout::with_bar(&[A4; 5], is, FULL, BAR), window)
                };
                let bar = layout(start).0.is_wide();
                let (layout, window) = layout(bar);
                assert_eq!(layout.is_wide(), bar, "width {width}");
                assert!(layout.place(0).height <= window.1 - 20, "width {width}");
                assert!(layout.place(0).height >= FULL - BAR - 20, "width {width}");
                ends[usize::from(bar)] += 1;
            }
        }
        assert!(ends[0] > 0 && ends[1] > 0);
    }

    #[test]
    fn fitted_pages_are_not_wider_than_the_window() {
        let sheets: Vec<_> = (0..40)
            .map(|page| Sheet::new(1000 + page * 37, 1500 + page * 11, 300))
            .collect();
        for zoom in [Zoom::Width, Zoom::Page, Zoom::Auto] {
            for columns in [1, 2] {
                for width in 300..340 {
                    let is = Arrangement {
                        zoom,
                        columns,
                        window: (width, 700),
                        ..RIBBON
                    };
                    let layout = Layout::new(&sheets, is);
                    assert!(!layout.is_wide(), "{zoom:?}, {columns}, {width}");
                    // One more page, without a neighbour.
                    let layout = Layout::new(&sheets[..39], is);
                    assert!(!layout.is_wide(), "{zoom:?}, {columns}, {width}");
                }
            }
        }
    }

    #[test]
    fn turned_pages_change_their_sides() {
        let is = Arrangement {
            zoom: Zoom::Percent(100.0),
            turns: 1,
            ..RIBBON
        };
        let layout = Layout::new(&[A4; 5], is);
        let place = layout.place(0);
        assert_eq!((place.width, place.height), (1123, 794));
        let strip = layout.strips(0..100)[0];
        assert_eq!((strip.turns, strip.size), (1, (1123, 794)));
        let layout = Layout::new(&[A4; 5], Arrangement { turns: 2, ..is });
        assert_eq!((layout.place(0).width, layout.place(0).height), (794, 1123));
    }

    #[test]
    fn two_pages_stand_side_by_side() {
        let is = Arrangement {
            columns: 2,
            window: (2000, 700),
            ..RIBBON
        };
        let layout = Layout::new(&[A4; 5], is);
        let (left, right) = (layout.place(0), layout.place(1));
        assert_eq!((left.width, left.top), (794, 10));
        assert_eq!((right.left, right.top), (left.left + 794 + 10, 10));
        // Centred, with the same room on both sides.
        assert_eq!(left.left, 2000 - right.left - 794);
        assert_eq!(layout.place(2).top, 10 + 1123 + 10);
        // The last page stands alone, on its side and in the same size.
        let last = layout.place(4);
        assert_eq!((last.left, last.width), (left.left, 794));
        assert_eq!(layout.pages(0..700), 0..2);
        assert_eq!(layout.pages(0..1_000_000), 0..5);
        assert_eq!(layout.current(layout.top_of(3)), 2);
        assert_eq!(layout.page_at((right.left + 5, 100)), 1);
        assert_eq!(layout.page_at((left.left + 5, 1200)), 2);
        assert_eq!(layout.page_at((1999, layout.height)), 4);
        assert_eq!((layout.beside(1, true), layout.beside(3, false)), (2, 0));
        assert_eq!(layout.beside(4, true), 4);

        // Both fit in a narrow window, or in a low one.
        let narrow = Arrangement {
            window: (1000, 700),
            ..is
        };
        assert_eq!(Layout::new(&[A4; 5], narrow).place(1).width, 485);
        let whole = Arrangement {
            zoom: Zoom::Page,
            ..is
        };
        assert_eq!(Layout::new(&[A4; 5], whole).place(1).height, 680);
    }

    #[test]
    fn shows_one_page_at_a_time() {
        let is = Arrangement {
            zoom: Zoom::Page,
            paged: true,
            ..RIBBON
        };
        let layout = Layout::new(&[A4; 5], is);
        assert_eq!(layout.height, 5 * 700);
        for page in 0..5 {
            let top = layout.top_of(page);
            assert_eq!(top, page as i32 * 700);
            assert_eq!(layout.pages(top..top + 700), page..page + 1);
            assert_eq!(layout.current(top), page);
        }
        // Never between two pages.
        assert_eq!(layout.clamp((0, 200), None).1, 0);
        assert_eq!(layout.clamp((0, 400), None).1, 700);
        assert_eq!(layout.clamp((0, 400), Some(0)).1, 0);
        assert_eq!(layout.clamp((0, i32::MAX), None).1, 4 * 700);

        // A page that is higher than the window can be scrolled.
        let large = Layout::new(
            &[A4; 5],
            Arrangement {
                zoom: Zoom::Width,
                ..is
            },
        );
        let (top, end) = (large.top_of(1), large.end_of(1));
        assert_eq!(end - top, large.place(1).height + 20 - 700);
        assert_eq!(large.clamp((0, top + 50), Some(1)).1, top + 50);
        assert_eq!(large.clamp((0, end + 50), Some(1)).1, end);
        assert!(large.is_at_edge(end, 1, true) && !large.is_at_edge(end, 1, false));
        assert!(large.is_at_edge(top, 1, false) && !large.is_at_edge(top, 1, true));
    }
}
