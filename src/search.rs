//! Search in the text layer of a document.
//!
//! Reading the text of a page takes less than a millisecond, so the text is not
//! kept: every search reads it again in a thread of its own. The thread starts
//! at the page on the screen and goes round, so that the nearest matches come
//! first.

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use djvu_rs::djvu_document::DjVuPage;

use crate::document::Document;
use crate::text::{self, Area, End, Word};
use crate::{guard, module};

/// More matches than anybody goes through. Limits the memory.
const MAX_MATCHES: usize = 100_000;

/// The window is told about new matches this often.
const NEWS: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    pub text: String,
    pub match_case: bool,
    pub whole_words: bool,
}

/// A place in the text, in one area for every line. There is none if the
/// document does not say where its words are.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    pub areas: Vec<Area>,
}

/// Number of a match: its page and its number there.
pub type Number = (usize, usize);

/// What a step through the matches finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Found(Number),
    /// The pages on the way have not been searched yet.
    Wait,
    Nothing,
}

/// Matches found so far.
pub struct Matches {
    /// `None` for pages that have not been searched yet.
    pages: Vec<Option<Vec<Match>>>,
    pub total: usize,
    pub done: bool,
    stopped: bool,
}

impl Matches {
    pub fn on_page(&self, page: usize) -> &[Match] {
        let found = self.pages.get(page).and_then(Option::as_deref);
        found.unwrap_or_default()
    }

    /// The next match after `from`, or the one before it. Goes on at the other
    /// end of the document. Without a number, starts on `page` itself.
    pub fn step(&self, page: usize, from: Option<usize>, forward: bool) -> Step {
        let count = self.pages.len();
        for distance in 0..=count {
            let page = match forward {
                true => (page + distance) % count,
                false => (page + count * 2 - distance) % count,
            };
            let Some(found) = &self.pages[page] else {
                return Step::Wait;
            };
            let number = match (distance, from, forward) {
                (0, Some(from), true) => Some(from + 1),
                (0, Some(from), false) => from.checked_sub(1),
                (_, _, true) => Some(0),
                (_, _, false) => found.len().checked_sub(1),
            };
            if let Some(number) = number.filter(|&number| number < found.len()) {
                return Step::Found((page, number));
            }
        }
        Step::Nothing
    }

    /// Which one of all matches this is, from 1.
    pub fn position(&self, (page, number): Number) -> usize {
        let before = self.pages[..page].iter().flatten();
        before.map(Vec::len).sum::<usize>() + number + 1
    }
}

/// A running or finished search. Dropping it ends the thread.
pub struct Search {
    pub query: Query,
    shared: Arc<Shared>,
}

struct Shared {
    matches: Mutex<Matches>,
    news: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Matches> {
        self.matches.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Search {
    /// Searches the document from `first` on. `notify` is called from the
    /// thread when there is something new, never after the search is dropped.
    pub fn start(
        document: Arc<Document>,
        query: Query,
        first: usize,
        notify: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let needle = fold(&query.text, query.match_case);
        let shared = Arc::new(Shared {
            matches: Mutex::new(Matches {
                pages: vec![None; document.page_count()],
                total: 0,
                done: false,
                stopped: false,
            }),
            news: Condvar::new(),
        });
        let search = Self {
            query: query.clone(),
            shared: shared.clone(),
        };
        module::spawn(move || {
            let count = document.page_count();
            let mut told = None::<Instant>;
            for page in (0..count).map(|page| (first + page) % count) {
                let found = guard(Vec::new(), || {
                    let page = document.page(page);
                    page.map_or(Vec::new(), |page| find(page, &needle, &query))
                });
                let mut matches = shared.lock();
                if matches.stopped {
                    return;
                }
                let news = !found.is_empty();
                matches.total += found.len();
                matches.pages[page] = Some(found);
                if matches.total > MAX_MATCHES {
                    break;
                }
                if news && told.is_none_or(|told| told.elapsed() > NEWS) {
                    told = Some(Instant::now());
                    shared.news.notify_all();
                    notify();
                }
            }
            let mut matches = shared.lock();
            if matches.stopped {
                return;
            }
            for page in &mut matches.pages {
                page.get_or_insert_default();
            }
            matches.done = true;
            shared.news.notify_all();
            notify();
        })?;
        Ok(search)
    }

    pub fn matches(&self) -> MutexGuard<'_, Matches> {
        self.shared.lock()
    }

    /// Waits until `ready`, but not longer than `patience`.
    pub fn wait(&self, patience: Duration, mut ready: impl FnMut(&Matches) -> bool) {
        let matches = self.shared.lock();
        let waited = self
            .shared
            .news
            .wait_timeout_while(matches, patience, |matches| {
                !matches.done && !ready(matches)
            });
        drop(waited);
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.shared.lock().stopped = true;
    }
}

/// Makes texts comparable: small letters, one kind of quotes and dashes, single
/// spaces.
fn fold(text: &str, match_case: bool) -> Vec<char> {
    let mut folded = Vec::new();
    for letter in text.trim().chars() {
        push(&mut folded, letter, match_case);
    }
    folded
}

fn push(text: &mut Vec<char>, letter: char, match_case: bool) {
    if letter.is_whitespace() || letter.is_control() {
        if text.last().is_some_and(|&last| last != ' ') {
            text.push(' ');
        }
        return;
    }
    let letter = match letter {
        '«' | '»' | '“' | '”' | '„' | '‟' => '"',
        '‘' | '’' | '‚' | '`' => '\'',
        '‐' | '‑' | '‒' | '–' | '—' | '−' => '-',
        letter => letter,
    };
    match (match_case, letter) {
        (true, letter) => text.push(letter),
        (false, 'ё' | 'Ё') => text.push('е'),
        (false, letter) => text.extend(letter.to_lowercase()),
    }
}

/// A word in the text of the page.
struct Place {
    area: Option<Area>,
    /// Where it starts in the text.
    start: usize,
    end: usize,
}

/// The text of a page, made comparable, and the places of its words.
struct PageText {
    text: Vec<char>,
    words: Vec<Place>,
    match_case: bool,
}

impl PageText {
    fn read(words: &[Word], match_case: bool) -> Self {
        let mut text = Self {
            text: Vec::new(),
            words: Vec::new(),
            match_case,
        };
        for word in words {
            text.add(word);
        }
        text
    }

