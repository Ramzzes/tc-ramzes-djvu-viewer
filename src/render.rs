//! Rendering of page strips.

use djvu_rs::Rotation;
use djvu_rs::djvu_document::DjVuPage;
use djvu_rs::djvu_render::{
    CancelToken, RenderError, RenderOptions, RenderRect, RenderRequest, UserRotation,
};

use crate::lang::strings;
use crate::layout::{Sheet, Strip};
use crate::scale::{Region, Scaler, merge, rotate};

/// Largest page the plugin decodes. The memory for a colour page grows with its
/// own size, not with the size of the window: 62 megapixels take 180 MB.
#[cfg(target_pointer_width = "64")]
const MAX_PAGE_PIXELS: u64 = 256_000_000;
#[cfg(not(target_pointer_width = "64"))]
const MAX_PAGE_PIXELS: u64 = 64_000_000;

/// A rendered strip of a page.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// BGRA, top row first.
    pub pixels: Vec<u8>,
    /// Why the page is shown without some of its parts.
    pub warning: Option<String>,
}

#[derive(Debug)]
pub enum Failure {
    Cancelled,
    Message(String),
}

impl<E: std::error::Error> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::Message(error.to_string())
    }
}

/// Size and resolution of a page, turned the way it is shown.
pub fn sheet(page: &DjVuPage) -> Sheet {
    let (width, height) = (page.width().into(), page.height().into());
    let (width, height) = turn(page.rotation(), (width, height));
    Sheet::new(width, height, page.dpi().into())
}

/// Swaps the sides if `rotation` does.
fn turn(rotation: Rotation, (width, height): (u32, u32)) -> (u32, u32) {
    match rotation {
        Rotation::None | Rotation::Rot180 => (width, height),
        Rotation::Cw90 | Rotation::Ccw90 => (height, width),
    }
}

/// The rotation of a page after the user has turned it.
fn turned(rotation: Rotation, turns: u8) -> Rotation {
    const ORDER: [Rotation; 4] = [
        Rotation::None,
        Rotation::Cw90,
        Rotation::Rot180,
        Rotation::Ccw90,
    ];
    let own = ORDER.iter().position(|&own| own == rotation);
    ORDER[(own.unwrap_or(0) + usize::from(turns)) % 4]
}

/// Renders one strip of `page`.
///
/// A damaged page is rendered once more without the parts that cannot be
/// decoded, and the picture says so in its warning.
pub fn render(page: &DjVuPage, strip: Strip, cancel: &CancelToken) -> Result<Picture, Failure> {
    match attempt(page, strip, cancel, false) {
        Err(Failure::Message(message)) => {
            let picture = attempt(page, strip, cancel, true)?;
            Ok(Picture {
                warning: Some(message),
                ..picture
            })
        }
        result => result,
    }
}

fn attempt(
    page: &DjVuPage,
    strip: Strip,
    cancel: &CancelToken,
    permissive: bool,
) -> Result<Picture, Failure> {
    let own = (u32::from(page.width()), u32::from(page.height()));
    if own.0 == 0 || own.1 == 0 {
        return Err(Failure::Message(strings().page_without_size.into()));
    }
    let pixels = u64::from(own.0) * u64::from(own.1);
    if pixels > MAX_PAGE_PIXELS {
        let (pixels, limit) = (pixels / 1_000_000, MAX_PAGE_PIXELS / 1_000_000);
        let message = strings().page_too_large;
        return Err(Failure::Message(format!("{message}: {pixels} > {limit}")));
    }

    // Rows come as the page is stored, so its rotation is undone here and
    // applied to the finished strip, which is much smaller.
    let upright = match page.rotation() {
        Rotation::None => UserRotation::None,
        Rotation::Cw90 => UserRotation::Ccw90,
        Rotation::Rot180 => UserRotation::Rot180,
        Rotation::Ccw90 => UserRotation::Cw90,
    };
    let rotation = turned(page.rotation(), strip.turns);
    // Each stripe of the screen needs a column of its own.
    let columns = strip.size.0 * strip.smoothing.columns();
    let stored = turn(rotation, (columns, strip.size.1));
    let rows = strip.top..strip.top + strip.rows;
    let region = match rotation {
        Rotation::None => Region {
            columns: 0..stored.0,
            rows,
        },
        Rotation::Rot180 => Region {
            columns: 0..stored.0,
            rows: stored.1 - rows.end..stored.1 - rows.start,
        },
        Rotation::Cw90 => Region {
            columns: rows,
            rows: 0..stored.1,
        },
        Rotation::Ccw90 => Region {
            columns: stored.0 - rows.end..stored.0 - rows.start,
            rows: 0..stored.1,
        },
    };
    let piece = (region.columns.len() as u32, region.rows.len() as u32);

    let mut scaler = Scaler::new(own, stored, &region)?;
    let needs = scaler.needs();
    let source = RenderRect {
        x: needs.columns.start,
        y: needs.rows.start,
        width: needs.columns.len() as u32,
        height: needs.rows.len() as u32,
    };
    let options = RenderOptions::new(own.0, own.1)
        .with_rotation(upright)
        .with_permissive(permissive);
    let result = RenderRequest::new(options)
        .region(source)
        .cancel(cancel.clone())
        .rows(page, |_, row| {
            // The library checks the token only between its stages.
            if !cancel.is_cancelled() {
                scaler.push(row);
            }
        });
    if cancel.is_cancelled() || matches!(result, Err(RenderError::Cancelled)) {
        return Err(Failure::Cancelled);
    }
    result?;
    Ok(Picture {
        width: strip.size.0,
        height: strip.rows,
        pixels: merge(
            rotate(scaler.finish(), piece, rotation)?,
            strip.size.0,
            strip.smoothing,
        )?,
        warning: None,
    })
}

