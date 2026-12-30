//! The text layer of a page: its words and where they stand.

use std::ops::Range;

use djvu_rs::Rotation;
use djvu_rs::djvu_document::DjVuPage;
use djvu_rs::text::{TextLayer, TextZone, TextZoneKind, parse_text_layer};

/// A part of a page: left, top, right and bottom from 0 to 1.
pub type Area = [f32; 4];

/// What follows a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum End {
    /// The next letter of the same word.
    Nothing,
    Space,
    Line,
    Paragraph,
}

/// A piece of text with a place of its own, usually a word.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    /// On the page as it is shown before the user turns it. There is none if
    /// the document does not tell it.
    pub area: Option<Area>,
    pub end: End,
}

/// Whether the page has a text layer.
pub fn exists(page: &DjVuPage) -> bool {
    page.find_chunk(b"TXTz").is_some() || page.find_chunk(b"TXTa").is_some()
}

/// The words of a page in the order of reading.
pub fn words(page: &DjVuPage) -> Vec<Word> {
    // Not through the page itself, which would keep the text.
    let Ok(Some(data)) = page.chunk_payload(b"TXTz", b"TXTa") else {
        return Vec::new();
    };
    match parse_text_layer(&data, page.height().into()) {
        Ok(layer) => read(&layer, page),
        Err(_) => Vec::new(),
    }
}

fn read(layer: &TextLayer, page: &DjVuPage) -> Vec<Word> {
    let mut words = Vec::new();
    for zone in &layer.zones {
        add(&mut words, zone, page);
    }
    if words.is_empty() && !layer.text.trim().is_empty() {
        words.push(Word {
            text: layer.text.trim().into(),
            area: None,
            end: End::Paragraph,
        });
    }
    words
}

/// Adds the words of a zone, or its text if it has no smaller zones.
fn add(words: &mut Vec<Word>, zone: &TextZone, page: &DjVuPage) {
    use TextZoneKind::{Character, Line, Word as OneWord};
    let has_words = !zone.children.is_empty() && !matches!(zone.kind, OneWord | Character);
    if has_words {
        for zone in &zone.children {
            add(words, zone, page);
        }
    } else if !zone.text.trim().is_empty() {
        let known = matches!(zone.kind, Line | OneWord | Character);
        words.push(Word {
            text: zone.text.trim().into(),
            area: known.then(|| area(zone, page)),
            end: End::Nothing,
        });
    }
    let end = match zone.kind {
        Character if !zone.text.ends_with(char::is_whitespace) => End::Nothing,
        Character | OneWord => End::Space,
        Line => End::Line,
        _ => End::Paragraph,
    };
    if let Some(last) = words.last_mut() {
        last.end = last.end.max(end);
    }
}

fn area(zone: &TextZone, page: &DjVuPage) -> Area {
    let (width, height) = (u32::from(page.width()), u32::from(page.height()));
    let rect = zone.rect.rotate(width, height, page.rotation());
    let (width, height) = match page.rotation() {
        Rotation::Cw90 | Rotation::Ccw90 => (height, width),
        _ => (width, height),
    };
    let part = |start: u32, side: u32| (start as f32 / side.max(1) as f32).clamp(0.0, 1.0);
    [
        part(rect.x, width),
        part(rect.y, height),
        part(rect.x.saturating_add(rect.width), width),
        part(rect.y.saturating_add(rect.height), height),
    ]
}

/// Where a point of a page is after so many quarter turns clockwise.
pub fn turn_point((x, y): (f32, f32), turns: u8) -> (f32, f32) {
    match turns % 4 {
        0 => (x, y),
        1 => (1.0 - y, x),
        2 => (1.0 - x, 1.0 - y),
        _ => (y, 1.0 - x),
    }
}

pub fn turn([left, top, right, bottom]: Area, turns: u8) -> Area {
    let one = turn_point((left, top), turns);
    let other = turn_point((right, bottom), turns);
    [
        one.0.min(other.0),
        one.1.min(other.1),
        one.0.max(other.0),
        one.1.max(other.1),
    ]
}

/// One area for every line of text, made of the areas of its words.
pub fn join(words: impl IntoIterator<Item = Area>) -> Vec<Area> {
    let mut lines: Vec<Area> = Vec::new();
    for [left, top, right, bottom] in words {
        match lines.last_mut() {
            Some(line) if left >= line[0] && top.max(line[1]) < bottom.min(line[3]) => {
                line[1] = line[1].min(top);
                line[2] = line[2].max(right);
                line[3] = line[3].max(bottom);
            }
            _ => lines.push([left, top, right, bottom]),
        }
    }
    lines
}

/// The word at a point or the nearest one. `size` is that of the page in
/// pixels. Words of the same line are nearer than those above and below.
pub fn nearest(words: &[Word], (x, y): (f32, f32), size: (f32, f32)) -> Option<usize> {
    let distance = |[left, top, right, bottom]: Area| {
        let beside = (left - x).max(x - right).max(0.0) * size.0;
        let above = (top - y).max(y - bottom).max(0.0) * size.1;
        beside + above * 4.0
    };
    let places = words.iter().enumerate();
    let places = places.filter_map(|(number, word)| Some((number, distance(word.area?))));
    let nearest = places.min_by(|(_, one), (_, other)| one.total_cmp(other));
    nearest.map(|(number, _)| number)
}

