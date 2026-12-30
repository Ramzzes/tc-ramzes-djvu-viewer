//! What can be told about a document and one of its pages.

use std::time::{Duration, Instant};

use djvu_rs::Rotation;
use djvu_rs::djvu_document::DjVuPage;

use crate::document::Document;
use crate::lang::strings;
use crate::outline::Names;
use crate::render::sheet;
use crate::{links, text};

/// Longer descriptions are cut off.
const MAX_LETTERS: usize = 2000;
/// The same for descriptions that this format has no place for.
const MAX_EXTRA: usize = 40;
/// How long to count the links. The window waits for the result.
const PATIENCE: Duration = Duration::from_millis(500);

/// A heading with lines below it, each with a name and a value. A line without
/// a name is a paragraph of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<(String, String)>,
}

/// The sections as plain text.
pub fn copy(sections: &[Section]) -> String {
    let mut all = String::new();
    for section in sections {
        if !all.is_empty() {
            all += "\r\n";
        }
        all += &section.title;
        all += "\r\n";
        for (name, value) in &section.rows {
            all += &match name.as_str() {
                "" => format!("{value}\r\n"),
                name => format!("{name}:\t{value}\r\n"),
            };
        }
    }
    all
}

/// Tells about `document`, which is the file `name`, and about its page number
/// `page`. `outline` is the number of entries in the table of contents.
pub fn read(
    document: &Document,
    name: &str,
    page: usize,
    outline: usize,
    names: &Names,
) -> Vec<Section> {
    let text = strings();
    let sections = [
        (text.description.into(), description(document)),
        (text.file.into(), file(document, name)),
        (text.contents.into(), contents(document, outline, names)),
        (
            format!("{} {}", text.go_to_page, page + 1),
            one_page(document, page),
        ),
    ];
    let filled = sections.into_iter().filter(|(_, rows)| !rows.is_empty());
    filled
        .map(|(title, rows)| Section { title, rows })
        .collect()
}

type Rows = Vec<(String, String)>;

/// What the author of the file has written about it.
fn description(document: &Document) -> Rows {
    let Some(own) = document.metadata() else {
        return Vec::new();
    };
    let text = strings();
    let known = [
        (text.title, own.title),
        (text.author, own.author),
        (text.subject, own.subject),
        (text.publisher, own.publisher),
        (text.year, own.year),
        (text.keywords, own.keywords),
    ];
    let known = known.into_iter();
    let known = known.filter_map(|(name, value)| Some((name.to_string(), value?)));
    let extra = own.extra.into_iter().take(MAX_EXTRA);
    let rows = known.chain(extra);
    let rows = rows.map(|(name, value)| (one_line(&name), one_line(&value)));
    rows.filter(|(_, value)| !value.is_empty()).collect()
}

/// The text without line breaks and other signs that are not seen.
fn one_line(value: &str) -> String {
    let mut line = String::new();
    let words = value.split(|letter: char| letter.is_whitespace() || letter.is_control());
    for word in words.filter(|word| !word.is_empty()) {
        if !line.is_empty() {
            line.push(' ');
        }
        line += word;
    }
    if let Some((end, _)) = line.char_indices().nth(MAX_LETTERS) {
        line.truncate(end);
        line.push('…');
    }
    line
}

fn file(document: &Document, name: &str) -> Rows {
    let text = strings();
    let exact = format!("{} {}", grouped(document.bytes()), text.bytes[0]);
    let size = match document.bytes() {
        bytes if bytes < 1024 => exact,
        bytes => format!("{} ({exact})", size(bytes)),
    };
    let mut rows = vec![
        (text.file_name.into(), one_line(name)),
        (text.size.into(), size),
    ];
    if document.files() > 1 {
        rows.push((text.files.into(), document.files().to_string()));
    }
    rows.push((text.pages.into(), document.page_count().to_string()));
    if document.damaged_pages() > 0 {
        let damaged = document.damaged_pages().to_string();
        rows.push((text.damaged_pages.into(), damaged));
    }
    rows
}

