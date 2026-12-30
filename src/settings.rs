//! What the user can set, and the file that keeps it.

use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::lang::{LANGUAGES, strings};
use crate::layout::{Zoom, typed_zoom};
use crate::side::Panel;

/// In the folder of `wincmd.ini`. Total Commander suggests a file that all
/// Lister plugins share, or another name beside it.
const FILE_NAME: &str = "TCRamzesDjvuViewer.ini";

/// Width of the thumbnails, at 96 dpi.
pub const THUMBNAILS: RangeInclusive<i32> = 60..=400;
/// Side of the pictures in the toolbar, at 96 dpi.
pub const ICONS: RangeInclusive<i32> = 10..=40;
/// Size of the font in the table of contents.
pub const POINTS: RangeInclusive<i32> = 6..=28;
/// Longer names of fonts do not exist.
const MAX_FACE: usize = 31;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    // How documents open.
    pub zoom: Zoom,
    /// One row of pages at a time instead of the ribbon.
    pub paged: bool,
    /// Pages side by side, 1 or 2.
    pub columns: usize,
    pub panel: FirstPanel,
    pub opening: Opening,

    // How everything looks.
    /// The code of the language. `None` for that of Windows.
    pub language: Option<&'static str>,
    pub thumbnails: i32,
    /// The grey around the pages from 0, black, to 255, white. `None` for that of
    /// Windows.
    pub background: Option<u8>,
    pub icons: i32,
    /// The font of the table of contents. `None` for that of Windows.
    pub toc_font: Option<String>,
    pub toc_points: Option<i32>,
    /// Whether the edges on the pages use the colour stripes of the screen.
    pub subpixel: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            zoom: Zoom::Auto,
            paged: false,
            columns: 1,
            panel: FirstPanel::None,
            opening: Opening::Usual,
            language: None,
            thumbnails: 125,
            background: None,
            icons: 16,
            toc_font: None,
            toc_points: None,
            subpixel: false,
        }
    }
}

/// What is beside the pages when a document opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstPanel {
    None,
    Thumbnails,
    /// Only if there is a table of contents.
    Contents,
    ContentsOrThumbnails,
}

impl FirstPanel {
    /// The panel for a document with or without a table of contents.
    pub fn choose(self, has_outline: bool) -> Option<Panel> {
        match self {
            Self::Contents | Self::ContentsOrThumbnails if has_outline => Some(Panel::Outline),
            Self::Thumbnails | Self::ContentsOrThumbnails => Some(Panel::Thumbnails),
            Self::None | Self::Contents => None,
        }
    }
}

/// How the window of Lister starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    /// As Lister opens it.
    Usual,
    Maximized,
    FullScreen,
}

/// What can be chosen, as it stands in the file and in the order of the window.
const ZOOMS: [(&str, Zoom); 4] = [
    ("auto", Zoom::Auto),
    ("width", Zoom::Width),
    ("height", Zoom::Height),
    ("page", Zoom::Page),
];
pub const PANELS: [(&str, FirstPanel); 4] = [
    ("none", FirstPanel::None),
    ("thumbnails", FirstPanel::Thumbnails),
    ("contents", FirstPanel::Contents),
    ("contents or thumbnails", FirstPanel::ContentsOrThumbnails),
];
pub const OPENINGS: [(&str, Opening); 3] = [
    ("normal", Opening::Usual),
    ("maximized", Opening::Maximized),
    ("full screen", Opening::FullScreen),
];

