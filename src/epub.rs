//! Reads the chapters of one EPUB, or the pages of a zip of web pages: their text, sections, links
//! and code.
//!
//! A chapter is a file of XHTML, or of HTML in a zip of web pages, such as the documentation that
//! SQLite offers for download. Its text is kept without the markup, and [`Places`] knows where each
//! part of that text stands in the file.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

use quick_xml::events::{BytesStart, Event};
use quick_xml::{escape, Reader};
use zip::result::ZipError;
use zip::ZipArchive;

use crate::markdown::{self, Code, Heading, Page};
use crate::pdf::NO_TEXT;
use crate::text::At;

const DAMAGED: &str = "damaged EPUB";
const NOT_EPUB: &str = "not an EPUB or a zip of web pages";
const LOCKED: &str = "locked with a password";
/// The most bytes one file in a book may hold. A small archive can claim to hold far more.
const LARGEST: u64 = 64 << 20;
/// Ways to scramble the fonts of a book. They leave its text open.
const FONTS: [&str; 2] = [
    "http://www.idpf.org/2008/embedding",
    "http://ns.adobe.com/pdf/enc#RC",
];

/// One chapter, in the order of the book.
#[derive(Debug, Default)]
pub struct Chapter {
    /// Its path in the book, such as `EPUB/ch02.xhtml`.
    pub path: String,
    /// Its text without markup. Every place in `page` counts in this.
    pub text: String,
    pub places: Places,
    pub page: Page,
    /// Each part that could not be read, with its place in the file when it has one, and why.
    pub gaps: Vec<(Option<At>, &'static str)>,
}

/// Where the text of a chapter stands in its file.
#[derive(Debug, Default)]
pub struct Places {
    /// How many bytes the file has.
    pub size: usize,
    runs: Vec<Run>,
}

/// Some text, and the bytes of the file that hold it.
#[derive(Debug)]
struct Run {
    text: At,
    file: At,
}

impl Run {
    /// True when the file holds the text as it is, and not as something like `&amp;`.
    fn plain(&self) -> bool {
        self.text[1] - self.text[0] == self.file[1] - self.file[0]
    }
}

impl Places {
    /// The place in the file of a place in the text, without the spaces around it. Nothing when it
    /// holds no text.
    #[must_use]
    pub fn in_file(&self, at: At) -> Option<At> {
        let first = self.runs.partition_point(|r| r.text[1] <= at[0]);
        let after = self.runs.partition_point(|r| r.text[0] < at[1]);
        let (first, last) = (
            self.runs.get(first)?,
            self.runs[..after].get(first..)?.last()?,
        );
        let start = if first.plain() {
            first.file[0] + at[0].saturating_sub(first.text[0])
        } else {
            first.file[0]
        };
        let end = if last.plain() {
            last.file[1] - last.text[1].saturating_sub(at[1])
        } else {
            last.file[1]
        };
        Some([start, end])
    }

    fn add(&mut self, text: At, file: At) {
        let joins = |last: &Run| last.text[1] == text[0] && last.file[1] == file[0];
        let plain = text[1] - text[0] == file[1] - file[0];
        match self.runs.last_mut() {
            Some(last) if plain && last.plain() && joins(last) => {
                last.text[1] = text[1];
                last.file[1] = file[1];
            }
            _ => self.runs.push(Run { text, file }),
        }
    }
}

/// True when the bytes are an archive, as every EPUB is.
#[must_use]
pub fn is_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Checks that a file is an EPUB that may be read, without reading its chapters.
///
/// # Errors
/// Says why it may not.
pub fn check(bytes: &[u8]) -> Result<(), &'static str> {
    Book::open(bytes).map(drop)
}