    fn add(&mut self, word: &Word) {
        let start = self.text.len();
        for letter in word.text.chars() {
            push(&mut self.text, letter, self.match_case);
        }
        self.words.push(Place {
            area: word.area,
            start,
            end: self.text.len(),
        });
        match word.end {
            End::Nothing => {}
            End::Space => push(&mut self.text, ' ', true),
            End::Line => self.end_line(),
            End::Paragraph => {
                self.end_line();
                push(&mut self.text, ' ', true);
            }
        }
    }

    /// Joins a word that is divided at the end of a line.
    fn end_line(&mut self) {
        while self.text.last() == Some(&' ') {
            self.text.pop();
        }
        let length = self.text.len();
        let divided = matches!(self.text.last(), Some('-' | '\u{ad}' | '¬'))
            && length > 1
            && self.text[length - 2].is_alphabetic();
        if divided {
            self.text.pop();
            if let Some(word) = self.words.last_mut() {
                word.end = self.text.len();
            }
        } else {
            push(&mut self.text, ' ', true);
        }
    }

    /// The areas of a part of the text, one for every line.
    fn areas(&self, start: usize, end: usize) -> Vec<Area> {
        let first = self.words.partition_point(|word| word.end <= start);
        let words = self.words[first..].iter();
        let words = words.take_while(|word| word.start < end);
        text::join(words.filter_map(|word| {
            let [left, top, right, bottom] = word.area?;
            // Letters are taken for equally wide.
            let place = |position: usize| {
                let inside = position.clamp(word.start, word.end) - word.start;
                let length = (word.end - word.start).max(1);
                left + (right - left) * inside as f32 / length as f32
            };
            Some([place(start), top, place(end), bottom])
        }))
    }
}

fn find(page: &DjVuPage, needle: &[char], query: &Query) -> Vec<Match> {
    let Some(&first) = needle.first() else {
        return Vec::new();
    };
    let page = PageText::read(&text::words(page), query.match_case);
    let text = &page.text;
    let is_letter = |place: Option<usize>| {
        let letter = place.and_then(|place| text.get(place));
        letter.is_some_and(|letter| letter.is_alphanumeric())
    };
    let mut found = Vec::new();
    let mut start = 0;
    while start + needle.len() <= text.len() {
        let end = start + needle.len();
        if text[start] != first || text[start..end] != *needle {
            start += 1;
            continue;
        }
        let part_of_word = is_letter(start.checked_sub(1)) || is_letter(Some(end));
        if query.whole_words && part_of_word {
            start += 1;
            continue;
        }
        let areas = page.areas(start, end);
        found.push(Match { areas });
        start = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Arc<Document> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/data/cyrillic_simonovich_co2.djvu"
        );
        Arc::new(crate::document::open(path.as_ref(), &|| false).unwrap())
    }