impl Settings {
    /// Reads the text of the file. What is missing or makes no sense keeps its
    /// default.
    fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
            let named = |own: &str| own.eq_ignore_ascii_case(value);
            let number = value.parse::<i32>().ok();
            let within = |range: RangeInclusive<i32>| {
                number.map(|number| number.clamp(*range.start(), *range.end()))
            };
            match name.as_str() {
                "zoom" => {
                    let zoom = ZOOMS.iter().find(|(own, _)| named(own));
                    let zoom = zoom.map(|(_, zoom)| *zoom);
                    all.zoom = zoom.or_else(|| typed_zoom(value)).unwrap_or(all.zoom);
                }
                "pages" => all.paged = named("single"),
                "sidebyside" => all.columns = if number == Some(2) { 2 } else { 1 },
                "panel" => {
                    let panel = PANELS.iter().find(|(own, _)| named(own));
                    all.panel = panel.map_or(all.panel, |(_, panel)| *panel);
                }
                "window" => {
                    let opening = OPENINGS.iter().find(|(own, _)| named(own));
                    all.opening = opening.map_or(all.opening, |(_, opening)| *opening);
                }
                "language" => {
                    let language = LANGUAGES.iter().find(|language| named(language.code));
                    all.language = language.map(|language| language.code);
                }
                "thumbnails" => all.thumbnails = within(THUMBNAILS).unwrap_or(all.thumbnails),
                "background" => all.background = within(0..=255).map(|level| level as u8),
                "icons" => all.icons = within(ICONS).unwrap_or(all.icons),
                "contentsfont" => {
                    let fits = !value.is_empty() && value.encode_utf16().count() <= MAX_FACE;
                    all.toc_font = (fits && !named("auto")).then(|| value.to_string());
                }
                "contentsfontsize" => all.toc_points = within(POINTS),
                "subpixel" => all.subpixel = number == Some(1),
                _ => {}
            }
        }
        all
    }

    fn write(&self) -> String {
        let zoom = ZOOMS.iter().find(|(_, zoom)| *zoom == self.zoom);
        let zoom = match (zoom, self.zoom) {
            (Some((name, _)), _) => name.to_string(),
            (None, Zoom::Percent(percent)) => percent.to_string(),
            (None, _) => "auto".into(),
        };
        let panel = PANELS.iter().find(|(_, panel)| *panel == self.panel);
        let opening = OPENINGS
            .iter()
            .find(|(_, opening)| *opening == self.opening);
        let or_auto = |value: Option<String>| value.unwrap_or("auto".into());
        let lines = [
            "[Defaults]".to_string(),
            format!("Zoom={zoom}"),
            format!("Pages={}", if self.paged { "single" } else { "ribbon" }),
            format!("SideBySide={}", self.columns),
            format!("Panel={}", panel.map_or("none", |(name, _)| name)),
            format!("Window={}", opening.map_or("normal", |(name, _)| name)),
            "[Appearance]".to_string(),
            format!("Language={}", self.language.unwrap_or("auto")),
            format!("Thumbnails={}", self.thumbnails),
            format!(
                "Background={}",
                or_auto(self.background.map(|level| level.to_string()))
            ),
            format!("Icons={}", self.icons),
            format!("ContentsFont={}", or_auto(self.toc_font.clone())),
            format!(
                "ContentsFontSize={}",
                or_auto(self.toc_points.map(|points| points.to_string()))
            ),
            format!("Subpixel={}", u8::from(self.subpixel)),
        ];
        lines.map(|line| line + "\r\n").concat()
    }
}

/// What is known about the place of the settings.
struct Store {
    folder: Option<PathBuf>,
    /// The settings that could not be written to the file.
    unsaved: Option<Settings>,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    folder: None,
    unsaved: None,
});