/// Reads every chapter.
///
/// # Errors
/// When the file is not an EPUB or is locked. A chapter that cannot be read is not an error, and says
/// so itself.
pub fn read(bytes: &[u8]) -> Result<Vec<Chapter>, &'static str> {
    let mut book = Book::open(bytes)?;
    let chapters = std::mem::take(&mut book.chapters);
    Ok(chapters
        .into_iter()
        .map(|(path, picture)| {
            let gap = |size, at, why| Chapter {
                places: Places {
                    size,
                    runs: Vec::new(),
                },
                gaps: vec![(at, why)],
                ..Chapter::default()
            };
            let mut chapter = match book.file(&path) {
                Ok(Some(bytes)) if picture => gap(bytes.len(), None, NO_TEXT),
                Ok(Some(bytes)) => match std::str::from_utf8(&bytes) {
                    Ok(text) => chapter(text),
                    Err(_) => gap(bytes.len(), Some([0, bytes.len()]), "not text"),
                },
                Ok(None) => gap(0, None, "missing chapter"),
                Err(_) => gap(0, None, "damaged chapter"),
            };
            chapter.path = path;
            chapter
        })
        .collect())
}

struct Book<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    /// The path of each chapter, and if it is only a picture.
    chapters: Vec<(String, bool)>,
}

impl<'a> Book<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if !is_archive(bytes) {
            return Err(NOT_EPUB);
        }
        let mut book = Book {
            archive: ZipArchive::new(Cursor::new(bytes)).map_err(|_| DAMAGED)?,
            chapters: Vec::new(),
        };
        if let Some(list) = book.xml("META-INF/encryption.xml")? {
            // Anything that is not known to concern only fonts may lock the text.
            if elements(&list)?.iter().any(|e| {
                e.name == "EncryptionMethod"
                    && !e.value("Algorithm").is_some_and(|a| FONTS.contains(&a))
            }) {
                return Err("locked against copying");
            }
        }
        let Some(container) = book.xml("META-INF/container.xml")? else {
            book.chapters = pages(&book.archive);
            return if book.chapters.is_empty() {
                Err(NOT_EPUB)
            } else {
                Ok(book)
            };
        };
        let container = elements(&container)?;
        let package = container
            .iter()
            .filter(|e| e.name == "rootfile")
            .find_map(|e| e.value("full-path"))
            .ok_or(DAMAGED)?;
        let content = book.xml(package)?.ok_or(DAMAGED)?;
        book.chapters = chapters(package, &elements(&content)?);
        if book.chapters.is_empty() {
            return Err(DAMAGED);
        }
        Ok(book)
    }

    /// The bytes of a file in the book, or nothing when there is no such file.
    fn file(&mut self, path: &str) -> Result<Option<Vec<u8>>, &'static str> {
        let file = match self.archive.by_name(path) {
            Ok(file) => file,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(ZipError::UnsupportedArchive(why)) if why == ZipError::PASSWORD_REQUIRED => {
                return Err(LOCKED)
            }
            Err(_) => return Err(DAMAGED),
        };
        let mut bytes = Vec::new();
        file.take(LARGEST + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| DAMAGED)?;
        if bytes.len() as u64 > LARGEST {
            return Err(DAMAGED);
        }
        Ok(Some(bytes))
    }

    fn xml(&mut self, path: &str) -> Result<Option<String>, &'static str> {
        let bytes = self.file(path)?;
        bytes
            .map(|b| String::from_utf8(b).map_err(|_| DAMAGED))
            .transpose()
    }
}

/// The start of an element, without what it holds.
struct Element {
    name: String,
    values: Vec<(String, String)>,
}

impl Element {
    fn new(start: &BytesStart) -> Self {
        let local = |name: &str| name.rsplit(':').next().unwrap_or_default().to_owned();
        Element {
            name: local(start.name().0),
            values: start
                .html_attributes()
                .flatten()
                .map(|a| (local(a.key.0), plain(&a.value)))
                .collect(),
        }
    }

    fn value(&self, name: &str) -> Option<&str> {
        let found = self.values.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }
}

