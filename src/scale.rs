//! Scaling of page rows to the size of the window.
//!
//! djvu-rs can scale by itself, but its fast mode drops thin strokes of small
//! text and shifts the page a little, and its Lanczos mode holds the whole page
//! in memory at full size. Here the page comes row by row in its own resolution
//! and every output pixel is the average of the area it covers.

use std::collections::TryReserveError;
use std::ops::Range;

use djvu_rs::Rotation;

/// Bytes per pixel, on both sides.
const PIXEL: usize = 4;

/// Columns and rows of a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub columns: Range<u32>,
    pub rows: Range<u32>,
}

/// Source pixels that one output pixel covers, with their weights.
struct Span {
    first: usize,
    last: usize,
    first_weight: f32,
    last_weight: f32,
}

/// Takes RGBA rows from top to bottom and produces BGRA pixels, the order that
/// Windows bitmaps have.
pub struct Scaler {
    needs: Region,
    source_height: u64,
    target_height: u64,
    spans: Vec<Span>,
    /// Weight of a source pixel that lies wholly inside a span.
    inner_weight: f32,
    line: Vec<[f32; PIXEL]>,
    sum: Vec<[f32; PIXEL]>,
    next_row: u64,
    /// The first and the last output row, in the units of [`Self::push`].
    limits: Range<u64>,
    pixels: Vec<u8>,
    length: usize,
}

/// The source pixels under `part` of the output.
fn covered(part: &Range<u32>, source: u32, target: u32) -> Range<u32> {
    let (source, target) = (u64::from(source), u64::from(target));
    let start = u64::from(part.start) * source / target;
    let end = (u64::from(part.end) * source).div_ceil(target);
    start as u32..end as u32
}

impl Scaler {
    /// Prepares to scale a picture of `source` pixels to `target` pixels and to
    /// keep `region` of the result. All sides must be at least 1.
    pub fn new(
        source: (u32, u32),
        target: (u32, u32),
        region: &Region,
    ) -> Result<Self, TryReserveError> {
        let (source_width, target_width) = (u64::from(source.0), u64::from(target.0));
        let width = region.columns.len();
        let length = width * region.rows.len() * PIXEL;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(length)?;
        let needs = Region {
            columns: covered(&region.columns, source.0, target.0),
            rows: covered(&region.rows, source.1, target.1),
        };

        // Positions are counted in 1/target_width of a source pixel, so they
        // are whole numbers and an output pixel is source_width units wide.
        let weight = |units: u64| units as f32 / source_width as f32;
        let offset = u64::from(needs.columns.start);
        let spans = region.columns.clone().map(|x| {
            let start = u64::from(x) * source_width;
            let end = start + source_width;
            let (first, last) = (start / target_width, (end - 1) / target_width);
            let (first_units, last_units) = if first == last {
                (end - start, 0)
            } else {
                (
                    (first + 1) * target_width - start,
                    end - last * target_width,
                )
            };
            Span {
                first: (first - offset) as usize,
                last: (last - offset) as usize,
                first_weight: weight(first_units),
                last_weight: weight(last_units),
            }
        });
        let (source_height, target_height) = (u64::from(source.1), u64::from(target.1));
        let limit = |row: u32| u64::from(row) * source_height;
        Ok(Self {
            source_height,
            target_height,
            spans: spans.collect(),
            inner_weight: weight(target_width),
            line: vec![[0.0; PIXEL]; width],
            sum: vec![[0.0; PIXEL]; width],
            next_row: needs.rows.start.into(),
            limits: limit(region.rows.start)..limit(region.rows.end),
            needs,
            pixels,
            length,
        })
    }

    /// The part of the source to feed to [`Self::push`], row by row.
    pub fn needs(&self) -> &Region {
        &self.needs
    }

