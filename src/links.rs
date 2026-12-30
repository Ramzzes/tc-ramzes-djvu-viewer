//! Links on the pages.

use std::ptr::null;

use djvu_rs::Rotation;
use djvu_rs::annotation::{AreaRect, Shape};
use djvu_rs::djvu_document::DjVuPage;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::w;

use crate::gdi::wide;
use crate::outline::Names;
use crate::text::{self, Area};

/// A page with more links than this is not from an honest author.
const MAX_LINKS: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Page(usize),
    /// An address on the web.
    Web(String),
}

/// Places are parts of the page as it is shown before the user turns it.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub target: Target,
    pub area: Area,
    outline: Outline,
}

#[derive(Debug, Clone, PartialEq)]
enum Outline {
    Rect,
    Oval,
    Polygon(Vec<(f32, f32)>),
}

/// The links of a page that lead somewhere.
pub fn read(page: &DjVuPage, number: usize, names: &Names) -> Vec<Link> {
    let links = page.hyperlinks().unwrap_or_default().into_iter();
    let links = links.filter_map(|link| {
        let target = target(&link.url, number, names)?;
        // The origin of the file is the lower left corner.
        let side = |side: u16| f32::from(side.max(1));
        let turns = match page.rotation() {
            Rotation::None => 0,
            Rotation::Cw90 => 1,
            Rotation::Rot180 => 2,
            Rotation::Ccw90 => 3,
        };
        let point = |x: i32, y: i32| {
            let (x, y) = (
                x as f32 / side(page.width()),
                y as f32 / side(page.height()),
            );
            text::turn_point((x, 1.0 - y), turns)
        };
        let corners = |rect: &AreaRect| {
            let far = |start: i32, length: u32| {
                start.saturating_add(i32::try_from(length).unwrap_or(i32::MAX))
            };
            let (right, top) = (far(rect.x, rect.width), far(rect.y, rect.height));
            vec![point(rect.x, rect.y), point(right, top)]
        };
        let (points, outline) = match &link.shape {
            Shape::Rect(rect) | Shape::Text(rect) => (corners(rect), Outline::Rect),
            Shape::Oval(rect) => (corners(rect), Outline::Oval),
            Shape::Poly(points) => {
                let points: Vec<_> = points.iter().map(|&(x, y)| point(x, y)).collect();
                (points.clone(), Outline::Polygon(points))
            }
            // Too thin for a mouse.
            Shape::Line(..) => return None,
        };
        let first = *points.first()?;
        let area = points
            .iter()
            .fold([first.0, first.1, first.0, first.1], |area, point| {
                [
                    area[0].min(point.0),
                    area[1].min(point.1),
                    area[2].max(point.0),
                    area[3].max(point.1),
                ]
            });
        Some(Link {
            target,
            area: area.map(|place| place.clamp(0.0, 1.0)),
            outline,
        })
    });
    links.take(MAX_LINKS).collect()
}

fn target(url: &str, page: usize, names: &Names) -> Option<Target> {
    let url = url.trim();
    if url.starts_with('#') {
        return names.find(url, Some(page)).map(Target::Page);
    }
    // Anything else could start a program.
    let scheme = url.split_once("://")?.0;
    let is_web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    let is_clean = !url.contains(|letter: char| letter.is_control() || letter.is_whitespace());
    (is_web && is_clean).then(|| Target::Web(url.into()))
}

impl Link {
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        let [left, top, right, bottom] = self.area;
        if !(left..=right).contains(&x) || !(top..=bottom).contains(&y) {
            return false;
        }
        match &self.outline {
            Outline::Rect => true,
            Outline::Oval => {
                let half = |start: f32, end: f32| ((end - start) / 2.0).max(f32::MIN_POSITIVE);
                let across = (x - (left + right) / 2.0) / half(left, right);
                let down = (y - (top + bottom) / 2.0) / half(top, bottom);
                across.hypot(down) <= 1.0
            }
            Outline::Polygon(points) => {
                let ends = points.iter().skip(1).chain(points.first());
                let crossed = points.iter().zip(ends).filter(|(start, end)| {
                    let between = (start.1 > y) != (end.1 > y);
                    between && {
                        let along = (y - start.1) / (end.1 - start.1);
                        x < start.0 + (end.0 - start.0) * along
                    }
                });
                crossed.count() % 2 == 1
            }
        }
    }
}

/// Opens an address in the browser.
pub fn open(owner: HWND, address: &str) {
    let address = wide(address);
    // SAFETY: the strings are zero-terminated.
    unsafe {
        ShellExecuteW(
            owner,
            w!("open"),
            address.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pages_and_the_web_are_targets() {
        let names = Names::plain(10);
        let to = |url: &str| target(url, 4, &names);
        assert_eq!(to("#3"), Some(Target::Page(2)));
        assert_eq!(to("#+1"), Some(Target::Page(5)));
        assert_eq!(to("#-2"), Some(Target::Page(2)));
        assert_eq!(to("#+9"), None);
        assert_eq!(to("#-5"), None);
        assert_eq!(to("#99"), None);
        let web = |url: &str| Some(Target::Web(url.into()));
        assert_eq!(
            to(" https://example.com/a?b=c#d "),
            web("https://example.com/a?b=c#d")
        );
        assert_eq!(to("HTTP://example.com"), web("HTTP://example.com"));
        for url in [
            "",
            "file:///c:/windows/system32/calc.exe",
            "file://server/share/a.exe",
            "c:\\windows\\system32\\calc.exe",
            "\\\\server\\share\\a.exe",
            "calc.exe",
            "javascript:alert(1)",
            "ms-settings://x",
            "https://example.com/ --flag",
            "https://example.com/\nx",
            "other.djvu#3",
        ] {
            assert_eq!(to(url), None, "{url:?}");
        }
    }

    #[test]
    fn reads_the_links_of_a_page() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/cyrillic_simonovich_co2.djvu"
        );
        let document = djvu_rs::DjVuDocument::parse(&std::fs::read(path).unwrap()).unwrap();
        let links = read(document.page(0).unwrap(), 0, &Names::read(&document));
        // The third one of the file starts a program and is left out.
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target, Target::Page(4));
        assert_eq!(links[0].area, [0.0, 0.5, 1.0, 1.0]);
        assert!(matches!(&links[1].target, Target::Web(address) if address.starts_with("https:")));
        assert!(links[1].contains((0.5, 0.22)) && !links[1].contains((0.5, 0.3)));
    }

    #[test]
    fn knows_what_is_inside_of_every_shape() {
        let link = |outline| Link {
            target: Target::Page(0),
            area: [0.2, 0.2, 0.6, 0.4],
            outline,
        };
        let rect = link(Outline::Rect);
        assert!(rect.contains((0.21, 0.21)) && !rect.contains((0.7, 0.3)));
        let oval = link(Outline::Oval);
        assert!(oval.contains((0.4, 0.3)) && !oval.contains((0.21, 0.21)));
        let points = vec![(0.2, 0.2), (0.6, 0.2), (0.2, 0.4)];
        let triangle = link(Outline::Polygon(points));
        assert!(triangle.contains((0.25, 0.25)) && !triangle.contains((0.55, 0.38)));
    }
}
