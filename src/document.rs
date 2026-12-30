//! Opening DjVu files, with limits that suit a plugin living in someone
//! else's process.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use djvu_rs::djvu_document::{DjVuDocument, DjVuPage, DocError};
use djvu_rs::iff::{IffChunk, parse_form};
use djvu_rs::metadata::DjVuMetadata;
use djvu_rs::resource_limits::{ParseOptions, ResourceLimits};
use djvu_rs::{ComponentId, ComponentKind, ComponentResolveError};

use crate::chunks;
use crate::lang::strings;
use crate::rescue::{self, Part};
use crate::{outline, text};

/// Largest file the plugin reads. 32-bit Total Commander has 2-4 GB of address
/// space for everything, and parsing holds two copies of the file for a while.
#[cfg(target_pointer_width = "64")]
const MAX_FILE_BYTES: u64 = 1 << 30;
#[cfg(not(target_pointer_width = "64"))]
const MAX_FILE_BYTES: u64 = 256 << 20;

/// The same for a file of which only the first page is needed.
#[cfg(target_pointer_width = "64")]
const MAX_PAGE_BYTES: u64 = 64 << 20;
#[cfg(not(target_pointer_width = "64"))]
const MAX_PAGE_BYTES: u64 = 32 << 20;

const SIGNATURE: &[u8; 8] = b"AT&TFORM";

#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    TooLarge { bytes: u64, limit: u64 },
    OutOfMemory { bytes: u64 },
    Document(DocError),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = strings();
        let mib = |bytes: &u64| bytes.div_ceil(1 << 20);
        match self {
            Self::Io(error) => write!(f, "{}: {error}", text.cannot_read),
            Self::TooLarge { bytes, limit } => {
                let (bytes, limit) = (mib(bytes), mib(limit));
                write!(f, "{}: {bytes} > {limit}", text.file_too_large)
            }
            Self::OutOfMemory { bytes } => write!(f, "{}: {}", text.no_memory, mib(bytes)),
            Self::Document(error) => write!(f, "{}: {error}", text.bad_file),
        }
    }
}

/// Whether these are the first bytes of a DjVu file.
pub fn is_start(data: &[u8]) -> bool {
    data.starts_with(SIGNATURE)
}

/// Whether the file starts with the DjVu signature. Reads only 8 bytes.
pub fn has_signature(path: &Path) -> bool {
    let mut start = [0; SIGNATURE.len()];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut start))
        .is_ok_and(|()| start == *SIGNATURE)
}

/// A document, with what is known about its damage.
pub struct Document {
    inner: DjVuDocument,
    flaws: BTreeMap<usize, Flaw>,
    /// Size of all files that were read.
    bytes: u64,
    files: usize,
}

/// Damage of one page.
enum Flaw {
    /// There is nothing to show. An empty page stands in its place.
    Lost(String),
    /// Some data is missing.
    Incomplete(String),
}

impl Document {
    fn new(inner: DjVuDocument, flaws: BTreeMap<usize, Flaw>) -> Self {
        Self {
            inner,
            flaws,
            bytes: 0,
            files: 1,
        }
    }

