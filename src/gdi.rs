//! Small helpers for drawing with GDI.

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, COLOR_APPWORKSPACE, COLOR_BTNFACE,
    COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, COLORONCOLOR,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateFontIndirectW, DC_BRUSH, DEFAULT_CHARSET,
    DEFAULT_GUI_FONT, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, EnumFontFamiliesExW, FillRect, GetDC, GetStockObject, GetSysColor,
    GetTextExtentPoint32W, HBITMAP, HDC, HFONT, InvalidateRect, LOGFONTW, PAINTSTRUCT, PatBlt,
    ROP_CODE, ReleaseDC, SRCCOPY, SYMBOL_CHARSET, SelectObject, SetBkMode, SetDCBrushColor,
    SetStretchBltMode, SetTextColor, StretchDIBits, TEXTMETRICW, TRANSPARENT,
};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FE_FONTSMOOTHINGORIENTATIONBGR, GetClientRect, GetSystemMetrics, NONCLIENTMETRICSW,
    SM_CXVSCROLL, SPI_GETFONTSMOOTHINGORIENTATION, SPI_GETHIGHCONTRAST, SPI_GETNONCLIENTMETRICS,
    SystemParametersInfoW,
};

use crate::guard;
use crate::scale::Smoothing;

/// Colours of the window. Pages keep their own colours.
#[derive(Clone, Copy)]
pub struct Palette {
    pub backdrop: COLORREF,
    pub backdrop_text: COLORREF,
    pub bar: COLORREF,
    pub text: COLORREF,
    /// For remarks.
    pub muted: COLORREF,
    /// For buttons that do nothing now.
    pub disabled: COLORREF,
    pub hover: COLORREF,
    pub active: COLORREF,
    pub border: COLORREF,
    pub field: COLORREF,
    pub field_text: COLORREF,
    /// Around the thumbnail of the current page.
    pub accent: COLORREF,
}

const fn gray(level: u32) -> COLORREF {
    level << 16 | level << 8 | level
}

/// A colour between two others.
fn mix(from: COLORREF, to: COLORREF, part: f32) -> COLORREF {
    let channel = |shift: u32| {
        let (from, to) = ((from >> shift & 255) as f32, (to >> shift & 255) as f32);
        ((from + (to - from) * part).round() as u32) << shift
    };
    channel(0) | channel(8) | channel(16)
}

fn has_high_contrast() -> bool {
    // SAFETY: the structure is as large as it says.
    unsafe {
        let mut contrast: HIGHCONTRASTW = zeroed();
        contrast.cbSize = size_of::<HIGHCONTRASTW>() as u32;
        let known = SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            (&raw mut contrast).cast(),
            0,
        );
        known != 0 && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            return Self {
                backdrop: gray(0x1e),
                backdrop_text: gray(0xd0),
                bar: gray(0x2b),
                text: gray(0xe6),
                muted: gray(0x90),
                disabled: gray(0x50),
                hover: gray(0x3c),
                active: gray(0x4c),
                border: gray(0x60),
                field: gray(0x1e),
                field_text: gray(0xe6),
                accent: 0xFF_A04C,
            };
        }
        // The colours of Windows, which can be a high contrast theme.
        // SAFETY: no memory is involved.
        let system = |index| unsafe { GetSysColor(index) };
        let (bar, text) = (system(COLOR_BTNFACE), system(COLOR_BTNTEXT));
        Self {
            backdrop: system(COLOR_APPWORKSPACE),
            backdrop_text: system(COLOR_WINDOWTEXT),
            bar,
            text,
            muted: system(COLOR_GRAYTEXT),
            // The grey of Windows is too dark to tell such buttons at a glance.
            // A high contrast theme has a colour of its own for them.
            disabled: match has_high_contrast() {
                true => system(COLOR_GRAYTEXT),
                false => mix(bar, text, 0.22),
            },
            hover: mix(bar, text, 0.08),
            active: mix(bar, text, 0.18),
            border: mix(bar, text, 0.45),
            field: system(COLOR_WINDOW),
            field_text: system(COLOR_WINDOWTEXT),
            accent: system(COLOR_HIGHLIGHT),
        }
    }

    /// Takes another grey for the place around the pages, if there is one.
    pub fn with_backdrop(self, level: Option<u8>) -> Self {
        let Some(level) = level else {
            return self;
        };
        Self {
            backdrop: gray(level.into()),
            // Whichever can be read better.
            backdrop_text: gray(if level > 117 { 0 } else { 0xe6 }),
            ..self
        }
    }

    /// How light the place around the pages is, from 0 to 255.
    pub fn backdrop_level(&self) -> u8 {
        let channels = [0, 8, 16].map(|shift| self.backdrop >> shift & 255);
        (channels.iter().sum::<u32>() / 3) as u8
    }

    /// The colour of a line around the pages, where they would not stand out
    /// without it.
    pub fn page_edge(&self) -> Option<COLORREF> {
        (self.backdrop_level() > 0xe0).then(|| mix(self.backdrop, 0, 0.25))
    }
}