fn with_store<T>(action: impl FnOnce(&mut Store) -> T) -> T {
    action(&mut STORE.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Takes over the file that Total Commander suggests, right after the plugin has
/// been loaded.
pub fn set_suggested_file(file: &Path) {
    // Total Commander passes the name in the old encoding of Windows, which
    // loses letters of other languages, but it has the right one as well.
    let own = std::env::var_os("COMMANDER_INI").map(PathBuf::from);
    let files = [Some(file), own.as_deref()].into_iter().flatten();
    let mut folders = files.filter_map(Path::parent);
    let folder = folders.find(|folder| folder.is_absolute() && folder.is_dir());
    let folder = folder.map(Path::to_path_buf);
    with_store(|store| store.folder = folder);
}

/// The file for the settings, which need not exist. `None` if Total Commander
/// has not said where to keep it.
pub fn file() -> Option<PathBuf> {
    with_store(|store| Some(store.folder.as_ref()?.join(FILE_NAME)))
}

/// The settings for a new window.
pub fn load() -> Settings {
    if let Some(settings) = with_store(|store| store.unsaved.clone()) {
        return settings;
    }
    let text = file().and_then(|file| fs::read(file).ok());
    text.map_or_else(Settings::default, |text| {
        Settings::parse(&String::from_utf8_lossy(&text))
    })
}

/// Keeps the settings for the next windows. Without a file they are gone with
/// this program.
pub fn save(settings: &Settings) -> Result<(), String> {
    with_store(|store| store.unsaved = Some(settings.clone()));
    let Some(file) = file() else {
        return Ok(());
    };
    // Another Lister never sees a half of the file.
    let new = file.with_extension("ini.new");
    fs::write(&new, settings.write())
        .and_then(|()| fs::rename(&new, &file))
        .map(|()| with_store(|store| store.unsaved = None))
        .map_err(|error| {
            _ = fs::remove_file(&new);
            format!("{}: {error}", strings().not_saved)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_again() {
        let mut settings = Settings::default();
        assert_eq!(Settings::parse(&settings.write()), settings);
        assert_eq!(Settings::parse(""), settings);
        settings = Settings {
            zoom: Zoom::Percent(130.0),
            paged: true,
            columns: 2,
            panel: FirstPanel::Contents,
            opening: Opening::FullScreen,
            language: Some("ja"),
            thumbnails: 200,
            background: Some(255),
            icons: 24,
            toc_font: Some("Шрифт с именем".into()),
            toc_points: Some(12),
            subpixel: true,
        };
        assert_eq!(Settings::parse(&settings.write()), settings);
        for zoom in [Zoom::Width, Zoom::Height, Zoom::Page] {
            settings.zoom = zoom;
            assert_eq!(Settings::parse(&settings.write()).zoom, zoom);
        }
        for (_, panel) in PANELS {
            settings.panel = panel;
            assert_eq!(Settings::parse(&settings.write()).panel, panel);
        }
        for (_, opening) in OPENINGS {
            settings.opening = opening;
            assert_eq!(Settings::parse(&settings.write()).opening, opening);
        }
        for language in &LANGUAGES {
            settings.language = Some(language.code);
            let read = Settings::parse(&settings.write()).language;
            assert_eq!(read, settings.language);
        }
    }

    #[test]
    fn the_first_panel_depends_on_the_document() {
        let both = |panel: FirstPanel| [true, false].map(|has_outline| panel.choose(has_outline));
        let (thumbnails, outline) = (Some(Panel::Thumbnails), Some(Panel::Outline));
        assert_eq!(both(FirstPanel::None), [None, None]);
        assert_eq!(both(FirstPanel::Thumbnails), [thumbnails, thumbnails]);
        assert_eq!(both(FirstPanel::Contents), [outline, None]);
        let last = both(FirstPanel::ContentsOrThumbnails);
        assert_eq!(last, [outline, thumbnails]);
    }

    #[test]
    fn nonsense_keeps_the_defaults() {
        let text = "\u{feff}; a remark\r\n[Defaults]\nZOOM = Width \nPages=\nPanel=left\nWindow=\n\
            Thumbnails=99999\nBackground=-5\nIcons=big\nContentsFontSize=x\nLanguage=tlh\nSubpixel=yes\n\
            ContentsFont=a name that is much longer than any font can have\nOther=1";
        let expected = Settings {
            zoom: Zoom::Width,
            thumbnails: 400,
            background: Some(0),
            ..Settings::default()
        };
        assert_eq!(Settings::parse(text), expected);
    }

    #[test]
    fn the_file_is_beside_the_suggested_one() {
        let folder = std::env::temp_dir().join(format!("tcdjvu-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        set_suggested_file(&folder.join("lsplugin.ini"));
        assert_eq!(file(), Some(folder.join("TCRamzesDjvuViewer.ini")));
        assert_eq!(load(), Settings::default());
        let settings = Settings {
            icons: 20,
            ..Settings::default()
        };
        save(&settings).unwrap();
        assert_eq!(load(), settings);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "a file is left");
        fs::remove_dir_all(&folder).unwrap();
        assert!(save(&settings).is_err());
        // A folder that is not there, as after lost letters.
        set_suggested_file(&folder.join("lsplugin.ini"));
        assert_eq!(file(), None);
        set_suggested_file(Path::new("lsplugin.ini"));
        assert_eq!(file(), None);
        // Then the settings last as long as the program.
        save(&settings).unwrap();
        assert_eq!(load(), settings);
        with_store(|store| store.unsaved = None);
    }
}