    /// A document without damage.
    #[cfg(test)]
    pub fn intact(data: &[u8]) -> Self {
        let inner = DjVuDocument::parse(data).expect("an intact document");
        Self::new(inner, BTreeMap::new())
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn files(&self) -> usize {
        self.files
    }

    pub fn damaged_pages(&self) -> usize {
        self.flaws.len()
    }

    /// What the author has written about the document.
    pub fn metadata(&self) -> Option<DjVuMetadata> {
        self.inner.metadata().ok()?
    }

    /// Whether the file has small pictures of its pages. The plugin does not
    /// use them.
    pub fn has_thumbnails(&self) -> bool {
        let parts = self.inner.component_directory().unwrap_or_default();
        parts.iter().any(|part| part.kind == 'T')
    }

    pub fn page_count(&self) -> usize {
        self.inner.page_count()
    }

    /// The page, or the reason why there is none.
    pub fn page(&self, page: usize) -> Result<&DjVuPage, String> {
        match self.flaws.get(&page) {
            Some(Flaw::Lost(reason)) => Err(reason.clone()),
            _ => self.inner.page(page).map_err(|error| error.to_string()),
        }
    }

    /// What is wrong with a page that can still be shown.
    pub fn flaw(&self, page: usize) -> Option<&str> {
        match self.flaws.get(&page)? {
            Flaw::Lost(reason) | Flaw::Incomplete(reason) => Some(reason),
        }
    }

    /// Whether there is anything to search in.
    pub fn has_text(&self) -> bool {
        (0..self.page_count()).any(|page| self.page(page).is_ok_and(text::exists))
    }

    /// The table of contents.
    pub fn outline(&self, names: &outline::Names) -> Vec<outline::Entry> {
        outline::read(&self.inner, names)
    }

    pub fn names(&self) -> outline::Names {
        outline::Names::read(&self.inner)
    }

    /// Tells about the damaged pages, if there are any.
    pub fn note(&self) -> Option<String> {
        let (first, _) = self.flaws.first_key_value()?;
        let count = self.flaws.len();
        let text = strings();
        Some(format!(
            "{}: {count}, {} {}",
            text.incomplete_pages,
            text.first,
            first + 1
        ))
    }
}

/// Reads and parses a document. `stopped` tells when nobody needs it any more.
///
/// The file is read into memory rather than mapped: a failed read of a mapped
/// file on a network drive is a Windows exception, not a Rust error, and would
/// take Total Commander down.
pub fn open(path: &Path, stopped: &dyn Fn() -> bool) -> Result<Document, OpenError> {
    open_up_to(MAX_FILE_BYTES, path, stopped)
}

fn open_up_to(limit: u64, path: &Path, stopped: &dyn Fn() -> bool) -> Result<Document, OpenError> {
    let data = read(path, limit)?;
    let mut files = Files::beside(path, limit - data.len() as u64, stopped);
    let mut document = parse(&data, &mut files)?;
    document.bytes = limit - files.left;
    document.files = files.count;
    Ok(document)
}

/// Opens a document only for its first page. In a long one, this reads the
/// directory, the page and what it refers to, and leaves the rest alone.
pub fn open_first_page(path: &Path, stopped: &dyn Fn() -> bool) -> Result<Document, OpenError> {
    match first_page(path, stopped) {
        Some(document) => Ok(document),
        // It has one page, or it is damaged.
        None => open_up_to(MAX_PAGE_BYTES, path, stopped),
    }
}

/// The first of many pages, if everything it needs is intact.
fn first_page(path: &Path, stopped: &dyn Fn() -> bool) -> Option<Document> {
    /// Enough for as many parts as there can be.
    const MAX_DIRECTORY: u64 = 4 << 20;
    /// Up to the contents of the directory, which is the first chunk.
    const HEAD: u64 = 24;
    let mut file = File::open(path).ok()?;
    let head = read_at(&mut file, 0, HEAD)?;
    let kinds = (chunks::tag(&head, 12)?, chunks::tag(&head, 16)?);
    if !is_start(&head) || kinds != (*b"DJVM", *b"DIRM") {
        return None;
    }
    let length = u32::from_be_bytes(chunks::tag(&head, 20)?).into();
    let directory = (length <= MAX_DIRECTORY).then(|| read_at(&mut file, HEAD, length))??;
    let entries = rescue::list(&directory)?;

    let mut files = Files::beside(path, MAX_PAGE_BYTES, stopped);
    let mut take = |entry: &rescue::Entry| match entry.place {
        Some(place) => files.part_at(&mut file, place),
        None => files.part(&entry.name).ok(),
    };
    let entry = entries.iter().find(|entry| entry.is_page)?;
    let page = take(entry)?;
    let form = parse_form(&page.bytes).ok()?;
    let needed = form.chunks.iter().filter(|chunk| chunk.id == *b"INCL");
    let needed: BTreeSet<_> = needed
        .map(|chunk| rescue::include_name(chunk.data))
        .collect();
    let (mut names, mut parts) = (Vec::new(), Vec::new());
    for name in &needed {
        let mut shared = entries.iter().filter(|entry| entry.is_shared);
        parts.push(take(shared.find(|entry| entry.name == *name)?)?);
        names.push(&**name);
    }
    parts.push(page);
    let index = rescue::index_of_page(&names, &entry.name)?;
    let mut parts = parts.into_iter();
    // They are asked for in the order of the index.
    let mut document = assemble(&index, |_, _| parts.next().ok_or_else(String::new)).ok()?;
    document.bytes = MAX_PAGE_BYTES - files.left;
    document.files = files.count;
    document.flaws.is_empty().then_some(document)
}

fn parse(data: &[u8], files: &mut Files) -> Result<Document, OpenError> {
    let error = match DjVuDocument::parse_with_options(data, &options()) {
        Ok(inner) => {
            let page = inner.page(0).ok().filter(|_| inner.page_count() == 1);
            let full = page.and_then(|page| files.with_dictionary(data, page));
            return Ok(full.unwrap_or_else(|| Document::new(inner, BTreeMap::new())));
        }
        Err(DocError::NoResolver) => match rescue::index_of_files(data) {
            Some(index) => {
                return assemble(&index, |_, name| files.part(name)).map_err(OpenError::Document);
            }
            None => DocError::NoResolver,
        },
        Err(error) => error,
    };
    rescue(data, files).ok_or(OpenError::Document(error))
}

fn options() -> ParseOptions {
    let limits = ResourceLimits::inherited().with_max_file_bytes(Some(MAX_FILE_BYTES));
    ParseOptions::default().with_limits(Some(limits))
}

/// Opens what is left of a damaged document, or nothing if no page is.
fn rescue(data: &[u8], files: &mut Files) -> Option<Document> {
    let document = if let Some(remains) = rescue::many(data) {
        assemble(&remains.index, |number, _| remains.part(number))
    } else if let Some(index) = rescue::index_of_files(data) {
        assemble(&index, |_, name| files.part(name))
    } else {
        let part = rescue::single(data)?;
        let inner = DjVuDocument::parse_with_options(&part.bytes, &options());
        inner.map(|inner| {
            let flaw = |text: &str| (0, Flaw::Incomplete(text.into()));
            Document::new(inner, part.flaw.map(flaw).into_iter().collect())
        })
    };
    document.ok().filter(|document| {
        let lost = |flaw: &&Flaw| matches!(flaw, Flaw::Lost(_));
        document.flaws.values().filter(lost).count() < document.page_count()
    })
}

/// Builds a document from parts. `take` gives a part by its number and name. A
/// page that cannot be had becomes an empty one, so that the others keep their
/// numbers.
fn assemble(
    index: &[u8],
    take: impl FnMut(usize, &str) -> Result<Part, String>,
) -> Result<Document, DocError> {
    /// A4 at 300 dpi.
    const EMPTY_PAGE: [u8; 10] = [9, 176, 13, 180, 24, 0, 44, 1, 22, 0];
    struct Progress<T> {
        take: T,
        parts: usize,
        pages: usize,
        flaws: BTreeMap<usize, Flaw>,
    }
    let progress = RefCell::new(Progress {
        take,
        parts: 0,
        pages: 0,
        flaws: BTreeMap::new(),
    });
    // Called once for every part, in the order of the index.
    let resolver = |component: &ComponentId| {
        let progress = &mut *progress.borrow_mut();
        let number = progress.parts;
        progress.parts += 1;
        let mut take = || (progress.take)(number, &component.name);
        Ok::<_, ComponentResolveError>(match component.kind {
            ComponentKind::Page => {
                let page = progress.pages;
                progress.pages += 1;
                match take().and_then(check_page) {
                    Ok(part) => {
                        if let Some(flaw) = part.flaw {
                            progress.flaws.insert(page, Flaw::Incomplete(flaw.into()));
                        }
                        part.bytes
                    }
                    Err(reason) => {
                        progress.flaws.insert(page, Flaw::Lost(reason));
                        let (id, data) = (*b"INFO", &EMPTY_PAGE[..]);
                        chunks::write(b"DJVU", &[IffChunk { id, data }])
                    }
                }
            }
            // Not used.
            ComponentKind::Thumbnail => chunks::write(b"THUM", &[]),
            // A page that needs a lost dictionary says so when it is rendered.
            _ => match take() {
                Ok(part) if chunks::tag(&part.bytes, 12) == Some(*b"DJVI") => part.bytes,
                _ => chunks::write(b"DJVI", &[]),
            },
        })
    };
    let inner = DjVuDocument::parse_with_component_resolver(index, &resolver)?;
    Ok(Document::new(inner, progress.into_inner().flaws))
}

/// Makes sure that the library takes this page, because it would refuse the
/// whole document otherwise.
fn check_page(part: Part) -> Result<Part, String> {
    match chunks::tag(&part.bytes, 12) {
        Some(form) if rescue::is_page(form) => {}
        _ => return Err(strings().page_missing.into()),
    }
    match DjVuDocument::parse_with_options(&part.bytes, &options()) {
        Ok(_) => Ok(part),
        Err(error) => Err(error.to_string()),
    }
}

/// Files that belong to a document of several files.
struct Files<'a> {
    directory: &'a Path,
    /// How much may still be read, in bytes.
    left: u64,
    /// How many have been read.
    count: usize,
    stopped: &'a dyn Fn() -> bool,
}