/// How the coloured stripes of the screen are ordered, as far as Windows knows.
pub fn stripes() -> Smoothing {
    let mut order = 0u32;
    // SAFETY: the setting is one 32-bit number.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETFONTSMOOTHINGORIENTATION,
            0,
            (&raw mut order).cast(),
            0,
        )
    };
    match known != 0 && order == FE_FONTSMOOTHINGORIENTATIONBGR {
        true => Smoothing::Bgr,
        false => Smoothing::Rgb,
    }
}

pub fn wide(text: &str) -> Vec<u16> {
    let units = text.encode_utf16().filter(|&unit| unit != 0);
    units.chain([0]).collect()
}

/// Asks for the window to be drawn again.
pub fn redraw(window: HWND) {
    // Without a window, `InvalidateRect` makes all windows on the screen draw
    // themselves again.
    if !window.is_null() {
        // SAFETY: a wrong handle makes the call fail, nothing else.
        unsafe { InvalidateRect(window, null(), 0) };
    }
}

pub fn client_rect(window: HWND) -> RECT {
    // SAFETY: a RECT may be all zeros, and it is writable.
    unsafe {
        let mut area: RECT = zeroed();
        GetClientRect(window, &mut area);
        area
    }
}

pub fn fill(dc: HDC, area: RECT, color: COLORREF) {
    // SAFETY: the stock brush takes its colour from the device context.
    unsafe {
        SetDCBrushColor(dc, color);
        FillRect(dc, &area, GetStockObject(DC_BRUSH));
    }
}

/// Colours what is drawn already, like a marker pen: white takes the colour and
/// black stays black.
pub fn mark(dc: HDC, area: RECT, color: COLORREF) {
    /// Keeps the bits that both the brush and the picture have, "DPa".
    const BOTH: ROP_CODE = 0x00A0_00C9;
    // SAFETY: as in `fill`, with the old brush selected again.
    unsafe {
        let old = SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCBrushColor(dc, color);
        PatBlt(
            dc,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            BOTH,
        );
        SelectObject(dc, old);
    }
}

/// A line of `width` pixels along the inside of `area`.
pub fn frame(dc: HDC, area: RECT, width: i32, color: COLORREF) {
    let RECT {
        left,
        top,
        right,
        bottom,
    } = area;
    for (left, top, right, bottom) in [
        (left, top, right, top + width),
        (left, bottom - width, right, bottom),
        (left, top, left + width, bottom),
        (right - width, top, right, bottom),
    ] {
        let side = RECT {
            left,
            top,
            right,
            bottom,
        };
        fill(dc, side, color);
    }
}

/// A line of `width` pixels along the outside of `area`.
pub fn frame_around(dc: HDC, area: RECT, width: i32, color: COLORREF) {
    let area = RECT {
        left: area.left - width,
        top: area.top - width,
        right: area.right + width,
        bottom: area.bottom + width,
    };
    frame(dc, area, width, color);
}

pub fn text(dc: HDC, mut area: RECT, text: &str, format: DRAW_TEXT_FORMAT, color: COLORREF) {
    let mut text = wide(text);
    // SAFETY: the text is zero-terminated, and without DT_MODIFYSTRING
    // DrawTextW does not write to it.
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, color);
        DrawTextW(dc, text.as_mut_ptr(), -1, &mut area, format);
    }
}