/// Every element of a file that describes the book.
fn elements(xml: &str) -> Result<Vec<Element>, &'static str> {
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let mut found = Vec::new();
    loop {
        match reader.read_event().map_err(|_| DAMAGED)? {
            Event::Start(start) | Event::Empty(start) => found.push(Element::new(&start)),
            Event::Eof => return Ok(found),
            _ => {}
        }
    }
}

/// The chapters that the description of a book lists, in reading order.
fn chapters(package: &str, content: &[Element]) -> Vec<(String, bool)> {
    let files: HashMap<&str, &Element> = content
        .iter()
        .filter(|e| e.name == "item")
        .filter_map(|e| Some((e.value("id")?, e)))
        .collect();
    let folder = package.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut seen = HashSet::new();
    content
        .iter()
        .filter(|e| e.name == "itemref")
        .filter_map(|e| {
            let file = files.get(e.value("idref")?)?;
            let path = markdown::join(folder, &decode(file.value("href")?));
            let kind = file.value("media-type").unwrap_or_default();
            seen.insert(path.clone())
                .then(|| (path, kind.starts_with("image/")))
        })
        .collect()
}

/// The web pages of an archive that is not an EPUB, each `index.html` before the other pages of
/// its folder, and the rest in the order of their paths.
fn pages(archive: &ZipArchive<Cursor<&[u8]>>) -> Vec<(String, bool)> {
    let mut found: Vec<String> = (0..archive.len())
        .filter_map(|index| {
            archive
                .name_for_index(index)?
                .ok()
                .map(std::borrow::Cow::into_owned)
        })
        .filter(|name| !name.ends_with('/'))
        .filter(|name| {
            let name = name.to_ascii_lowercase();
            name.ends_with(".html") || name.ends_with(".htm") || name.ends_with(".xhtml")
        })
        .collect();
    found.sort_by_key(|name| {
        let (folder, file) = name.rsplit_once('/').unwrap_or(("", name));
        let index = !file.eq_ignore_ascii_case("index.html");
        (folder.to_owned(), index, file.to_owned())
    });
    found.into_iter().map(|name| (name, false)).collect()
}

/// A value with `&amp;` and the like written out.
fn plain(value: &str) -> String {
    escape::unescape_with(value, escape::resolve_html5_entity)
        .map_or_else(|_| value.to_owned(), std::borrow::Cow::into_owned)
}

/// An address with `%20` and the like written out.
fn decode(address: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = address.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        let code = after
            .get(..2)
            .filter(|c| *first == b'%' && c.iter().all(u8::is_ascii_hexdigit))
            .and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(bytes).unwrap_or_else(|_| address.to_owned())
}

/// What stands between two pieces of text. The larger one wins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Break {
    #[default]
    None,
    Space,
    Line,
    /// An empty line, which ends a passage.
    Passage,
}

/// What an element puts before and after its text.
fn breaks(name: &str) -> Break {
    match name {
        "a" | "abbr" | "b" | "bdi" | "bdo" | "big" | "cite" | "code" | "data" | "del" | "dfn"
        | "em" | "font" | "i" | "img" | "ins" | "kbd" | "mark" | "q" | "ruby" | "s" | "samp"
        | "small" | "span" | "strike" | "strong" | "sub" | "time" | "tt" | "u" | "var" | "wbr" => {
            Break::None
        }
        // The number of a note stands above the line, and is no part of the word before it.
        "sup" | "td" | "th" | "rt" | "rp" => Break::Space,
        "br" | "li" | "dt" | "dd" | "tr" => Break::Line,
        _ => Break::Passage,
    }
}

/// Parts of a chapter that a reader does not see.
fn hidden(name: &str) -> bool {
    matches!(name, "head" | "script" | "style" | "template")
}

fn level(name: &str) -> Option<usize> {
    match name.as_bytes() {
        [b'h', n @ b'1'..=b'6'] => Some(usize::from(n - b'0')),
        _ => None,
    }
}

/// An element that has started and not ended.
struct Open {
    element: Element,
    /// Where it starts in the text.
    start: usize,
    /// The words of the pictures in it.
    pictures: String,
}