    /// Adds the next source row.
    pub fn push(&mut self, row: &[u8]) {
        let (row, _) = row.as_chunks::<PIXEL>();
        for (out, span) in self.line.iter_mut().zip(&self.spans) {
            let mut inner = [0u32; PIXEL];
            for pixel in row.get(span.first + 1..span.last).unwrap_or_default() {
                for channel in 0..PIXEL {
                    inner[channel] += u32::from(pixel[channel]);
                }
            }
            let (first, last) = (row[span.first], row[span.last]);
            for channel in 0..PIXEL {
                out[channel] = f32::from(first[channel]) * span.first_weight
                    + inner[channel] as f32 * self.inner_weight
                    + f32::from(last[channel]) * span.last_weight;
            }
        }

        // The same units as above, for heights.
        let start = self.next_row * self.target_height;
        let end = (start + self.target_height).min(self.limits.end);
        let mut position = start.max(self.limits.start);
        while position < end {
            let border = (position / self.source_height + 1) * self.source_height;
            let step = end.min(border) - position;
            let weight = step as f32 / self.source_height as f32;
            for (sum, line) in self.sum.iter_mut().zip(&self.line) {
                for channel in 0..PIXEL {
                    sum[channel] += line[channel] * weight;
                }
            }
            position += step;
            if position == border {
                self.emit();
            }
        }
        self.next_row += 1;
    }

    fn emit(&mut self) {
        for sum in &mut self.sum {
            // A float to integer cast saturates.
            let [red, green, blue, _] = sum.map(|value| (value + 0.5) as u8);
            self.pixels.extend([blue, green, red, 255]);
            *sum = [0.0; PIXEL];
        }
    }

    /// The finished picture. Rows that never came are white.
    pub fn finish(mut self) -> Vec<u8> {
        self.pixels.resize(self.length, 255);
        self.pixels
    }
}

/// How the edges on a page are smoothed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Smoothing {
    /// Every pixel is the average of the area that it covers.
    #[default]
    Grey,
    /// The same for each of the three coloured stripes that a pixel of a flat
    /// screen consists of, from left to right.
    Rgb,
    Bgr,
}

impl Smoothing {
    /// How many columns [`merge`] needs for one pixel.
    pub fn columns(self) -> u32 {
        match self {
            Self::Grey => 1,
            Self::Rgb | Self::Bgr => 3,
        }
    }
}

/// Makes one pixel out of three columns. Every colour is averaged over the width
/// of a whole pixel around its own stripe, so that grey areas stay grey.
pub fn merge(
    pixels: Vec<u8>,
    width: u32,
    smoothing: Smoothing,
) -> Result<Vec<u8>, TryReserveError> {
    // The bytes are in the order blue, green, red.
    let shifts: [isize; 3] = match smoothing {
        Smoothing::Grey => return Ok(pixels),
        Smoothing::Rgb => [1, 0, -1],
        Smoothing::Bgr => [-1, 0, 1],
    };
    let columns = width as usize * 3;
    let mut merged = Vec::new();
    merged.try_reserve_exact(pixels.len() / 3)?;
    let (source, _) = pixels.as_chunks::<PIXEL>();
    for row in source.chunks_exact(columns) {
        for x in 0..width as usize {
            let mut pixel = [255; PIXEL];
            for (channel, shift) in shifts.into_iter().enumerate() {
                let sum: u32 = (-1..=1)
                    .map(|near| {
                        let column = (x * 3 + 1).saturating_add_signed(shift + near);
                        u32::from(row[column.min(columns - 1)][channel])
                    })
                    .sum();
                pixel[channel] = ((sum + 1) / 3) as u8;
            }
            merged.extend_from_slice(&pixel);
        }
    }
    Ok(merged)
}

