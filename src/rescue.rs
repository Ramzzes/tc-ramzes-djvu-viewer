//! Documents whose structure is damaged, for example cut by a failed download.
//!
//! A document of many pages is a list of parts: pages and dictionaries that
//! several pages share. The directory at its start (the DIRM chunk) says where
//! the parts are and what they are called. Every part is looked for on its own,
//! so that the damage stays where it is.

use std::collections::HashSet;

use djvu_rs::bzz::bzz_decode;
use djvu_rs::bzz_encode::bzz_encode;
use djvu_rs::djvu_document::DjVuDocument;
use djvu_rs::iff::IffChunk;
use djvu_rs::{ComponentId, ComponentResolveError};

use crate::chunks::{self, Chunks, tag};
use crate::lang::strings;

/// Kinds of parts in the directory.
const SHARED: u8 = 0;
const PAGE: u8 = 1;
const THUMBNAILS: u8 = 2;

/// Where the chunks of a file start: after `AT&T`, `FORM`, the length and the
/// type of the document.
const BODY: usize = 16;

/// A part of a document, as a file of its own.
pub struct Part {
    pub bytes: Vec<u8>,
    /// What is wrong with it.
    pub flaw: Option<&'static str>,
}

/// What is left of a document of many pages.
pub struct Remains<'a> {
    /// A new directory for the parts, as an index of separate files.
    pub index: Vec<u8>,
    parts: Vec<Option<Piece<'a>>>,
}

/// A part in the damaged file.
struct Piece<'a> {
    form: [u8; 4],
    chunks: Chunks<'a>,
}

/// The directory of a document.
struct Directory<'a> {
    count: usize,
    /// Places of the parts in the file, if they are all in one file.
    places: Vec<usize>,
    /// Compressed kinds and names.
    rest: &'a [u8],
}

impl<'a> Directory<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        const IN_ONE_FILE: u8 = 0x80;
        let (&[flags, high, low], rest) = data.split_first_chunk()?;
        let count = usize::from(u16::from_be_bytes([high, low]));
        if flags & IN_ONE_FILE == 0 {
            return Some(Self {
                count,
                places: Vec::new(),
                rest,
            });
        }
        let (places, rest) = rest.split_at_checked(count * 4)?;
        let places = places.as_chunks().0.iter();
        Some(Self {
            count,
            places: places
                .map(|&place| u32::from_be_bytes(place) as usize)
                .collect(),
            rest,
        })
    }

    /// Kind and name of every part, or nothing if they cannot be read.
    fn names(&self) -> Vec<(u8, String)> {
        let data = bzz_decode(self.rest).unwrap_or_default();
        // Three bytes with the size of every part, one with its kind.
        let Some((head, text)) = data.split_at_checked(self.count * 4) else {
            return Vec::new();
        };
        let mut texts = text.split(|&byte| byte == 0);
        let mut names = Vec::with_capacity(self.count);
        for &flags in &head[self.count * 3..] {
            let name = String::from_utf8_lossy(texts.next().unwrap_or_default());
            // Two more texts may follow, the name of a file and a title.
            for flag in [0x80, 0x40] {
                if flags & flag != 0 {
                    texts.next();
                }
            }
            names.push((flags & 0x3f, name.into_owned()));
        }
        names
    }
}

/// A part as the directory lists it.
pub struct Entry {
    pub is_page: bool,
    /// Pages can refer to it.
    pub is_shared: bool,
    pub name: String,
    /// Where it is, or nothing if it is a file of its own.
    pub place: Option<u64>,
}

/// Reads the contents of a DIRM chunk, if it is intact.
pub fn list(directory: &[u8]) -> Option<Vec<Entry>> {
    let directory = Directory::read(directory)?;
    let names = directory.names();
    let places = &directory.places;
    let entries = names.into_iter().enumerate().map(|(number, (kind, name))| {
        let place = places.get(number).map(|&place| place as u64);
        Entry {
            is_page: kind == PAGE,
            is_shared: kind == SHARED,
            name,
            place,
        }
    });
    let entries: Vec<_> = entries.collect();
    (!entries.is_empty()).then_some(entries)
}