/// The text of some words, with the lines of the page.
pub fn copy(words: &[Word]) -> String {
    let mut text = String::new();
    for (number, word) in words.iter().enumerate() {
        text += &word.text;
        if number + 1 < words.len() {
            text += match word.end {
                End::Nothing => "",
                End::Space => " ",
                End::Line | End::Paragraph => "\r\n",
            };
        }
    }
    text
}

/// A place in the text of a document: a page and a word.
type Position = (usize, usize);

/// Words that the user has chosen, from one to another, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Position,
    /// Where the mouse is, before or after the anchor.
    pub focus: Position,
}

impl Selection {
    pub const ALL: Self = Self {
        anchor: (0, 0),
        focus: (usize::MAX, usize::MAX),
    };

    pub fn pages(&self, count: usize) -> Range<usize> {
        let (first, last) = (self.anchor.min(self.focus), self.anchor.max(self.focus));
        first.0.min(count)..last.0.saturating_add(1).min(count)
    }

    /// The chosen ones of the `count` words of a page.
    pub fn on_page(&self, page: usize, count: usize) -> Range<usize> {
        let (first, last) = (self.anchor.min(self.focus), self.anchor.max(self.focus));
        let start = if page == first.0 { first.1 } else { 0 };
        let end = if page == last.0 {
            last.1.saturating_add(1)
        } else {
            count
        };
        let inside = (first.0..=last.0).contains(&page);
        let start = start.min(count);
        start..if inside {
            end.clamp(start, count)
        } else {
            start
        }
    }
}

#[cfg(test)]
mod tests {
    use djvu_rs::djvu_document::DjVuDocument;

    use super::*;

    fn word(text: &str, left: f32, top: f32, end: End) -> Word {
        Word {
            text: text.into(),
            area: Some([left, top, left + 0.1, top + 0.05]),
            end,
        }
    }

    #[test]
    fn reads_the_words_of_a_page_in_lines() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/cyrillic_simonovich_co2.djvu"
        );
        let document = DjVuDocument::parse(&std::fs::read(path).unwrap()).unwrap();
        let page = document.page(2).unwrap();
        assert!(exists(page));
        let words = words(page);
        assert_eq!(words[0].text, "Углекислота.");
        assert!(words[0].end >= End::Line);
        assert!(words.iter().all(|word| !word.text.trim().is_empty()));
        assert!(copy(&words[..3]).starts_with("Углекислота.\r\nПростое "));
        // As many lines as the page has.
        let lines = words.iter().filter(|word| word.end >= End::Line).count();
        assert!((20..60).contains(&lines), "{lines}");
    }

    #[test]
    fn copies_spaces_and_lines_between_the_words() {
        let words = [
            word("a", 0.0, 0.0, End::Nothing),
            word("b", 0.1, 0.0, End::Space),
            word("c", 0.2, 0.0, End::Line),
            word("d", 0.0, 0.1, End::Paragraph),
        ];
        assert_eq!(copy(&words), "ab c\r\nd");
        assert_eq!(copy(&words[1..3]), "b c");
        assert_eq!(copy(&[]), "");
        let lines = join(words.iter().filter_map(|word| word.area));
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn finds_the_nearest_word_of_the_line() {
        let words = [
            word("left", 0.1, 0.1, End::Space),
            word("right", 0.3, 0.1, End::Line),
            word("below", 0.1, 0.2, End::Line),
            Word {
                area: None,
                ..word("nowhere", 0.0, 0.0, End::Line)
            },
        ];
        let at = |x, y| nearest(&words, (x, y), (600.0, 800.0));
        assert_eq!(at(0.15, 0.12), Some(0));
        assert_eq!(at(0.9, 0.12), Some(1));
        assert_eq!(at(0.0, 1.0), Some(2));
        assert_eq!(nearest(&words[3..], (0.5, 0.5), (600.0, 800.0)), None);
    }

    #[test]
    fn turns_clockwise() {
        // The upper left corner goes to the upper right one.
        assert_eq!(turn_point((0.0, 0.0), 1), (1.0, 0.0));
        assert_eq!(turn([0.0, 0.0, 0.25, 0.5], 1), [0.5, 0.0, 1.0, 0.25]);
        for turns in 0..4 {
            let area = [0.125, 0.25, 0.5, 0.75];
            assert_eq!(turn(turn(area, turns), 4 - turns), area);
        }
    }

    #[test]
    fn a_selection_goes_over_pages_in_both_directions() {
        for (anchor, focus) in [((1, 5), (3, 2)), ((3, 2), (1, 5))] {
            let selection = Selection { anchor, focus };
            assert_eq!(selection.pages(10), 1..4);
            assert!(selection.on_page(0, 9).is_empty());
            assert_eq!(selection.on_page(1, 9), 5..9);
            assert_eq!(selection.on_page(2, 9), 0..9);
            assert_eq!(selection.on_page(3, 9), 0..3);
            assert!(selection.on_page(4, 9).is_empty());
            // The page has fewer words than before.
            assert!(selection.on_page(1, 2).is_empty());
        }
        assert_eq!(Selection::ALL.pages(4), 0..4);
        assert_eq!(Selection::ALL.on_page(3, 7), 0..7);
        let one = Selection {
            anchor: (0, 4),
            focus: (0, 4),
        };
        assert_eq!(one.on_page(0, 9), 4..5);
    }
}