impl<'a> Files<'a> {
    /// The files in the directory of the document.
    fn beside(path: &'a Path, left: u64, stopped: &'a dyn Fn() -> bool) -> Self {
        Self {
            directory: path.parent().unwrap_or(Path::new("")),
            left,
            count: 1,
            stopped,
        }
    }

    /// An intact part of the document itself.
    fn part_at(&mut self, file: &mut File, place: u64) -> Option<Part> {
        const HEAD: u64 = 8;
        let head = read_at(file, place, HEAD)?;
        let length = u64::from(u32::from_be_bytes(chunks::tag(&head, 4)?)) + HEAD;
        if !head.starts_with(b"FORM") || length > self.left || (self.stopped)() {
            return None;
        }
        self.left -= length;
        let mut bytes = SIGNATURE[..4].to_vec();
        bytes.extend(read_at(file, place, length)?);
        parse_form(&bytes).is_ok().then_some(())?;
        Some(Part { bytes, flaw: None })
    }

    fn part(&mut self, name: &str) -> Result<Part, String> {
        if (self.stopped)() {
            return Err(String::new());
        }
        let explain = |reason: &dyn fmt::Display| format!("{name}: {reason}");
        if !is_file_name(name) {
            return Err(explain(&strings().bad_file_name));
        }
        let path = self.directory.join(name);
        let data = read(&path, self.left).map_err(|error| explain(&error))?;
        self.left -= data.len() as u64;
        self.count += 1;
        if parse_form(&data).is_ok() {
            return Ok(Part {
                bytes: data,
                flaw: None,
            });
        }
        rescue::single(&data).ok_or_else(|| explain(&strings().bad_file))
    }

