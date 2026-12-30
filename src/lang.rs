//! Texts of the windows, in the language of Windows or another one.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;

mod de;
mod en;
mod es;
mod fr;
mod it;
mod ja;
mod ko;
mod nl;
mod pl;
mod pt;
mod ru;
mod zh;

pub const KEYS: usize = 16;

pub struct Strings {
    pub opening: &'static str,
    pub damaged: &'static str,
    pub incomplete_pages: &'static str,
    pub first: &'static str,
    pub slow: &'static str,
    pub slow_note: &'static str,

    pub first_page: &'static str,
    pub previous_page: &'static str,
    pub page_number: &'static str,
    pub next_page: &'static str,
    pub last_page: &'static str,
    pub zoom_out: &'static str,
    pub zoom_in: &'static str,
    pub percent: &'static str,
    pub actual_size: &'static str,
    pub fit_width: &'static str,
    pub fit_height: &'static str,
    pub whole_page: &'static str,
    pub ribbon: &'static str,
    pub pair: &'static str,
    pub thumbnails: &'static str,
    pub outline: &'static str,
    pub no_outline: &'static str,
    pub turn_left: &'static str,
    pub turn_right: &'static str,
    pub back: &'static str,
    pub forward: &'static str,
    pub select: &'static str,
    pub nothing_to_select: &'static str,
    pub go_to_page: &'static str,
    pub printing: &'static str,
    pub cancel_printing: &'static str,
    pub print_failed: &'static str,
    pub search: &'static str,
    pub search_hint: &'static str,
    pub no_text: &'static str,
    pub find_next: &'static str,
    pub find_previous: &'static str,
    pub not_found: &'static str,
    pub full_screen: &'static str,
    pub leave_full_screen: &'static str,
    pub no_full_screen: &'static str,

    /// Names and values in the window about the document.
    pub info: &'static str,
    pub description: &'static str,
    pub title: &'static str,
    pub author: &'static str,
    pub subject: &'static str,
    pub publisher: &'static str,
    pub year: &'static str,
    pub keywords: &'static str,
    pub file: &'static str,
    pub file_name: &'static str,
    pub size: &'static str,
    pub files: &'static str,
    pub pages: &'static str,
    pub damaged_pages: &'static str,
    pub contents: &'static str,
    pub text: &'static str,
    pub on_all_pages: &'static str,
    pub on_pages: &'static str,
    pub of: &'static str,
    pub none: &'static str,
    pub present: &'static str,
    pub entries: &'static str,
    pub entries_count: &'static str,
    pub links: &'static str,
    pub stored_thumbnails: &'static str,
    pub state: &'static str,
    pub dimensions: &'static str,
    pub pixels: &'static str,
    pub megapixels: &'static str,
    pub paper: &'static str,
    pub centimetres: &'static str,
    pub resolution: &'static str,
    pub rotation: &'static str,
    pub clockwise: &'static str,
    pub stored: &'static str,
    pub mask: &'static str,
    pub ink: &'static str,
    pub palette: &'static str,
    pub background: &'static str,
    pub picture: &'static str,
    pub searchable: &'static str,
    pub grey: &'static str,
    pub coloured: &'static str,
    pub copy_all: &'static str,
    pub copied: &'static str,
    pub close: &'static str,
    /// Units for a size, each 1024 times larger than the one before.
    pub bytes: [&'static str; 4],
    /// Between a whole number and its fraction.
    pub point: &'static str,

    /// The window about the program.
    pub about: &'static str,
    pub purpose: &'static str,
    pub creator: &'static str,
    pub home_page: &'static str,
    pub licence: &'static str,
    pub libraries: &'static str,
    pub other_licences: &'static str,

    /// The window for the settings.
    pub settings: &'static str,
    /// Its two pages, and what is on them.
    pub defaults: &'static str,
    pub appearance: &'static str,
    pub hotkeys: &'static str,
    pub zoom: &'static str,
    pub zoom_auto: &'static str,
    pub zoom_width: &'static str,
    pub zoom_height: &'static str,
    pub zoom_page: &'static str,
    pub sequence: &'static str,
    pub in_ribbon: &'static str,
    pub one_by_one: &'static str,
    pub side_by_side: &'static str,
    pub one_page: &'static str,
    pub two_pages: &'static str,
    pub side_panel: &'static str,
    pub no_panel: &'static str,
    pub contents_panel: &'static str,
    pub contents_or_thumbnails: &'static str,
    pub first_window: &'static str,
    pub usual_window: &'static str,
    pub maximized_window: &'static str,
    pub full_screen_window: &'static str,
    pub defaults_note: &'static str,
    pub language: &'static str,
    pub thumbnail_size: &'static str,
    pub page_background: &'static str,
    pub icon_size: &'static str,
    pub contents_font: &'static str,
    pub contents_font_size: &'static str,
    pub points: &'static str,
    pub as_in_windows: &'static str,
    pub subpixel: &'static str,
    pub subpixel_note: &'static str,
    pub reset_page: &'static str,
    pub accept: &'static str,
    pub cancel: &'static str,
    pub settings_file: &'static str,
    pub no_settings_file: &'static str,
    pub not_saved: &'static str,

    /// The menu, as far as the hints of the buttons do not fit there.
    pub more: &'static str,
    pub menu_copy: &'static str,
    pub menu_select_all: &'static str,
    pub menu_select: &'static str,
    pub menu_back: &'static str,
    pub menu_forward: &'static str,
    pub menu_go_to: &'static str,
    pub menu_zoom: &'static str,
    pub menu_actual: &'static str,
    pub menu_view: &'static str,

    /// The keys and what they do, for the list in the settings.
    pub keys: [(&'static str, &'static str); KEYS],

    pub cannot_read: &'static str,
    pub file_too_large: &'static str,
    pub no_memory: &'static str,
    pub bad_file: &'static str,
    pub bad_file_name: &'static str,
    pub no_pages: &'static str,
    pub page_missing: &'static str,
    pub page_incomplete: &'static str,
    pub page_without_size: &'static str,
    pub page_too_large: &'static str,
    pub decoder_panic: &'static str,
    pub no_thread: &'static str,
}

/// A language that can be chosen.
pub struct Language {
    /// Its name in the file of the settings.
    pub code: &'static str,
    /// What it is called by those who speak it.
    pub name: &'static str,
    /// The low 10 bits of the identifiers that Windows has for it. The rest is the
    /// country, which does not matter here.
    number: u16,
    pub strings: &'static Strings,
}

const fn language(
    code: &'static str,
    name: &'static str,
    number: u16,
    strings: &'static Strings,
) -> Language {
    Language {
        code,
        name,
        number,
        strings,
    }
}

/// The first one is for all languages that are not here.
pub static LANGUAGES: [Language; 12] = [
    language("en", "English", 0x09, &en::STRINGS),
    language("de", "Deutsch", 0x07, &de::STRINGS),
    language("fr", "Français", 0x0c, &fr::STRINGS),
    language("es", "Español", 0x0a, &es::STRINGS),
    language("pt", "Português (Brasil)", 0x16, &pt::STRINGS),
    language("it", "Italiano", 0x10, &it::STRINGS),
    language("nl", "Nederlands", 0x13, &nl::STRINGS),
    language("pl", "Polski", 0x15, &pl::STRINGS),
    language("ru", "Русский", 0x19, &ru::STRINGS),
    language("ja", "日本語", 0x11, &ja::STRINGS),
    language("zh", "简体中文", 0x04, &zh::STRINGS),
    language("ko", "한국어", 0x12, &ko::STRINGS),
];

/// The place of the chosen language among all, or `BY_WINDOWS`.
static CHOSEN: AtomicUsize = AtomicUsize::new(BY_WINDOWS);
const BY_WINDOWS: usize = usize::MAX;

/// Changes the language of all windows, by its code. `None` for that of Windows.
pub fn choose(code: Option<&str>) {
    let place = LANGUAGES
        .iter()
        .position(|language| Some(language.code) == code);
    CHOSEN.store(place.unwrap_or(BY_WINDOWS), Relaxed);
}

/// The code of the chosen language.
pub fn chosen() -> Option<&'static str> {
    Some(LANGUAGES.get(CHOSEN.load(Relaxed))?.code)
}