#[cfg(test)]
mod tests {
    use djvu_rs::djvu_document::DjVuDocument;
    use djvu_rs::djvu_render::render_pixmap;

    use crate::scale::Smoothing;

    use super::*;

    /// At the page's own size nothing is scaled, so the picture has to match
    /// what the library draws, for every rotation and every turn.
    #[test]
    fn matches_the_library_at_full_size() {
        for (name, expected) in [
            ("boy_jb2.djvu", Rotation::None),
            ("boy_jb2_rotate90.djvu", Rotation::Cw90),
            ("boy_jb2_rotate180.djvu", Rotation::Rot180),
            ("boy_jb2_rotate270.djvu", Rotation::Ccw90),
            ("cyrillic_simonovich_co2.djvu", Rotation::None),
        ] {
            let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
            let document = DjVuDocument::parse(&std::fs::read(path).unwrap()).unwrap();
            let page = document.page(0).unwrap();
            assert_eq!(page.rotation(), expected, "{name}");
            for (turns, rotation) in [
                (0, UserRotation::None),
                (1, UserRotation::Cw90),
                (2, UserRotation::Rot180),
                (3, UserRotation::Ccw90),
            ] {
                let options = RenderOptions::new(page.width().into(), page.height().into());
                let mut reference = render_pixmap(page, &options.with_rotation(rotation)).unwrap();
                for pixel in reference.data.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                let size = (reference.width, reference.height);
                let mut shown = sheet(page);
                if turns % 2 == 1 {
                    (shown.width, shown.height) = (shown.height, shown.width);
                }
                assert_eq!((shown.width, shown.height), size, "{name}");
                // In strips, as the window asks for it.
                let mut pixels = Vec::new();
                for top in (0..size.1).step_by(100) {
                    let strip = Strip {
                        page: 0,
                        turns,
                        size,
                        top,
                        rows: (size.1 - top).min(100),
                        smoothing: Smoothing::Grey,
                    };
                    let picture = render(page, strip, &CancelToken::new()).unwrap();
                    assert_eq!((picture.width, picture.height), (size.0, strip.rows));
                    assert!(picture.warning.is_none());
                    pixels.extend(picture.pixels);
                }
                assert!(pixels == reference.data, "{name}, {turns} turns");
            }
        }
    }

    /// Turned pages have their stripes from left to right, too: the green one is
    /// the grey picture, and the others differ from it.
    #[test]
    fn stripes_do_not_turn_with_the_page() {
        let name = "cyrillic_simonovich_co2.djvu";
        let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
        let document = DjVuDocument::parse(&std::fs::read(path).unwrap()).unwrap();
        let page = document.page(2).unwrap();
        for turns in 0..4 {
            let size = if turns % 2 == 0 {
                (300, 430)
            } else {
                (430, 300)
            };
            let picture = |smoothing| {
                let strip = Strip {
                    page: 2,
                    turns,
                    size,
                    top: 40,
                    rows: 200,
                    smoothing,
                };
                render(page, strip, &CancelToken::new()).unwrap().pixels
            };
            let (grey, rgb) = (picture(Smoothing::Grey), picture(Smoothing::Rgb));
            assert_eq!(grey.len(), rgb.len());
            let bgr = picture(Smoothing::Bgr);
            let mut coloured = 0;
            let pixels = grey.as_chunks::<4>().0.iter();
            let others = rgb.as_chunks::<4>().0.iter().zip(bgr.as_chunks::<4>().0);
            for (grey, (rgb, bgr)) in pixels.zip(others) {
                assert!(grey[1].abs_diff(rgb[1]) <= 1, "{grey:?} {rgb:?}");
                assert_eq!([rgb[2], rgb[1], rgb[0]], bgr[..3], "a scan without colours");
                coloured += usize::from(rgb[0].abs_diff(rgb[2]) > 40);
            }
            assert!(coloured > 1000, "{coloured} after {turns} turns");
        }
    }

    #[test]
    fn stops_when_cancelled() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/boy_jb2.djvu");
        let document = DjVuDocument::parse(&std::fs::read(path).unwrap()).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let strip = Strip {
            page: 0,
            turns: 0,
            size: (10, 10),
            top: 0,
            rows: 10,
            smoothing: Smoothing::Grey,
        };
        let result = render(document.page(0).unwrap(), strip, &cancel);
        assert!(matches!(result, Err(Failure::Cancelled)));
    }
}