fn contents(document: &Document, outline: usize, names: &Names) -> Rows {
    let text = strings();
    let pages = || (0..document.page_count()).filter_map(|page| document.page(page).ok());
    let or_none = |count: usize, some: String| match count {
        0 => text.none.to_string(),
        _ => some,
    };
    let with_text = pages().filter(|page| text::exists(page)).count();
    let readable = match with_text == document.page_count() {
        true => text.on_all_pages.to_string(),
        false => {
            let count = document.page_count();
            format!("{} {with_text} {} {count}", text.on_pages, text.of)
        }
    };
    let started = Instant::now();
    let (mut count, mut more) = (0, "");
    for (number, page) in pages().enumerate() {
        if started.elapsed() > PATIENCE {
            more = "+";
            break;
        }
        // Damage in the names of the pages does not matter for a number.
        count += links::read(page, number, names).len();
    }
    let thumbnails = match document.has_thumbnails() {
        true => text.present,
        false => text.none,
    };
    vec![
        (text.text.into(), or_none(with_text, readable)),
        (
            text.entries.into(),
            or_none(outline, format!("{} {outline}", text.entries_count)),
        ),
        (
            text.links.into(),
            or_none(count + more.len(), format!("{count}{more}")),
        ),
        (text.stored_thumbnails.into(), thumbnails.into()),
    ]
}

fn one_page(document: &Document, number: usize) -> Rows {
    let text = strings();
    let mut rows = Vec::new();
    let mut add = |name: &str, value: String| rows.push((name.to_string(), value));
    if let Some(flaw) = document.flaw(number) {
        add(text.state, format!("{}: {flaw}", text.damaged));
    }
    let Ok(page) = document.page(number) else {
        return rows;
    };
    let sheet = sheet(page);
    let millions = f64::from(sheet.width) * f64::from(sheet.height) / 1e6;
    let mut sides = format!("{} × {} {}", sheet.width, sheet.height, text.pixels);
    if millions >= 0.1 {
        sides += &format!(" ({} {})", fraction(millions), text.megapixels);
    }
    add(text.dimensions, sides);
    let centimetres = |side: u32| fraction(f64::from(side) / f64::from(sheet.dpi) * 2.54);
    let (width, height) = (centimetres(sheet.width), centimetres(sheet.height));
    add(
        text.paper,
        format!("{width} × {height} {}", text.centimetres),
    );
    add(text.resolution, format!("{} dpi", sheet.dpi));
    let turned = match page.rotation() {
        Rotation::None => None,
        Rotation::Cw90 => Some(90),
        Rotation::Rot180 => Some(180),
        Rotation::Ccw90 => Some(270),
    };
    if let Some(angle) = turned {
        add(text.rotation, format!("{angle}° {}", text.clockwise));
    }
    let weigh = |id: &[u8; 4]| {
        let chunks = page.all_chunks(id).into_iter();
        chunks.map(|chunk| chunk.len() as u64).sum::<u64>()
    };
    let mut ids = page.chunk_ids();
    ids.sort_unstable();
    ids.dedup();
    let all: u64 = ids.iter().map(weigh).sum();
    add(text.stored, size(all));
    for (name, id, method) in [
        (text.mask, b"Sjbz", "JB2"),
        (text.mask, b"Smmr", "MMR"),
        (text.ink, b"FGbz", text.palette),
        (text.ink, b"FG44", "IW44"),
        (text.ink, b"FGjp", "JPEG"),
        (text.background, b"BG44", "IW44"),
        (text.background, b"BGjp", "JPEG"),
        (text.background, b"BG2k", "JPEG 2000"),
        (text.picture, b"PM44", "IW44"),
        (text.picture, b"BM44", "IW44"),
        (text.searchable, b"TXTz", ""),
        (text.searchable, b"TXTa", ""),
    ] {
        if !ids.contains(id) {
            continue;
        }
        let shade = is_grey(page, id).map(|grey| match grey {
            true => text.grey,
            false => text.coloured,
        });
        let parts = [Some(method), shade].into_iter().flatten();
        let mut parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
        let weight = size(weigh(id));
        parts.push(&weight);
        add(name, parts.join(", "));
    }
    rows
}