    /// A page of such a document that is opened alone: puts the dictionary from
    /// the other file into it.
    fn with_dictionary(&mut self, data: &[u8], page: &DjVuPage) -> Option<Document> {
        if page.find_chunk(b"INCL").is_none() || page.find_chunk(b"Djbz").is_some() {
            return None;
        }
        let form = parse_form(data).ok()?;
        let names = form.chunks.iter().filter(|chunk| chunk.id == *b"INCL");
        let dictionary = names
            .filter_map(|chunk| self.part(&rescue::include_name(chunk.data)).ok())
            .find_map(|part| {
                let form = parse_form(&part.bytes).ok()?;
                let chunk = form.chunks.iter().find(|chunk| chunk.id == *b"Djbz")?;
                Some(chunk.data.to_vec())
            })?;
        let (id, data) = (*b"Djbz", &*dictionary);
        let mut chunks = form.chunks;
        chunks.retain(|chunk| chunk.id != *b"INCL");
        chunks.insert(0, IffChunk { id, data });
        let page = chunks::write(b"DJVU", &chunks);
        let inner = DjVuDocument::parse_with_options(&page, &options()).ok()?;
        Some(Document::new(inner, BTreeMap::new()))
    }
}

/// Whether a name from a document means a file beside it, and nothing else: no
/// other directory, network share, stream or device.
fn is_file_name(name: &str) -> bool {
    const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let bad = |letter: char| letter.is_control() || r#"\/:*?"<>|"#.contains(letter);
    // Windows ignores dots and spaces at the end, and what follows the name of
    // a device.
    let stem = name.split('.').next().unwrap_or_default().trim();
    let stem = stem.to_uppercase();
    let port = ["COM", "LPT"].iter().any(|port| {
        let mut number = stem.strip_prefix(port).unwrap_or_default().chars();
        // Windows takes ¹, ² and ³ as well.
        number.next().is_some_and(char::is_numeric) && number.next().is_none()
    });
    !name.is_empty()
        && !name.contains(bad)
        && !name.ends_with(['.', ' '])
        && !DEVICES.contains(&&*stem)
        && !port
}

