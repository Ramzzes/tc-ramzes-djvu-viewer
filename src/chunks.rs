//! The chunk structure of DjVu files, read as far as it can be recognised.
//!
//! djvu-rs refuses a file as a whole if one length in it is wrong. Here a wrong
//! length costs one chunk.

use djvu_rs::iff::{Chunk, DjvuFile, IffChunk, emit};

/// Chunks that a reader of pages cares about, and the containers.
const KNOWN: [&[u8; 4]; 21] = [
    b"FORM", b"DIRM", b"NAVM", b"INFO", b"INCL", b"CIDa", b"Djbz", b"Sjbz", b"Smmr", b"FGbz",
    b"FG44", b"FGjp", b"BG44", b"BGjp", b"BM44", b"PM44", b"TXTa", b"TXTz", b"ANTa", b"ANTz",
    b"TH44",
];

const HEADER: usize = 8;

/// Chunks of one container.
pub struct Chunks<'a> {
    pub list: Vec<IffChunk<'a>>,
    /// Nothing had to be cut or left out.
    pub whole: bool,
}

/// The four bytes at `position`, if they are there.
pub fn tag(data: &[u8], position: usize) -> Option<[u8; 4]> {
    data.get(position..)?.first_chunk().copied()
}

fn number(data: &[u8], position: usize) -> Option<usize> {
    tag(data, position).map(|bytes| u32::from_be_bytes(bytes) as usize)
}

fn is_known(data: &[u8], position: usize) -> bool {
    tag(data, position).is_some_and(|id| KNOWN.contains(&&id))
}

/// Whether a chunk can start here. There are more kinds than the known ones.
fn is_likely(data: &[u8], position: usize) -> bool {
    tag(data, position).is_some_and(|id| id.iter().all(u8::is_ascii_alphanumeric))
}

/// Reads the chunks that follow the type of a container.
pub fn read(body: &[u8]) -> Chunks<'_> {
    let mut chunks = Chunks {
        list: Vec::new(),
        whole: true,
    };
    let mut position = 0;
    while let (Some(id), Some(length)) = (tag(body, position), number(body, position + 4)) {
        let start = position + HEADER;
        let end = start.checked_add(length).filter(|end| *end <= body.len());
        // Chunks start at even places. A few bytes at the end mean nothing.
        let next = end.map(|end| end + length % 2);
        let fits = next.is_some_and(|next| next + HEADER > body.len() || is_likely(body, next));
        if let (Some(end), Some(next), true) = (end, next, fits && is_likely(body, position)) {
            let data = &body[start..end];
            chunks.list.push(IffChunk { id, data });
            position = next;
            continue;
        }
        // The name or the length is wrong: go on with the next chunk that is
        // beyond doubt, and take what is before it.
        chunks.whole = false;
        let end = (start..body.len())
            .find(|&place| is_known(body, place) && ends_inside(body, place))
            .unwrap_or(body.len());
        if is_known(body, position) {
            let data = &body[start..end];
            chunks.list.push(IffChunk { id, data });
        }
        position = end;
    }
    chunks
}

fn ends_inside(data: &[u8], position: usize) -> bool {
    let end = number(data, position + 4).and_then(|length| length.checked_add(position + HEADER));
    end.is_some_and(|end| end <= data.len())
}

/// Makes a file with one container.
pub fn write(kind: &[u8; 4], chunks: &[IffChunk]) -> Vec<u8> {
    let children = chunks.iter().map(|chunk| Chunk::Leaf {
        id: chunk.id,
        data: chunk.data.to_vec(),
    });
    emit(&DjvuFile {
        root: Chunk::Form {
            secondary_id: *kind,
            // `emit` counts itself and only looks whether this is odd.
            length: 0,
            children: children.collect(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// INFO of 10 bytes, Sjbz of 5 and BG44 of 4, without the header of the
    /// file and the type.
    fn body() -> Vec<u8> {
        let chunk = |id: &[u8; 4], data| IffChunk { id: *id, data };
        let file = write(
            b"DJVU",
            &[
                chunk(b"INFO", &[1; 10]),
                chunk(b"Sjbz", &[2; 5]),
                chunk(b"BG44", &[3; 4]),
            ],
        );
        assert_eq!(tag(&file, 0), Some(*b"AT&T"));
        assert_eq!(tag(&file, 12), Some(*b"DJVU"));
        file[16..].to_vec()
    }

    /// Names and lengths of the chunks.
    fn found(body: &[u8]) -> Vec<(String, usize)> {
        let name = |chunk: &IffChunk| String::from_utf8_lossy(&chunk.id).into_owned();
        let chunks = read(body).list;
        let found = chunks.iter().map(|chunk| (name(chunk), chunk.data.len()));
        found.collect()
    }

    fn named(expected: &[(&str, usize)]) -> Vec<(String, usize)> {
        let expected = expected.iter();
        expected.map(|&(name, len)| (name.into(), len)).collect()
    }

    #[test]
    fn reads_an_intact_page() {
        let body = body();
        assert!(read(&body).whole);
        let all = named(&[("INFO", 10), ("Sjbz", 5), ("BG44", 4)]);
        assert_eq!(found(&body), all);
        // Unknown names are fine as long as the structure is.
        let mut other = body.clone();
        other[18..22].copy_from_slice(b"Zzzz");
        assert!(read(&other).whole);
        assert!(read(&[]).whole);
    }

    #[test]
    fn a_wrong_length_costs_one_chunk() {
        for length in [[0, 0, 0, 1], [0, 0, 0, 200], [255; 4]] {
            let mut body = body();
            body[22..26].copy_from_slice(&length);
            assert!(!read(&body).whole);
            // With the pad byte.
            let all = named(&[("INFO", 10), ("Sjbz", 6), ("BG44", 4)]);
            assert_eq!(found(&body), all, "{length:?}");
        }
    }

    #[test]
    fn a_wrong_name_costs_one_chunk() {
        let mut body = body();
        body[18..22].fill(0);
        assert!(!read(&body).whole);
        assert_eq!(found(&body), named(&[("INFO", 24), ("BG44", 4)]));
    }

    #[test]
    fn a_cut_page_keeps_what_is_left() {
        let body = body();
        let cut = &body[..body.len() - 3];
        assert!(!read(cut).whole);
        let left = named(&[("INFO", 10), ("Sjbz", 5), ("BG44", 1)]);
        assert_eq!(found(cut), left);
        for length in 0..body.len() {
            read(&body[..length]);
        }
    }
}