/// Draws BGRA pixels, top row first, stretched to `area` if its size differs.
pub fn pixels(dc: HDC, area: RECT, (width, height): (u32, u32), pixels: &[u8]) {
    if pixels.len() < width as usize * height as usize * 4 {
        return;
    }
    // SAFETY: there are as many pixels as `info` says. A negative height means
    // that the top row comes first.
    unsafe {
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchDIBits(
            dc,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            0,
            0,
            width as i32,
            height as i32,
            pixels.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

/// Makes a bitmap like those of the screen from BGRA pixels, top row first. Null
/// on failure. It belongs to the caller.
pub fn bitmap(size: (u32, u32), pixels: &[u8]) -> HBITMAP {
    let area = RECT {
        left: 0,
        top: 0,
        right: size.0 as i32,
        bottom: size.1 as i32,
    };
    // SAFETY: everything made here is released, except for the bitmap.
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, area.right, area.bottom);
        ReleaseDC(null_mut(), screen);
        if !dc.is_null() && !bitmap.is_null() {
            let old = SelectObject(dc, bitmap);
            self::pixels(dc, area, size, pixels);
            SelectObject(dc, old);
        }
        DeleteDC(dc);
        bitmap
    }
}

/// Draws a mask of `size` × `size` values from 0 to 1 over a flat background.
pub fn mask(
    dc: HDC,
    (left, top): (i32, i32),
    size: u32,
    values: impl Iterator<Item = f32>,
    color: COLORREF,
    background: COLORREF,
) {
    let picture: Vec<u8> = values
        .flat_map(|value| {
            let color = mix(background, color, value);
            [(color >> 16) as u8, (color >> 8) as u8, color as u8, 255]
        })
        .collect();
    let area = RECT {
        left,
        top,
        right: left + size as i32,
        bottom: top + size as i32,
    };
    pixels(dc, area, (size, size), &picture);
}

/// Handles WM_PAINT: `draw` draws the whole window in memory, then the result
/// goes to the screen at once, which avoids flicker.
pub fn paint(window: HWND, draw: impl FnOnce(HDC)) {
    let area = client_rect(window);
    // SAFETY: every object is released, with the old bitmap selected.
    unsafe {
        let mut paint: PAINTSTRUCT = zeroed();
        let screen = BeginPaint(window, &mut paint);
        let memory = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, area.right.max(1), area.bottom.max(1));
        if memory.is_null() || bitmap.is_null() {
            draw(screen);
        } else {
            let old = SelectObject(memory, bitmap);
            draw(memory);
            BitBlt(screen, 0, 0, area.right, area.bottom, memory, 0, 0, SRCCOPY);
            SelectObject(memory, old);
        }
        DeleteObject(bitmap);
        DeleteDC(memory);
        EndPaint(window, &paint);
    }
}

/// A font that is deleted with its owner.
pub struct Font(HFONT);

/// Dots per inch that the sizes of `SystemParametersInfoW` and `GetSystemMetrics`
/// belong to.
fn system_dpi() -> i32 {
    // SAFETY: no memory is involved.
    unsafe { GetDpiForSystem() }.max(1) as i32
}

/// Width of a vertical scroll bar at 96 dpi.
pub fn scroll_bar_width() -> i32 {
    // SAFETY: no memory is involved.
    let width = unsafe { GetSystemMetrics(SM_CXVSCROLL) };
    scaled(width, 96, system_dpi())
}

/// `length` in another scale, rounded.
fn scaled(length: i32, to: i32, from: i32) -> i32 {
    let half = from / 2 * length.signum();
    (length * to + half) / from
}

/// What the font of message boxes and dialogs looks like.
///
/// Windows is asked only for the scale that it uses anyway. The functions that
/// take any scale (`SystemParametersInfoForDpi`) seem to have left a tiny font in
/// the title of Total Commander after a question about 72 dpi.
fn message_font(dpi: u32) -> Option<LOGFONTW> {
    // SAFETY: `metrics` is as large as its size field says.
    let mut font = unsafe {
        let mut metrics: NONCLIENTMETRICSW = zeroed();
        metrics.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        let known = SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            (&raw mut metrics).cast(),
            0,
        );
        (known != 0).then_some(metrics.lfMessageFont)?
    };
    font.lfHeight = scaled(font.lfHeight, dpi as i32, system_dpi());
    Some(font)
}

/// Name and size of that font. The size is in points.
pub fn message_font_name() -> (String, i32) {
    let Some(font) = message_font(72) else {
        return (String::new(), 9);
    };
    (face_name(&font), font.lfHeight.abs())
}

fn face_name(font: &LOGFONTW) -> String {
    let name = &font.lfFaceName;
    let end = name.iter().position(|&unit| unit == 0);
    String::from_utf16_lossy(&name[..end.unwrap_or(name.len())])
}