pub fn strings() -> &'static Strings {
    present().strings
}

/// The language of the windows.
pub fn present() -> &'static Language {
    let chosen = LANGUAGES.get(CHOSEN.load(Relaxed));
    chosen.unwrap_or_else(of_windows)
}

pub fn of_windows() -> &'static Language {
    // SAFETY: no arguments, no memory.
    by_identifier(unsafe { GetUserDefaultUILanguage() })
}

fn by_identifier(identifier: u16) -> &'static Language {
    let mut all = LANGUAGES.iter();
    let found = all.find(|language| language.number == identifier & 0x3ff);
    found.unwrap_or(&LANGUAGES[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_language_of_windows() {
        for (identifier, code) in [
            (0x0409, "en"),
            (0x0809, "en"),
            (0x0407, "de"),
            (0x0c07, "de"),
            (0x040c, "fr"),
            (0x0c0a, "es"),
            (0x0416, "pt"),
            (0x0816, "pt"),
            (0x0410, "it"),
            (0x0413, "nl"),
            (0x0415, "pl"),
            (0x0419, "ru"),
            (0x0411, "ja"),
            (0x0804, "zh"),
            (0x0412, "ko"),
            // Ukrainian and no language at all.
            (0x0422, "en"),
            (0, "en"),
        ] {
            assert_eq!(by_identifier(identifier).code, code);
        }
    }

    /// The menu takes the keys from the brackets at the end of these texts.
    #[test]
    fn keys_stand_in_brackets() {
        let key = |text: &'static str| Some(text.strip_suffix(')')?.rsplit_once(" (")?.1);
        for text in LANGUAGES.iter().map(|language| language.strings) {
            for hint in [
                text.first_page,
                text.previous_page,
                text.next_page,
                text.last_page,
                text.zoom_out,
                text.zoom_in,
                text.full_screen,
                text.menu_copy,
                text.menu_select_all,
                text.menu_back,
                text.menu_forward,
            ] {
                assert!(key(hint).is_some_and(|key| key.len() < 20), "{hint}");
            }
            for hint in [
                text.fit_width,
                text.fit_height,
                text.whole_page,
                text.ribbon,
                text.pair,
                text.thumbnails,
                text.outline,
                text.turn_left,
                text.turn_right,
                text.settings,
                text.info,
                text.about,
                text.menu_select,
                text.menu_actual,
            ] {
                assert_eq!(key(hint), None, "{hint}");
            }
        }
    }
}
