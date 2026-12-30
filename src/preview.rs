//! Small pictures of the first pages, which Total Commander shows in its list
//! of files.

use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use djvu_rs::djvu_render::CancelToken;
use windows_sys::Win32::Graphics::Gdi::HBITMAP;

use crate::layout::{Sheet, Strip};
use crate::render::{Picture, render, sheet};
use crate::scale::Smoothing;
use crate::{document, gdi, module, worker};

/// How long Total Commander waits for one picture. It asks from a thread of its
/// own, one file after another.
#[cfg(not(feature = "selftest"))]
const PATIENCE: Duration = Duration::from_secs(10);
#[cfg(feature = "selftest")]
const PATIENCE: Duration = Duration::from_secs(1);

/// How many pages may be in work. More than one, so that a page that takes too
/// long does not hold up the next files.
#[cfg(target_pointer_width = "64")]
const THREADS: usize = 4;
#[cfg(not(target_pointer_width = "64"))]
const THREADS: usize = 2;

/// Larger pictures are not small any more.
const MAX_SIDE: u32 = 4096;

static BUSY: Mutex<usize> = Mutex::new(0);
static FREED: Condvar = Condvar::new();

/// The right to work on a page.
struct Turn(());

impl Turn {
    fn wait(patience: Duration) -> Option<Self> {
        let busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        let result = FREED.wait_timeout_while(busy, patience, |busy| *busy >= THREADS);
        let (mut busy, _) = result.unwrap_or_else(PoisonError::into_inner);
        (*busy < THREADS).then(|| {
            *busy += 1;
            Self(())
        })
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *BUSY.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        FREED.notify_one();
    }
}

/// Draws the first page of a document, as large as fits into `room`. Null if
/// that is not possible in a reasonable time.
pub fn bitmap(path: PathBuf, room: (u32, u32)) -> HBITMAP {
    let end = Instant::now() + PATIENCE;
    let Some(turn) = Turn::wait(PATIENCE) else {
        return null_mut();
    };
    let cancel = CancelToken::new();
    let (sender, receiver) = mpsc::channel();
    let token = cancel.clone();
    // A decoder cannot be interrupted, so it gets a thread that can be left
    // alone with its page.
    let started = module::spawn(move || {
        let picture = draw(&path, room, &token);
        // The next page may start as soon as the memory of this one is free.
        drop(turn);
        _ = sender.send(picture);
    });
    let left = end.saturating_duration_since(Instant::now());
    let picture = started.ok().and_then(|()| receiver.recv_timeout(left).ok());
    cancel.cancel();
    match picture.flatten() {
        Some(picture) => gdi::bitmap((picture.width, picture.height), &picture.pixels),
        None => null_mut(),
    }
}

fn draw(path: &Path, room: (u32, u32), cancel: &CancelToken) -> Option<Picture> {
    #[cfg(feature = "selftest")]
    worker::selftest::delay(0);
    worker::limit_library();
    let document = document::open_first_page(path, &|| cancel.is_cancelled()).ok()?;
    let page = document.page(0).ok()?;
    let size = fit(sheet(page), room)?;
    let strip = Strip {
        page: 0,
        turns: 0,
        size,
        top: 0,
        rows: size.1,
        smoothing: Smoothing::Grey,
    };
    let mut picture = render(page, strip, cancel).ok()?;
    darken_edge(&mut picture.pixels, size.0 as usize);
    Some(picture)
}

/// White paper would have no edge on the white background of the list.
fn darken_edge(pixels: &mut [u8], width: usize) {
    let (rows, _) = pixels.as_chunks_mut::<4>();
    let count = rows.len();
    for (place, [blue, green, red, _]) in rows.iter_mut().enumerate() {
        let column = place % width;
        let is_edge = column == 0 || column + 1 == width;
        if is_edge || place < width || place + width >= count {
            for value in [blue, green, red] {
                *value -= *value / 4;
            }
        }
    }
}

/// The size of a page that has to fit into `room`. Small pages stay as they are.
fn fit(page: Sheet, room: (u32, u32)) -> Option<(u32, u32)> {
    let room = (room.0.min(MAX_SIDE), room.1.min(MAX_SIDE));
    if room.0 == 0 || room.1 == 0 {
        return None;
    }
    let (width, height) = (f64::from(page.width), f64::from(page.height));
    let scale = (f64::from(room.0) / width).min(f64::from(room.1) / height);
    let side = |length: f64, room: u32| ((length * scale.min(1.0)).round() as u32).clamp(1, room);
    Some((side(width, room.0), side(height, room.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_into_the_room() {
        let fit = |width, height, room| super::fit(Sheet::new(width, height, 300), room);
        assert_eq!(fit(2480, 3508, (160, 120)), Some((85, 120)));
        assert_eq!(fit(3508, 2480, (160, 120)), Some((160, 113)));
        assert_eq!(fit(2480, 3508, (120, 160)), Some((113, 160)));
        // Never larger, never empty.
        assert_eq!(fit(50, 40, (160, 120)), Some((50, 40)));
        assert_eq!(fit(30000, 10, (160, 120)), Some((160, 1)));
        assert_eq!(fit(10, 30000, (160, 120)), Some((1, 120)));
        assert_eq!(fit(30000, 30000, (u32::MAX, u32::MAX)), Some((4096, 4096)));
        assert_eq!(fit(100, 100, (0, 120)), None);
        assert_eq!(fit(100, 100, (160, 0)), None);
    }

    #[test]
    fn only_the_edge_gets_darker() {
        let mut pixels = [255, 200, 0, 255].repeat(4 * 3);
        darken_edge(&mut pixels, 4);
        let greens: Vec<_> = pixels.iter().skip(1).step_by(4).copied().collect();
        let (edge, inner) = (150, 200);
        let row = [edge; 4];
        assert_eq!(greens[..4], row);
        assert_eq!(greens[4..8], [edge, inner, inner, edge]);
        assert_eq!(greens[8..], row);
        assert_eq!(pixels[..4], [192, 150, 0, 255]);
        darken_edge(&mut [255; 4], 1);
    }

    #[test]
    fn waits_for_its_turn() {
        let short = Duration::from_millis(20);
        let turns: Vec<_> = (0..THREADS).map(|_| Turn::wait(short).unwrap()).collect();
        assert!(Turn::wait(short).is_none());
        drop(turns);
        assert!(Turn::wait(short).is_some());
    }
}
