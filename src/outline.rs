//! The table of contents of a document.

use djvu_rs::djvu_document::{DjVuBookmark, DjVuDocument};

/// Deeper entries are shown on this level.
const MAX_DEPTH: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    /// Where it leads. `None` for a heading and for a link to another document.
    pub page: Option<usize>,
    /// 0 for the top level.
    pub depth: usize,
}

/// How links call the pages.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Names {
    ids: Vec<String>,
    titles: Vec<String>,
    count: usize,
}

/// All entries, each one followed by those below it.
pub fn read(document: &DjVuDocument, names: &Names) -> Vec<Entry> {
    if document.bookmarks().is_empty() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    add(document.bookmarks(), 0, names, &mut entries);
    entries
}

fn add(bookmarks: &[DjVuBookmark], depth: usize, names: &Names, entries: &mut Vec<Entry>) {
    for bookmark in bookmarks {
        let title = bookmark.title.split_whitespace().collect::<Vec<_>>();
        entries.push(Entry {
            title: title.join(" "),
            page: names.find(&bookmark.url, None),
            depth: depth.min(MAX_DEPTH),
        });
        add(&bookmark.children, depth + 1, names, entries);
    }
}

impl Names {
    pub fn read(document: &DjVuDocument) -> Self {
        let pages = document.component_directory().unwrap_or_default();
        let pages = pages.into_iter().filter(|part| part.kind == 'P');
        let (ids, titles) = pages.map(|part| (part.id, part.title)).unzip();
        Self {
            ids,
            titles,
            count: document.page_count(),
        }
    }

    /// Pages that have only numbers.
    #[cfg(test)]
    pub fn plain(count: usize) -> Self {
        Self {
            count,
            ..Self::default()
        }
    }

    /// The page behind a link such as `#p0012.djvu` or `#12`, in the order of
    /// DjView: the name of the part, its title, the number of the page. A link
    /// on the page `from` can also count from there, as `#+1` does.
    pub fn find(&self, link: &str, from: Option<usize>) -> Option<usize> {
        let name = link.strip_prefix('#')?.trim();
        let named = |names: &[String]| names.iter().position(|own| own == name);
        let number = || {
            if let (Some(from), true) = (from, name.starts_with(['+', '-'])) {
                return from.checked_add_signed(name.parse().ok()?);
            }
            let digits = name.strip_prefix("page").unwrap_or(name);
            let digits = digits.trim_start_matches(['=', '_']);
            digits.parse::<usize>().ok()?.checked_sub(1)
        };
        named(&self.ids)
            .or_else(|| named(&self.titles))
            .or_else(number)
            .filter(|&page| page < self.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pages_by_name_title_and_number() {
        let own = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let names = Names {
            ids: own(&["cover.djvu", "p1.djvu", "p2.djvu"]),
            titles: own(&["cover.djvu", "1", "2"]),
            count: 3,
        };
        for (link, page) in [
            ("#p2.djvu", Some(2)),
            // The printed number goes before the place in the document.
            ("#1", Some(1)),
            ("#3", Some(2)),
            ("#page=1", Some(0)),
            ("#page_3", Some(2)),
            ("#0", None),
            ("#4", None),
            ("#", None),
            ("", None),
            ("other.djvu", None),
            ("https://example.com/#1", None),
        ] {
            assert_eq!(names.find(link, None), page, "{link}");
        }
    }
}