/// An index of one page, which comes last, and of the parts that it needs.
pub fn index_of_page(shared: &[&str], page: &str) -> Option<Vec<u8>> {
    let mut kinds = vec![SHARED; shared.len()];
    kinds.push(PAGE);
    let names = shared.iter().chain([&page]);
    let names: Vec<_> = names.map(|name| String::from(*name)).collect();
    let (id, data) = (*b"DIRM", &*directory_chunk(&kinds, &names)?);
    Some(chunks::write(b"DJVM", &[IffChunk { id, data }]))
}

pub fn is_page(form: [u8; 4]) -> bool {
    matches!(&form, b"DJVU" | b"BM44" | b"PM44")
}

fn kind_of(form: [u8; 4]) -> Option<u8> {
    match &form {
        b"DJVI" => Some(SHARED),
        b"THUM" => Some(THUMBNAILS),
        _ => is_page(form).then_some(PAGE),
    }
}

impl<'a> Piece<'a> {
    /// Reads a part that starts with `FORM`, a length and a type. One of the
    /// two words may be damaged.
    fn read(data: &'a [u8], kind: u8) -> Option<Self> {
        let form = tag(data, 8)?;
        let known = kind_of(form).is_some();
        if !known && tag(data, 0) != Some(*b"FORM") {
            return None;
        }
        Some(Self {
            form: match (known, kind) {
                (true, _) => form,
                (_, SHARED) => *b"DJVI",
                (_, THUMBNAILS) => *b"THUM",
                _ => *b"DJVU",
            },
            chunks: chunks::read(&data[12..]),
        })
    }

    fn to_part(&self) -> Part {
        Part {
            bytes: chunks::write(&self.form, &self.chunks.list),
            flaw: (!self.chunks.whole).then_some(strings().page_incomplete),
        }
    }

    /// Names of the dictionaries that a page needs.
    fn includes(&self) -> impl Iterator<Item = String> {
        let chunks = self.chunks.list.iter();
        chunks
            .filter(|chunk| chunk.id == *b"INCL")
            .map(|chunk| include_name(chunk.data))
    }
}

/// The name in an INCL chunk. Some writers add a zero or spaces to it.
pub fn include_name(data: &[u8]) -> String {
    let name = String::from_utf8_lossy(data);
    let end = |letter: char| letter == '\0' || letter.is_ascii_whitespace();
    name.trim_end_matches(end).into()
}

/// Places of all parts whose first bytes are intact.
fn find_parts(data: &[u8]) -> Vec<usize> {
    let is_part =
        |bytes: &[u8]| bytes.starts_with(b"FORM") && tag(bytes, 8).and_then(kind_of).is_some();
    let places = data.windows(12).enumerate().skip(BODY);
    places
        .filter(|(_, bytes)| is_part(bytes))
        .map(|(place, _)| place)
        .collect()
}

/// Reads a file that holds one part. `None` if nothing is left of it.
pub fn single(data: &[u8]) -> Option<Part> {
    let data = data.strip_prefix(b"AT&T").unwrap_or(data);
    let piece = Piece::read(data, PAGE)?;
    (!piece.chunks.list.is_empty()).then(|| piece.to_part())
}

/// The index of a document whose parts are in other files, made anew without
/// what is damaged.
pub fn index_of_files(data: &[u8]) -> Option<Vec<u8>> {
    let head = chunks::read(data.get(BODY..)?).list;
    let directory = head.iter().find(|chunk| chunk.id == *b"DIRM")?;
    let read = Directory::read(directory.data)?;
    let with_outline = || with_outline(*directory, &head);
    read.places.is_empty().then(with_outline)
}

/// Makes an index of its directory and the table of contents, if that one can be
/// read. The library would refuse the whole document otherwise.
fn with_outline(directory: IffChunk, head: &[IffChunk]) -> Vec<u8> {
    let works = |outline: &&IffChunk| {
        let empty = directory_chunk(&[], &[]).unwrap_or_default();
        let (id, data) = (*b"DIRM", &*empty);
        let index = chunks::write(b"DJVM", &[IffChunk { id, data }, **outline]);
        let resolver = |component: &ComponentId| {
            let component = component.clone();
            Err(ComponentResolveError::Missing { component })
        };
        DjVuDocument::parse_with_component_resolver(&index, &resolver).is_ok()
    };
    let outline = head.iter().filter(|chunk| chunk.id == *b"NAVM");
    let outline = outline.clone().find(works);
    let chunks: Vec<_> = [Some(directory), outline.copied()]
        .into_iter()
        .flatten()
        .collect();
    chunks::write(b"DJVM", &chunks)
}