/// The names of all fonts for text, in order.
pub fn font_names() -> Vec<String> {
    unsafe extern "system" fn add(
        font: *const LOGFONTW,
        _: *const TEXTMETRICW,
        _: u32,
        names: LPARAM,
    ) -> i32 {
        guard(0, || {
            // SAFETY: the font comes from Windows, `names` is the list below.
            let (font, names) = unsafe { (&*font, &mut *(names as *mut Vec<String>)) };
            let name = face_name(font);
            // The others are for vertical text, or have signs instead of letters.
            let is_usual = !name.starts_with('@') && font.lfCharSet != SYMBOL_CHARSET;
            if is_usual && !name.is_empty() {
                names.push(name);
            }
            1
        })
    }
    let mut names: Vec<String> = Vec::new();
    // SAFETY: the list outlives the call, and the device context is released.
    unsafe {
        let mut all: LOGFONTW = zeroed();
        all.lfCharSet = DEFAULT_CHARSET;
        let dc = GetDC(null_mut());
        EnumFontFamiliesExW(dc, &all, Some(add), &raw mut names as LPARAM, 0);
        ReleaseDC(null_mut(), dc);
    }
    // A font comes once for each of its scripts.
    names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
    names.dedup();
    names
}

impl Font {
    /// The font that Windows uses in message boxes and dialogs.
    pub fn message(dpi: u32) -> Self {
        Self::new(None, None, dpi)
    }

    /// The same with another name or another size in points.
    pub fn new(name: Option<&str>, points: Option<i32>, dpi: u32) -> Self {
        let font = message_font(dpi).map(|mut font| {
            if let Some(points) = points {
                font.lfHeight = -((points * dpi as i32 + 36) / 72);
            }
            if let Some(name) = name {
                font.lfFaceName = [0; 32];
                let units = name.encode_utf16().take(font.lfFaceName.len() - 1);
                for (place, unit) in font.lfFaceName.iter_mut().zip(units) {
                    *place = unit;
                }
                font.lfCharSet = DEFAULT_CHARSET;
                font.lfPitchAndFamily = 0;
            }
            // SAFETY: the structure is complete.
            unsafe { CreateFontIndirectW(&font) }
        });
        Self(match font {
            Some(font) if !font.is_null() => font,
            // SAFETY: no memory is involved.
            _ => unsafe { GetStockObject(DEFAULT_GUI_FONT) },
        })
    }

    pub fn handle(&self) -> HFONT {
        self.0
    }

    /// Calls `draw` with this font selected in `dc`.
    pub fn with<T>(&self, dc: HDC, draw: impl FnOnce() -> T) -> T {
        // SAFETY: the old font is put back before this one can be deleted.
        unsafe {
            let old = SelectObject(dc, self.0);
            let result = draw();
            SelectObject(dc, old);
            result
        }
    }

    /// How high texts are whose lines are broken at a width of their own.
    pub fn heights<'a>(
        &self,
        window: HWND,
        texts: impl Iterator<Item = (&'a str, i32)>,
        format: DRAW_TEXT_FORMAT,
    ) -> Vec<i32> {
        // SAFETY: the texts are zero-terminated, DrawTextW writes only to the
        // rectangle, and the device context is released.
        unsafe {
            let dc = GetDC(window);
            let height = |(text, width): (&str, i32)| {
                let mut text = wide(text);
                let mut area = RECT {
                    left: 0,
                    top: 0,
                    right: width.max(1),
                    bottom: 0,
                };
                let format = format | DT_CALCRECT;
                DrawTextW(dc, text.as_mut_ptr(), -1, &mut area, format);
                area.bottom
            };
            let all = self.with(dc, || texts.map(height).collect());
            ReleaseDC(window, dc);
            all
        }
    }

    /// Width and height of one line of text.
    pub fn measure(&self, window: HWND, line: &str) -> (i32, i32) {
        let line = wide(line);
        // SAFETY: the length does not count the terminating zero, and the
        // device context is released.
        unsafe {
            let dc = GetDC(window);
            let mut size: SIZE = zeroed();
            self.with(dc, || {
                GetTextExtentPoint32W(dc, line.as_ptr(), line.len() as i32 - 1, &mut size)
            });
            ReleaseDC(window, dc);
            (size.cx, size.cy)
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: `with` never leaves the font selected. Deleting a stock
        // object does nothing.
        unsafe { DeleteObject(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_grow_with_the_scale() {
        assert_eq!(scaled(-12, 192, 96), -24);
        assert_eq!(scaled(-15, 96, 120), -12);
        assert_eq!(scaled(-11, 72, 96), -8);
        assert_eq!(scaled(17, 144, 96), 26);
        let height = |dpi| message_font(dpi).expect("no font").lfHeight.abs();
        let system = system_dpi() as u32;
        for times in [2, 3, 7] {
            assert_eq!(height(system * times), height(system) * times as i32);
        }
        let (name, points) = message_font_name();
        assert!(
            !name.is_empty() && (6..=20).contains(&points),
            "{name} {points}"
        );
        assert!((10..=60).contains(&scroll_bar_width()));
    }
}