/// Turns a picture of `width` × `height` pixels.
pub fn rotate(
    pixels: Vec<u8>,
    (width, height): (u32, u32),
    rotation: Rotation,
) -> Result<Vec<u8>, TryReserveError> {
    let (width, height) = (width as usize, height as usize);
    let source = |x: usize, y: usize| {
        let start = (y * width + x) * PIXEL;
        &pixels[start..start + PIXEL]
    };
    let mut turned = Vec::new();
    match rotation {
        Rotation::None => return Ok(pixels),
        Rotation::Cw90 => {
            turned.try_reserve_exact(pixels.len())?;
            for x in 0..width {
                for y in (0..height).rev() {
                    turned.extend_from_slice(source(x, y));
                }
            }
        }
        Rotation::Rot180 => {
            turned.try_reserve_exact(pixels.len())?;
            for y in (0..height).rev() {
                for x in (0..width).rev() {
                    turned.extend_from_slice(source(x, y));
                }
            }
        }
        Rotation::Ccw90 => {
            turned.try_reserve_exact(pixels.len())?;
            for x in (0..width).rev() {
                for y in 0..height {
                    turned.extend_from_slice(source(x, y));
                }
            }
        }
    }
    Ok(turned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(source: (u32, u32), target: (u32, u32), pixels: &[[u8; 4]]) -> Vec<[u8; 4]> {
        let region = Region {
            columns: 0..target.0,
            rows: 0..target.1,
        };
        let mut scaler = Scaler::new(source, target, &region).unwrap();
        for row in pixels.chunks_exact(source.0 as usize) {
            scaler.push(row.as_flattened());
        }
        assert_eq!(scaler.pixels.len(), scaler.length, "rows are missing");
        scaler.finish().as_chunks::<4>().0.to_vec()
    }

    #[test]
    fn same_size_only_swaps_red_and_blue() {
        let source = [
            [1, 2, 3, 255],
            [4, 5, 6, 255],
            [7, 8, 9, 255],
            [250, 251, 252, 255],
        ];
        let expected = [
            [3, 2, 1, 255],
            [6, 5, 4, 255],
            [9, 8, 7, 255],
            [252, 251, 250, 255],
        ];
        assert_eq!(scale((2, 2), (2, 2), &source), expected);
    }

    #[test]
    fn flat_colour_stays_flat_at_any_ratio() {
        for source in [(1, 1), (7, 5), (100, 33), (641, 479)] {
            for target in [(1, 1), (3, 4), (99, 34), (640, 480)] {
                let pixels = vec![[10, 200, 255, 255]; (source.0 * source.1) as usize];
                let scaled = scale(source, target, &pixels);
                assert_eq!(scaled.len(), (target.0 * target.1) as usize);
                assert!(scaled.iter().all(|&pixel| pixel == [255, 200, 10, 255]));
            }
        }
    }

    #[test]
    fn stripes_keep_grey_and_move_edges() {
        let [black, white] = [[0, 0, 0, 255], [255; 4]];
        let flat = [[90, 90, 90, 255]; 12].as_flattened().to_vec();
        for smoothing in [Smoothing::Rgb, Smoothing::Bgr] {
            let merged = merge(flat.clone(), 4, smoothing).unwrap();
            assert_eq!(merged, flat[..16]);
        }
        assert_eq!(merge(flat.clone(), 12, Smoothing::Grey).unwrap(), flat);
        // Two pixels, black up to the middle of the first one.
        let edge = [black, black, white, white, white, white];
        let edge = edge.as_flattened().to_vec();
        // The left stripe is darker than the right one.
        let rgb = merge(edge.clone(), 2, Smoothing::Rgb).unwrap();
        assert_eq!(rgb, [170, 85, 0, 255, 255, 255, 170 + 85, 255]);
        let bgr = merge(edge, 2, Smoothing::Bgr).unwrap();
        assert_eq!(bgr, [0, 85, 170, 255, 255, 255, 255, 255]);
    }

    #[test]
    fn pixels_are_averaged_by_area() {
        let [black, white] = [[0, 0, 0, 255], [255; 4]];
        // Three pixels into two: the middle one is shared equally.
        let scaled = scale((3, 1), (2, 1), &[black, white, white]);
        assert_eq!(scaled, [[85, 85, 85, 255], white]);
        assert_eq!(
            scale((1, 3), (1, 1), &[black, white, white]),
            [[170, 170, 170, 255]]
        );
    }

    #[test]
    fn a_region_equals_the_same_part_of_the_whole() {
        let source = (37, 53);
        let pixels: Vec<[u8; 4]> = (0..source.0 * source.1)
            .map(|i| [(i * 7) as u8, (i * 13) as u8, (i * 29) as u8, 255])
            .collect();
        for target in [(20, 31), (37, 53), (80, 100)] {
            let whole = scale(source, target, &pixels);
            let region = Region {
                columns: 3..target.0 - 2,
                rows: 5..target.1 - 7,
            };
            let mut scaler = Scaler::new(source, target, &region).unwrap();
            let needs = scaler.needs().clone();
            for y in needs.rows {
                let row = (y * source.0) as usize;
                let columns = needs.columns.start as usize..needs.columns.end as usize;
                scaler.push(pixels[row..][columns].as_flattened());
            }
            let part = scaler.finish();
            let mut part = part.as_chunks::<4>().0.iter();
            for y in region.rows {
                for x in region.columns.clone() {
                    let expected = whole[(y * target.0 + x) as usize];
                    assert_eq!(part.next(), Some(&expected), "{target:?} {x} {y}");
                }
            }
            assert_eq!(part.next(), None);
        }
    }
}