/// Reads a piece of a file, or nothing if it is not there as a whole.
fn read_at(file: &mut File, place: u64, length: u64) -> Option<Vec<u8>> {
    let end = place.checked_add(length)?;
    if end > file.metadata().ok()?.len() {
        return None;
    }
    let length = usize::try_from(length).ok()?;
    let mut data = Vec::new();
    data.try_reserve_exact(length).ok()?;
    data.resize(length, 0);
    file.seek(SeekFrom::Start(place)).ok()?;
    file.read_exact(&mut data).ok()?;
    Some(data)
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, OpenError> {
    let file = File::open(path).map_err(OpenError::Io)?;
    let bytes = file.metadata().map_err(OpenError::Io)?.len();
    if bytes > limit {
        return Err(OpenError::TooLarge { bytes, limit });
    }
    let mut data = Vec::new();
    // A failed `try_reserve` is an error; a failed ordinary allocation would
    // abort the process.
    usize::try_from(bytes)
        .ok()
        .and_then(|len| data.try_reserve_exact(len).ok())
        .ok_or(OpenError::OutOfMemory { bytes })?;
    // `take` keeps a file that is still growing within the reserved memory.
    file.take(bytes)
        .read_to_end(&mut data)
        .map_err(OpenError::Io)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::{env, fs};

    use djvu_rs::djvm::to_indirect;
    use djvu_rs::djvu_render::CancelToken;

    use super::*;
    use crate::layout::Strip;
    use crate::render::{Picture, render};
    use crate::scale::Smoothing;

    /// 12 pages that share one dictionary. The parts of the file, in this
    /// order: the directory, the dictionary, the pages.
    const BOOK: &[u8] = include_bytes!("../tests/data/cyrillic_simonovich_co2.djvu");

    /// A directory that is deleted in the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let name = format!("tc-ramzes-djvu-viewer-{name}-{}", std::process::id());
            let path = env::temp_dir().join(name);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, data: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, data).unwrap();
            path
        }

        fn open(&self, data: &[u8]) -> Result<Document, OpenError> {
            open(&self.write("test.djvu", data), &|| false)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Places of the parts of `BOOK`.
    fn places() -> Vec<usize> {
        let forms = BOOK.windows(4).enumerate().skip(16);
        let forms = forms.filter(|(_, tag)| tag == b"FORM");
        let places: Vec<_> = forms.map(|(place, _)| place).collect();
        assert_eq!(places.len(), 13);
        places
    }

    fn draw(document: &Document, page: usize) -> Picture {
        let strip = Strip {
            page,
            turns: 0,
            size: (300, 400),
            top: 0,
            rows: 400,
            smoothing: Smoothing::Grey,
        };
        render(document.page(page).unwrap(), strip, &CancelToken::new()).unwrap()
    }

    /// Pages with nothing to show, and pages with a part of their data.
    fn damage(document: &Document) -> (Vec<usize>, Vec<usize>) {
        let mut damage = (Vec::new(), Vec::new());
        for (page, flaw) in &document.flaws {
            match flaw {
                Flaw::Lost(_) => damage.0.push(*page),
                Flaw::Incomplete(_) => damage.1.push(*page),
            }
        }
        damage
    }

    /// All pages without damage look as they should.
    fn check_pages(document: &Document) {
        let intact = Document::intact(BOOK);
        assert_eq!(document.page_count(), 12);
        for page in (0..12).filter(|page| !document.flaws.contains_key(page)) {
            let picture = draw(document, page);
            assert!(picture.warning.is_none(), "{:?}", picture.warning);
            assert!(picture.pixels == draw(&intact, page).pixels, "page {page}");
        }
    }

    #[test]
    fn opens_the_whole_pages_of_a_cut_file() {
        let scratch = Scratch::new("cut");
        let document = scratch.open(BOOK).unwrap();
        assert!(document.flaws.is_empty() && document.note().is_none());

        // The last byte only makes the length even.
        let last = scratch.open(&BOOK[..BOOK.len() - 1]).unwrap();
        assert_eq!(damage(&last), (vec![], vec![]));
        check_pages(&last);
        let last = scratch.open(&BOOK[..BOOK.len() - 2]).unwrap();
        assert_eq!(damage(&last), (vec![], vec![11]));
        check_pages(&last);

        // In the middle of page 7: it has lost its text layer at least.
        let place = places()[7];
        let half = scratch.open(&BOOK[..place + 17000]).unwrap();
        assert_eq!(damage(&half), (vec![7, 8, 9, 10, 11], vec![6]));
        assert!(half.note().unwrap().ends_with(" 7"));
        check_pages(&half);
        draw(&half, 6);

        // Nothing but the directory and the dictionary.
        assert!(scratch.open(&BOOK[..places()[1]]).is_err());
        for length in 0..200 {
            let _ = scratch.open(&BOOK[..length]);
        }
    }

    #[test]
    fn a_damaged_part_costs_one_page() {
        let scratch = Scratch::new("part");
        for (page, place) in places().into_iter().skip(1).enumerate() {
            // The word FORM, the length and the type are not needed.
            for word in 0..3 {
                let mut data = BOOK.to_vec();
                data[place + word * 4..][..4].fill(0xEE);
                let document = scratch.open(&data).unwrap();
                assert_eq!(
                    damage(&document),
                    (vec![], vec![]),
                    "page {page}, word {word}"
                );
                check_pages(&document);
            }
            let mut data = BOOK.to_vec();
            data[place..place + 60].fill(0xEE);
            let document = scratch.open(&data).unwrap();
            assert_eq!(damage(&document), (vec![page], vec![]));
            check_pages(&document);
        }
    }

    #[test]
    fn a_damaged_directory_costs_nothing() {
        let scratch = Scratch::new("directory");
        // The length of the file, the name and the length of the directory, its
        // list of places, its names.
        for (start, end) in [(8, 12), (16, 20), (20, 24), (24, 25), (27, 60), (85, 140)] {
            let mut data = BOOK.to_vec();
            data[start..end].fill(0xEE);
            let document = scratch.open(&data).unwrap();
            assert_eq!(damage(&document), (vec![], vec![]), "{start}..{end}");
            check_pages(&document);
            assert_eq!(
                document.outline(&document.names()).len(),
                8,
                "{start}..{end}"
            );
        }
    }

    #[test]
    fn a_damaged_outline_costs_only_itself() {
        let scratch = Scratch::new("outline");
        let document = scratch.open(BOOK).unwrap();
        assert!(document.has_text());
        let outline = document.outline(&document.names());
        let pages: Vec<_> = outline.iter().map(|entry| entry.page).collect();
        let expected = [Some(0), Some(2), Some(7), Some(9), Some(10), Some(11)];
        assert_eq!(pages[..6], expected);
        assert_eq!(pages[6..], [None, None]);

        let place = BOOK.windows(4).position(|tag| tag == b"NAVM").unwrap();
        for (start, end) in [(0, 4), (4, 8), (8, 20), (20, 60)] {
            let mut data = BOOK.to_vec();
            data[place + start..place + end].fill(0xEE);
            let document = scratch.open(&data).unwrap();
            assert_eq!(damage(&document), (vec![], vec![]), "{start}..{end}");
            check_pages(&document);
        }
    }

    #[test]
    fn a_place_in_the_directory_counts_once() {
        let scratch = Scratch::new("repeated");
        let place = places()[1] as u32;
        let mut directory = vec![0x81, 0xFF, 0xFF];
        directory.extend((0..0xFFFF).flat_map(|_| place.to_be_bytes()));
        let mut data = chunks::write(
            b"DJVM",
            &[IffChunk {
                id: *b"DIRM",
                data: &directory,
            }],
        );
        let at = data.len() as u32;
        data.extend(&BOOK[places()[1]..places()[2]]);
        for number in 0..0xFFFF {
            data[27 + number * 4..][..4].copy_from_slice(&at.to_be_bytes());
        }
        let document = scratch.open(&data).unwrap();
        assert_eq!(document.page_count(), 0xFFFF);
        assert_eq!(damage(&document).0.len(), 0xFFFE);
    }

    #[test]
    fn opens_a_document_of_several_files() {
        let scratch = Scratch::new("files");
        let split = to_indirect(BOOK).unwrap();
        let index = scratch.write("index.djvu", &split.index);
        for (name, data) in &split.components {
            scratch.write(name, data);
        }
        let document = open(&index, &|| false).unwrap();
        assert_eq!(damage(&document), (vec![], vec![]));
        check_pages(&document);
        let parts = split.components.iter().map(|(_, data)| data.len());
        let bytes = split.index.len() + parts.sum::<usize>();
        assert_eq!(document.bytes(), bytes as u64);
        assert_eq!(document.files(), split.components.len() + 1);

        // One page alone, with the dictionary from its file.
        let (name, _) = &split.components[4];
        let page = open(&scratch.0.join(name), &|| false).unwrap();
        assert_eq!((page.page_count(), page.files()), (1, 2));
        assert!(draw(&page, 0).pixels == draw(&document, 3).pixels);

        fs::remove_file(scratch.0.join(&split.components[1].0)).unwrap();
        let (name, data) = &split.components[2];
        scratch.write(name, &data[..data.len() - 1]);
        let (name, _) = &split.components[3];
        scratch.write(name, b"not a page");
        let document = open(&index, &|| false).unwrap();
        assert_eq!(damage(&document), (vec![0, 2], vec![1]));
        let reason = document.page(0).err().unwrap();
        assert!(reason.starts_with(&split.components[1].0), "{reason}");
        check_pages(&document);

        // The rest of the files is not read when the window is closed.
        assert_eq!(damage(&open(&index, &|| true).unwrap()).0.len(), 12);
    }

    #[test]
    fn opens_the_first_page_alone() {
        let scratch = Scratch::new("first");
        let expected = draw(&Document::intact(BOOK), 0).pixels;
        let check = |path: &Path, pages: usize| {
            let document = open_first_page(path, &|| false).unwrap();
            assert_eq!(document.page_count(), pages);
            let picture = draw(&document, 0);
            assert!(picture.warning.is_none() && picture.pixels == expected);
            document
        };
        // The dictionary, the page, and nothing else.
        let places = places();
        let book = scratch.write("book.djvu", BOOK);
        let document = check(&book, 1);
        let bytes = document.bytes() as usize;
        assert!(bytes.abs_diff(places[2] - places[0]) < 4, "{bytes}");
        check(&scratch.write("cut.djvu", &BOOK[..places[2]]), 1);

        // With damage before the page, all of the file is needed.
        for (place, pages) in [(24, 12), (places[0], 12), (places[1], 12), (places[5], 1)] {
            let mut data = BOOK.to_vec();
            data[place..place + 4].fill(0xEE);
            check(&scratch.write("damaged.djvu", &data), pages);
        }

        let split = to_indirect(BOOK).unwrap();
        let index = scratch.write("index.djvu", &split.index);
        for (name, data) in &split.components[..2] {
            scratch.write(name, data);
        }
        assert_eq!(check(&index, 1).files(), 3);
        check(&scratch.0.join(&split.components[1].0), 1);

        for length in 0..200 {
            let cut = scratch.write("short.djvu", &BOOK[..length]);
            assert!(open_first_page(&cut, &|| false).is_err());
        }
    }

    #[test]
    fn reads_no_files_elsewhere() {
        let scratch = Scratch::new("elsewhere");
        let inner = scratch.0.join("inner");
        fs::create_dir(&inner).unwrap();
        let page = &to_indirect(BOOK).unwrap().components[1].1;
        let outside = scratch.write("outside.djvu", page);
        let outside = outside.to_str().unwrap();
        fs::write(inner.join("page.djvu"), page).unwrap();
        let names = ["page.djvu", "../outside.djvu", "..\\outside.djvu", outside];
        let index = djvu_rs::djvm::create_indirect(&names).unwrap();
        fs::write(inner.join("index.djvu"), index).unwrap();
        let document = open(&inner.join("index.djvu"), &|| false).unwrap();
        assert_eq!(damage(&document), (vec![1, 2, 3], vec![]));
    }

    #[test]
    fn takes_only_plain_file_names() {
        for name in [
            "p0001.djvu",
            "Страница 1.djvu",
            "dict.iff",
            ".hidden",
            "comb.djvu",
            "a..b",
        ] {
            assert!(is_file_name(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "../a.djvu",
            "..\\a.djvu",
            "/etc/passwd",
            "C:\\a.djvu",
            "C:a.djvu",
            "\\\\server\\share\\a.djvu",
            "file://server/a",
            "a.djvu:stream",
            "a.djvu ",
            "a.djvu.",
            "nul",
            "NUL.djvu",
            "con .djvu",
            "COM1",
            "com¹.djvu",
            "lpt9.txt",
            "CONIN$",
            "a\0b",
            "a\nb",
        ] {
            assert!(!is_file_name(name), "{name}");
        }
    }
}