    fn search(query: Query, first: usize) -> Search {
        let search = Search::start(book(), query, first, || {}).unwrap();
        search.wait(Duration::from_secs(20), |_| false);
        assert!(search.matches().done);
        search
    }

    fn query(text: &str) -> Query {
        Query {
            text: text.into(),
            ..Query::default()
        }
    }

    #[test]
    fn finds_words_with_their_places() {
        let found = search(query("  КИСЛОТАМИ "), 0);
        let matches = found.matches();
        assert!(matches.total > 0);
        let all = (0..12).flat_map(|page| matches.on_page(page));
        assert_eq!(all.clone().count(), matches.total);
        for area in all.flat_map(|found| &found.areas) {
            let [left, top, right, bottom] = *area;
            assert!(0.0 <= left && left < right && right <= 1.0, "{area:?}");
            assert!(0.0 <= top && top < bottom && bottom <= 1.0, "{area:?}");
            // One line of text.
            assert!(bottom - top < 0.06, "{area:?}");
        }
        assert_eq!(search(query("нет такого слова"), 0).matches().total, 0);
        assert_eq!(search(query(" "), 0).matches().total, 0);
    }

    #[test]
    fn respects_case_and_whole_words() {
        let total = |query| search(query, 0).matches().total;
        let any = total(query("газ"));
        let exact = Query {
            match_case: true,
            ..query("ГАЗ")
        };
        let whole = Query {
            whole_words: true,
            ..query("газ")
        };
        assert!(any > 0);
        assert!(total(exact) < any);
        assert!(total(whole) < any);
    }

    #[test]
    fn steps_in_both_directions_and_around() {
        let found = search(query("углекислот"), 5);
        let matches = found.matches();
        assert!(matches.total > 3);
        let (mut at, mut seen) = ((0, None), Vec::new());
        for number in 1..=matches.total {
            let Step::Found(next) = matches.step(at.0, at.1, true) else {
                panic!("nothing after {at:?}");
            };
            assert_eq!(matches.position(next), number);
            seen.push(next);
            at = (next.0, Some(next.1));
        }
        assert_eq!(matches.step(at.0, at.1, true), Step::Found(seen[0]));
        for expected in seen.iter().rev().skip(1) {
            assert_eq!(matches.step(at.0, at.1, false), Step::Found(*expected));
            at = (expected.0, Some(expected.1));
        }
        let last = *seen.last().unwrap();
        assert_eq!(matches.step(at.0, at.1, false), Step::Found(last));
    }

    #[test]
    fn waits_for_pages_on_the_way() {
        let one = Match { areas: vec![] };
        let mut matches = Matches {
            pages: vec![None, Some(vec![one]), Some(vec![]), None],
            total: 1,
            done: false,
            stopped: false,
        };
        assert_eq!(matches.step(1, None, true), Step::Found((1, 0)));
        assert_eq!(matches.step(1, Some(0), true), Step::Wait);
        assert_eq!(matches.step(2, None, false), Step::Found((1, 0)));
        for page in &mut matches.pages {
            page.get_or_insert_default();
        }
        // The only match is also the next one.
        assert_eq!(matches.step(1, Some(0), true), Step::Found((1, 0)));
        matches.pages[1] = Some(vec![]);
        assert_eq!(matches.step(1, None, true), Step::Nothing);
    }

    /// Words with places, and lines from left to right.
    fn text(lines: &[&[&str]]) -> PageText {
        let mut words = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let top = row as f32 / 10.0;
            for (column, text) in line.iter().enumerate() {
                let left = column as f32 / 10.0;
                words.push(Word {
                    text: text.to_string(),
                    area: Some([left, top, left + 0.08, top + 0.05]),
                    end: match column + 1 == line.len() {
                        true => End::Line,
                        false => End::Space,
                    },
                });
            }
        }
        PageText::read(&words, false)
    }

    #[test]
    fn joins_divided_words_and_lines() {
        let text = text(&[&["Ёлка", "угле-"], &["кислота", "—", "«газ»"]]);
        let string: String = text.text.iter().collect();
        assert_eq!(string.trim(), "елка углекислота - \"газ\"");
        let start = string.chars().position(|letter| letter == 'у').unwrap();
        let areas = text.areas(start, start + "углекислота".chars().count());
        assert_eq!(areas.len(), 2);
        assert_eq!(areas[0], [0.1, 0.0, 0.18, 0.05]);
        assert_eq!(areas[1], [0.0, 0.1, 0.08, 0.15]);
        // Two words of a line make one area, a half of a word a half of it.
        assert_eq!(text.areas(0, start + 1).len(), 1);
        let half = text.areas(0, 2)[0];
        assert!((half[2] - 0.04).abs() < 0.001, "{half:?}");
    }
}