#[derive(Default)]
struct Writer {
    text: String,
    places: Places,
    next: Break,
    open: Vec<Open>,
    headings: Vec<Heading>,
    anchors: HashMap<String, usize>,
    page: Page,
    draws: bool,
}

/// Reads one file of XHTML.
#[must_use]
pub fn chapter(file: &str) -> Chapter {
    let body = file.trim_start_matches('\u{feff}');
    let skipped = file.len() - body.len();
    let body = &without_scripts(body);
    let mut reader = Reader::from_str(body);
    let config = reader.config_mut();
    config.expand_empty_elements = true;
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;
    let mut writer = Writer::default();
    let mut gaps = Vec::new();
    let place = |reader: &Reader<&[u8]>| usize::try_from(reader.buffer_position()).unwrap_or(0);
    loop {
        let start = place(&reader);
        let event = reader.read_event();
        let end = place(&reader);
        let words = |from: usize, to: usize| (&body[from..to], skipped + from);
        match event {
            Ok(Event::Start(element)) => writer.start(Element::new(&element)),
            Ok(Event::End(element)) => writer.end(element.local_name().as_ref()),
            Ok(Event::Text(_)) => writer.words(words(start, end)),
            Ok(Event::CData(_)) => {
                writer.words(words(start + "<![CDATA[".len(), end - "]]>".len()));
            }
            Ok(Event::GeneralRef(name)) => {
                let known = match name.resolve_char_ref() {
                    Ok(Some(c)) => Some(c.to_string()),
                    _ => escape::resolve_html5_entity(&name).map(str::to_owned),
                };
                match known {
                    Some(text) => writer.sign(&text, [skipped + start, skipped + end]),
                    None => writer.words(words(start, end)),
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => {
                // The rest is not known to be text, so it is left out.
                let start = skipped + start.min(body.len().saturating_sub(1));
                gaps.push((Some([start, file.len()]), "syntax"));
                break;
            }
        }
    }
    while !writer.open.is_empty() {
        writer.close();
    }
    if writer.text.is_empty() && writer.draws {
        gaps.push((None, NO_TEXT));
    }
    writer.places.size = file.len();
    markdown::sections(&writer.text, &writer.headings, &mut writer.page);
    // A link in a book uses the names that the file gives, and not the words of a heading.
    writer.page.anchors = writer.anchors;
    Chapter {
        path: String::new(),
        text: writer.text,
        places: writer.places,
        page: writer.page,
        gaps,
    }
}

/// The file with what its scripts and styles hold made into spaces, so that a `<` in them is not
/// taken for markup. Every other byte stays where it was.
fn without_scripts(file: &str) -> String {
    let mut bytes = file.as_bytes().to_vec();
    let lower = file.to_ascii_lowercase();
    let mut from = 0;
    while let Some((name, start)) = ["<script", "<style"]
        .iter()
        .filter_map(|name| Some((*name, from + lower[from..].find(name)?)))
        .min_by_key(|(_, start)| *start)
    {
        let Some(open) = lower[start..].find('>').map(|end| start + end + 1) else {
            break;
        };
        let close = format!("</{}", &name[1..]);
        let end = lower[open..]
            .find(&close)
            .map_or(lower.len(), |end| open + end);
        for byte in &mut bytes[open..end] {
            // A byte in the middle of a letter is left alone, so that the text stays UTF-8.
            if byte.is_ascii() && !byte.is_ascii_whitespace() {
                *byte = b' ';
            }
        }
        from = end;
    }
    String::from_utf8(bytes).unwrap_or_else(|_| file.to_owned())
}

impl Writer {
    fn inside(&self, test: impl Fn(&str) -> bool) -> bool {
        self.open.iter().any(|o| test(&o.element.name))
    }

    fn start(&mut self, element: Element) {
        let name = element.name.as_str();
        if !hidden(name) && !self.inside(hidden) {
            self.pause(breaks(name));
            let start = self.text.len();
            let own = (name == "a").then(|| element.value("name")).flatten();
            for anchor in element.value("id").into_iter().chain(own) {
                self.anchors.entry(anchor.to_owned()).or_insert(start);
            }
            if matches!(name, "img" | "image" | "svg" | "object") {
                self.draws = true;
                if let (Some(words), Some(heading)) = (
                    element.value("alt"),
                    self.open
                        .iter_mut()
                        .find(|o| level(&o.element.name).is_some()),
                ) {
                    heading.pictures.push_str(words);
                    heading.pictures.push(' ');
                }
            }
        }
        self.open.push(Open {
            element,
            start: self.text.len(),
            pictures: String::new(),
        });
    }

    /// Ends an element, and those in it that were never ended.
    fn end(&mut self, name: &str) {
        if let Some(from) = self.open.iter().rposition(|o| o.element.name == name) {
            while self.open.len() > from {
                self.close();
            }
        }
    }

    fn close(&mut self) {
        let Some(open) = self.open.pop() else {
            return;
        };
        let element = &open.element;
        if hidden(&element.name) || self.inside(hidden) {
            return;
        }
        let at = [open.start, self.text.len()];
        let text = &self.text[at[0]..];
        let empty = text.trim().is_empty();
        if let Some(level) = level(&element.name) {
            let words = if empty { &open.pictures } else { text };
            let words: Vec<&str> = words.split_whitespace().collect();
            if !words.is_empty() && !self.inside(level_of) {
                self.headings.push(Heading {
                    level,
                    start: at[0],
                    text: words.join(" "),
                    anchor: None,
                });
            }
        }
        match element.name.as_str() {
            "a" => {
                if let Some(address) = element.value("href") {
                    self.page.links.push((decode(address), at));
                }
            }
            "pre" if !empty => {
                if php(&open.element) {
                    self.page.code.push((Code::Php, at));
                }
            }
            "code" | "tt" => {
                if let Some(block) = self.open.iter_mut().find(|o| o.element.name == "pre") {
                    // The language of a block is often written on the code in it.
                    block.element.values.extend(open.element.values);
                } else if !empty {
                    self.page.code.push((Code::Inline, at));
                }
            }
            _ => {}
        }
        self.pause(breaks(&open.element.name));
    }

    fn pause(&mut self, next: Break) {
        // In a block of code, each part of it is a line.
        let next = if next == Break::Passage && self.inside(|name| name == "pre") {
            Break::Line
        } else {
            next
        };
        self.next = self.next.max(next);
    }

    /// Adds text that the file holds as it is. Spaces count as they are only in a block of code.
    fn words(&mut self, (words, start): (&str, usize)) {
        if self.inside(hidden) {
            return;
        }
        let block = self.inside(|name| name == "pre");
        for (i, c) in words.char_indices() {
            self.letter(c, [start + i, start + i + c.len_utf8()], block);
        }
    }

    /// Adds text that the file writes as something else, such as `&amp;`.
    fn sign(&mut self, text: &str, file: At) {
        if self.inside(hidden) {
            return;
        }
        let block = self.inside(|name| name == "pre");
        for c in text.chars() {
            self.letter(c, file, block);
        }
    }

    fn letter(&mut self, c: char, file: At, block: bool) {
        // Marks that only say where a long word may be broken.
        if matches!(c, '\u{ad}' | '\u{200b}' | '\u{2060}' | '\u{feff}') {
            return;
        }
        if c.is_whitespace() && !block {
            self.next = self.next.max(Break::Space);
            return;
        }
        let next = std::mem::take(&mut self.next);
        if !self.text.is_empty() {
            self.text.push_str(match next {
                Break::None => "",
                Break::Space => " ",
                Break::Line => "\n",
                Break::Passage => "\n\n",
            });
        }
        let start = self.text.len();
        self.text.push(c);
        if !c.is_whitespace() {
            self.places.add([start, self.text.len()], file);
        }
    }
}

fn level_of(name: &str) -> bool {
    level(name).is_some()
}

/// True when a block of code is PHP, or does not name its language.
fn php(block: &Element) -> bool {
    let mut languages = block.values.iter().flat_map(|(key, value)| {
        let named = matches!(
            key.as_str(),
            "data-lang" | "data-language" | "data-code-language"
        );
        value.split_whitespace().filter_map(move |word| {
            if named {
                Some(word)
            } else if key == "class" {
                word.strip_prefix("language-")
                    .or_else(|| word.strip_prefix("lang-"))
            } else {
                None
            }
        })
    });
    languages.next().is_none_or(|first| {
        let first = first.to_lowercase();
        matches!(first.as_str(), "php" | "blade")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(chapter: &Chapter) -> Vec<&str> {
        chapter.page.links.iter().map(|l| l.0.as_str()).collect()
    }

    #[test]
    fn text_is_read_without_markup_and_found_in_the_file() {
        let file = "\u{feff}<html><head><title>No</title></head><body><!-- no --><p>Call\n  <b>W</b>ork&#8203;er\
                    &#58;:run &amp; go<sup>1</sup>.</p><pre>a\n\n  b<br/>c</pre><ul><li>x</li><li>caf&eacute;s</li></ul>\
                    <script>no()</script></body></html>";
        let found = chapter(file);
        assert_eq!(
            found.text,
            "Call Worker::run & go 1 .\n\na\n\n  b\nc\n\nx\ncafés"
        );
        assert_eq!(found.gaps, []);
        let place = |words: &str| {
            let start = found.text.find(words).unwrap();
            let at = found.places.in_file([start, start + words.len()]).unwrap();
            &file[at[0]..at[1]]
        };
        assert_eq!(place("Worker"), "W</b>ork&#8203;er");
        assert_eq!(place("::run"), "&#58;:run");
        assert_eq!(place("fés"), "f&eacute;s");
        assert_eq!(place(" go "), "go");
        assert_eq!(place("rk"), "rk");
        assert_eq!(found.places.in_file([4, 5]), None);
    }

    #[test]
    fn sections_links_and_code_are_found() {
        let found = chapter(
            "<body><h1 id=\"top\"><a id=\"p1\"></a>1. Queues<br/>at work</h1><p>See <a href=\"b%20c.xhtml#x\">b</a>.</p>\
             <h2><img src=\"a.png\" alt=\"Retry\"/></h2><div id=\"here\"/><p><code>dispatch</code></p>\
             <h2/><h3>More</h3><pre><code class=\"language-php\">x</code></pre>\
             <pre class=\"language-ruby\">y</pre><pre>z</pre></body>",
        );
        let sections: Vec<(&str, Option<usize>)> = found
            .page
            .sections
            .iter()
            .map(|s| (s.name.as_str(), s.parent))
            .collect();
        assert_eq!(
            sections,
            [
                ("1-queues-at-work", None),
                ("retry", Some(0)),
                ("more", Some(1))
            ]
        );
        assert_eq!(links(&found), ["b c.xhtml#x"]);
        assert_eq!(found.page.anchors["top"], 0);
        assert_eq!(found.page.anchors["here"], found.page.sections[1].at[0]);
        let code: Vec<(Code, &str)> = found
            .page
            .code
            .iter()
            .map(|(kind, at)| (*kind, found.text[at[0]..at[1]].trim()))
            .collect();
        assert_eq!(
            code,
            [
                (Code::Inline, "dispatch"),
                (Code::Php, "x"),
                (Code::Php, "z")
            ]
        );
    }

    #[test]
    fn a_damaged_chapter_keeps_what_comes_before() {
        let file = "<body><p>Good</i> text & more</p><p <!-- ";
        let found = chapter(file);
        assert_eq!(found.text, "Good text & more");
        assert_eq!(found.gaps, [(Some([33, file.len()]), "syntax")]);
    }
}