/// Whether a wavelet picture has no colours. Its first chunk starts with a
/// number, the count of slices, and the version, where one bit tells it.
fn is_grey(page: &DjVuPage, id: &[u8; 4]) -> Option<bool> {
    let is_wavelet = matches!(id, b"FG44" | b"BG44" | b"PM44" | b"BM44");
    let version = page.raw_chunk(id).filter(|_| is_wavelet)?.get(2)?;
    Some(version & 0x80 != 0)
}

/// `1234567` as `1 234 567`.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.char_indices() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push('\u{a0}');
        }
        text.push(digit);
    }
    text
}

/// With one digit after the point.
fn fraction(number: f64) -> String {
    format!("{number:.1}").replace('.', strings().point)
}

/// A number of bytes in the largest unit that suits it.
fn size(bytes: u64) -> String {
    let units = strings().bytes;
    let (mut number, mut unit) = (bytes as f64, 0);
    while number >= 1023.5 && unit + 1 < units.len() {
        number /= 1024.0;
        unit += 1;
    }
    match unit > 0 && number < 9.95 {
        true => format!("{} {}", fraction(number), units[unit]),
        false => format!("{number:.0} {}", units[unit]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers_for_people() {
        let point = strings().point;
        let units = strings().bytes;
        assert_eq!(size(279), format!("279 {}", units[0]));
        assert_eq!(size(1024), format!("1{point}0 {}", units[1]));
        assert_eq!(size(171_958), format!("168 {}", units[1]));
        assert_eq!(size(1_048_000), format!("1023 {}", units[1]));
        assert_eq!(size(1_048_500), format!("1{point}0 {}", units[2]));
        assert_eq!(size(26_562_908), format!("25 {}", units[2]));
        assert_eq!(size(u64::MAX).split(' ').next_back(), Some(units[3]));
        let plain = |number| grouped(number).replace('\u{a0}', "_");
        assert_eq!(
            [1, 999, 1000, 26_562_908].map(plain),
            ["1", "999", "1_000", "26_562_908"]
        );
    }

    #[test]
    fn descriptions_are_one_line() {
        assert_eq!(one_line("  a\r\n\tb\0c \u{a0}"), "a b c");
        let long = one_line(&"ж".repeat(5000));
        assert_eq!(long.chars().count(), MAX_LETTERS + 1);
    }

    #[test]
    fn tells_what_the_author_has_written() {
        let book = include_bytes!("../tests/data/cyrillic_simonovich_co2.djvu");
        let mut book = djvu_rs::djvu_mut::DjVuDocumentMut::from_bytes(book).unwrap();
        let own = djvu_rs::metadata::DjVuMetadata {
            title: Some("Бесѣды\n по химіи".into()),
            author: Some(" ".into()),
            year: Some("1905".into()),
            extra: vec![("Producer".into(), "a scanner".into())],
            ..Default::default()
        };
        book.set_metadata(&own).unwrap();
        let document = Document::intact(&book.try_into_bytes().unwrap());
        let row = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            description(&document),
            [
                row(strings().title, "Бесѣды по химіи"),
                row(strings().year, "1905"),
                row("Producer", "a scanner"),
            ]
        );
    }

    #[test]
    fn tells_about_a_book() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/cyrillic_simonovich_co2.djvu"
        );
        let document = crate::document::open(path.as_ref(), &|| false).unwrap();
        let sections = read(&document, "book.djvu", 0, 8, &document.names());
        let text = strings();
        let find = |name: &str| {
            let mut rows = sections.iter().flat_map(|section| &section.rows);
            rows.find(|(own, _)| own == name).map(|(_, value)| &**value)
        };
        assert_eq!(find(text.pages), Some("12"));
        assert_eq!(find(text.links), Some("2"));
        assert_eq!(find(text.files), None);
        assert_eq!(find(text.damaged_pages), None);
        assert!(find(text.size).unwrap().contains("171\u{a0}958"));
        assert!(find(text.dimensions).unwrap().starts_with("764 × 1112 "));
        assert!(find(text.mask).unwrap().starts_with("JB2, "));
        let copied = copy(&sections);
        assert!(copied.contains(&format!("{}:\t12\r\n", text.pages)));
        assert!(!copied.contains("\r\n\r\n\r\n"));
    }
}