/// Finds the parts of a document of many pages in one file.
pub fn many(data: &[u8]) -> Option<Remains<'_>> {
    let head = chunks::read(data.get(BODY..)?).list;
    let directory = head.iter().find(|chunk| chunk.id == *b"DIRM");
    let directory = directory.and_then(|chunk| Directory::read(chunk.data));
    let names = directory.as_ref().map(Directory::names).unwrap_or_default();
    let listed = directory.map(|directory| directory.places);
    let found = find_parts(data);
    // The directory also knows the parts that are cut off or damaged at their
    // start. Without them the pages would get other numbers.
    let places = match listed {
        Some(listed) if listed.len() > found.len() => listed,
        _ => found,
    };
    if places.is_empty() {
        return None;
    }

    let mut seen = HashSet::new();
    let mut order = places.clone();
    order.sort_unstable();
    let mut parts = Vec::with_capacity(places.len());
    let mut kinds = Vec::with_capacity(places.len());
    for (number, &place) in places.iter().enumerate() {
        let kind = names.get(number).map_or(PAGE, |(kind, _)| *kind);
        let next = order.partition_point(|&other| other <= place);
        let end = order
            .get(next)
            .map_or(data.len(), |&end| end.min(data.len()));
        // Every place counts once, otherwise a small file could be made to take
        // any amount of memory.
        let piece = data
            .get(place..end)
            .filter(|_| place >= BODY && seen.insert(place))
            .and_then(|data| Piece::read(data, kind));
        kinds.push(
            piece
                .as_ref()
                .map_or(kind, |piece| kind_of(piece.form).unwrap_or(kind)),
        );
        parts.push(piece);
    }
    let names = names.into_iter().map(|(_, name)| name).collect();
    let names = check_names(names, &kinds, &parts);
    Some(Remains {
        index: with_outline(
            IffChunk {
                id: *b"DIRM",
                data: &directory_chunk(&kinds, &names)?,
            },
            &head,
        ),
        parts,
    })
}

/// Gives every part a name that the pages know. If the names in the directory
/// are damaged, the pages still tell what their dictionaries are called.
fn check_names(names: Vec<String>, kinds: &[u8], parts: &[Option<Piece>]) -> Vec<String> {
    let mut seen = HashSet::new();
    let used = parts.iter().flatten().flat_map(Piece::includes);
    let used: Vec<_> = used.filter(|name| seen.insert(name.clone())).collect();
    let known: HashSet<_> = names.iter().collect();
    if names.len() == kinds.len() && used.iter().all(|name| known.contains(name)) {
        return names;
    }
    let mut names: Vec<_> = (0..kinds.len())
        .map(|part| format!("part {part}"))
        .collect();
    let shared = kinds.iter().zip(&mut names);
    let shared: Vec<_> = shared.filter(|(kind, _)| **kind == SHARED).collect();
    if shared.len() == used.len() {
        // Writers put a dictionary before the first page that needs it.
        for ((_, name), used) in shared.into_iter().zip(used) {
            *name = used;
        }
    }
    names
}

/// Makes the directory of a document whose parts are in other files.
fn directory_chunk(kinds: &[u8], names: &[String]) -> Option<Vec<u8>> {
    const VERSION: u8 = 1;
    let count = u16::try_from(kinds.len()).ok()?;
    // The sizes may be zero.
    let mut list = vec![0; kinds.len() * 3];
    list.extend(kinds);
    for name in names {
        list.extend(name.bytes());
        list.push(0);
    }
    let mut data = vec![VERSION];
    data.extend(count.to_be_bytes());
    data.extend(bzz_encode(&list));
    Some(data)
}

impl Remains<'_> {
    /// Takes a part by its number in the directory. An error says why it is
    /// lost.
    pub fn part(&self, number: usize) -> Result<Part, String> {
        match self.parts.get(number) {
            Some(Some(piece)) => Ok(piece.to_part()),
            _ => Err(strings().page_missing.into()),
        }
    }
}
