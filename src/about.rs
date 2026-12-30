//! What the window about the program says.

use crate::info::Section;
use crate::lang::{self, strings};

const LICENCE: &str = include_str!("../LICENSE");
/// Made by cargo-about, see `about.hbs`.
const LIBRARIES: &str = include_str!("../THIRD-PARTY-LICENSES.txt");
/// The library that reads the documents. It comes first.
const MAIN_LIBRARY: &str = "djvu-rs";
const SOURCES: &str = env!("CARGO_PKG_REPOSITORY");

pub fn read() -> Vec<Section> {
    let text = strings();
    let mut licence = paragraphs(LICENCE).into_iter();
    let name = licence.next().unwrap_or_default();
    let owner = licence.next().unwrap_or_default();
    let own = |name: &str, value: &str| (name.to_string(), value.to_string());

    let (main, others): (Vec<_>, Vec<_>) = libraries()
        .into_iter()
        .partition(|library| library.name == MAIN_LIBRARY);
    let mut rows: Vec<_> = main
        .iter()
        .map(|library| {
            (
                library.title(),
                format!("{}, {}", library.licence, library.home),
            )
        })
        .collect();
    // The rest is shorter in groups.
    for library in &others {
        match rows
            .iter_mut()
            .skip(main.len())
            .find(|row| row.0 == library.licence)
        {
            Some(row) => row.1 += &format!(", {}", library.title()),
            None => rows.push((library.licence.into(), library.title())),
        }
    }
    rows.push(own("", text.other_licences));

    vec![
        Section {
            title: concat!("TC Ramzes Djvu Viewer ", env!("CARGO_PKG_VERSION")).into(),
            rows: vec![
                own(text.description, text.purpose),
                own(text.author, text.creator),
                own(text.home_page, &home_page(lang::present().code)),
                own("GitHub", SOURCES),
                own(text.licence, &format!("{name}. {owner}")),
            ],
        },
        Section {
            title: text.libraries.into(),
            rows,
        },
        Section {
            title: name,
            rows: licence.map(|text| own("", &text)).collect(),
        },
    ]
}

/// The page about the plugin. It has the same languages, the Russian one without
/// its code in the address.
fn home_page(code: &str) -> String {
    let language = match code {
        "ru" => String::new(),
        code => format!("{code}/"),
    };
    format!("https://ramzes.blog/{language}tc-ramzes-djvu-viewer/")
}

/// The paragraphs of a text whose lines are broken somewhere.
fn paragraphs(text: &str) -> Vec<String> {
    let mut all = vec![String::new()];
    for line in text.lines().map(str::trim) {
        let last = all.last_mut().expect("never empty");
        match (line, last.is_empty()) {
            ("", true) => {}
            ("", false) => all.push(String::new()),
            (line, true) => last.push_str(line),
            (line, false) => *last += &format!(" {line}"),
        }
    }
    all.retain(|text| !text.is_empty());
    all
}

#[derive(Debug, PartialEq)]
struct Library {
    name: &'static str,
    version: &'static str,
    licence: &'static str,
    home: &'static str,
}

impl Library {
    /// The version stays on the line of the name.
    fn title(&self) -> String {
        format!("{}\u{a0}{}", self.name, self.version)
    }
}

/// The libraries in the plugin, in the order of their names.
fn libraries() -> Vec<Library> {
    let mut all = Vec::new();
    let mut licence = "";
    let (mut lines, mut in_list) = (LIBRARIES.lines(), false);
    while let Some(line) = lines.next() {
        if line.starts_with("-----") {
            licence = lines.next().unwrap_or_default();
        } else if line == "Used by:" {
            in_list = true;
        } else if let (true, Some(library)) = (in_list, line.strip_prefix("  ")) {
            let (title, home) = library.split_once(" - ").unwrap_or((library, ""));
            if let Some((name, version)) = title.split_once(' ') {
                all.push(Library {
                    name,
                    version,
                    licence,
                    home,
                });
            }
        } else {
            in_list = false;
        }
    }
    all.sort_by_key(|library| (library.name, library.version, library.licence));
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_is_in_the_same_language() {
        assert_eq!(
            home_page("ru"),
            "https://ramzes.blog/tc-ramzes-djvu-viewer/"
        );
        assert_eq!(
            home_page("en"),
            "https://ramzes.blog/en/tc-ramzes-djvu-viewer/"
        );
        assert_eq!(
            home_page("zh"),
            "https://ramzes.blog/zh/tc-ramzes-djvu-viewer/"
        );
        assert!(SOURCES.starts_with("https://github.com/"));
    }

    #[test]
    fn libraries_of_the_lock_file_are_named() {
        let libraries = libraries();
        let main: Vec<_> = libraries
            .iter()
            .filter(|library| library.name == MAIN_LIBRARY)
            .collect();
        assert_eq!(main.len(), 1);
        assert_eq!(main[0].licence, "MIT License");
        assert_eq!(main[0].home, "https://github.com/matyushkin/djvu-rs");
        // Somebody may have forgotten to run cargo-about.
        let lock = include_str!("../Cargo.lock").replace("\r\n", "\n");
        for Library { name, version, .. } in &libraries {
            let entry = format!("name = \"{name}\"\nversion = \"{version}\"\n");
            assert!(lock.contains(&entry), "{name} {version} is another version");
        }
        assert!(libraries.len() > 20, "{}", libraries.len());
    }

    #[test]
    fn broken_lines_are_joined() {
        let text = "One\r\ntwo\r\n\r\n\r\nthree\n  four\n";
        assert_eq!(paragraphs(text), ["One two", "three four"]);
        let licence = paragraphs(LICENCE);
        assert_eq!(licence[0], "MIT License");
        assert!(licence[1].contains("Roman Piminov"));
        assert_eq!(licence.len(), 5);
    }

    #[test]
    fn every_section_has_a_title_and_text() {
        for section in read() {
            assert!(!section.title.is_empty() && !section.rows.is_empty());
            assert!(section.rows.iter().all(|(_, value)| !value.is_empty()));
        }
    }
}
