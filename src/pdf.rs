//! Reads the pages and the outline of one PDF.
//!
//! The same file gives the same text only with the same reader, so `Cargo.toml` names its exact
//! version. Changing it changes the places in a graph.

use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};

use pdf_oxide::outline::{Destination, OutlineItem};
use pdf_oxide::PdfDocument;

use crate::markdown::{self, slug, Call, Short};
use crate::text::{self, At};

/// Why a page of pictures, or a whole scan, has nothing to read.
pub const NO_TEXT: &str = "no readable text";

#[derive(Debug, Default)]
pub struct Pdf {
    pub pages: Vec<Page>,
    pub sections: Vec<Section>,
    /// True when the outline has entries that lead to no page.
    pub lost: bool,
}

#[derive(Debug, Default)]
pub struct Page {
    pub text: String,
    /// Why the page could not be read, when it could not.
    pub gap: Option<&'static str>,
}

/// One entry of the outline.
#[derive(Debug, PartialEq, Eq)]
pub struct Section {
    /// Its heading after those above it, such as `git-basics/tagging`.
    pub name: String,
    /// The page it starts on, counted from 0.
    pub page: usize,
    /// The words of the heading in the text of that page, when they are there.
    pub at: Option<At>,
}

/// True when the bytes say that they are a PDF.
#[must_use]
pub fn is_pdf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}

/// Checks that a file is a PDF that may be read, without reading its pages.
///
/// # Errors
/// Says why it may not.
pub fn check(bytes: &[u8]) -> Result<(), &'static str> {
    open(bytes).map(drop)
}

/// Reads every page and the outline.
///
/// # Errors
/// When the file is not a PDF or is locked. A page that cannot be read is not an error, and says so
/// itself.
pub fn read(bytes: &[u8]) -> Result<Pdf, &'static str> {
    let (document, count) = open(bytes)?;
    let pages: Vec<Page> = (0..count).map(|n| page(&document, n)).collect();
    let mut pdf = Pdf {
        pages,
        ..Pdf::default()
    };
    let outline = guard(|| document.get_outline().ok().flatten()).flatten();
    let mut found = Outline {
        document: &document,
        pdf: &mut pdf,
        names: HashSet::new(),
        taken: HashMap::new(),
    };
    found.add(&outline.unwrap_or_default(), "");
    Ok(pdf)
}

/// Runs the reader, and gives nothing when a damaged file makes it panic.
fn guard<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

fn open(bytes: &[u8]) -> Result<(PdfDocument, usize), &'static str> {
    const DAMAGED: &str = "damaged PDF";
    if !is_pdf(bytes) {
        return Err("not a PDF");
    }
    guard(|| {
        let document = PdfDocument::from_bytes(bytes.to_vec()).map_err(|_| DAMAGED)?;
        if document.is_encrypted() {
            if !document.is_authenticated() {
                return Err("locked with a password");
            }
            if !document.permissions().is_some_and(|p| p.copy) {
                return Err("locked against copying");
            }
        }
        let count = document.page_count().map_err(|_| DAMAGED)?;
        Ok((document, count))
    })
    .unwrap_or(Err(DAMAGED))
}

fn page(document: &PdfDocument, number: usize) -> Page {
    let Some(Ok(text)) = guard(|| document.extract_text(number)) else {
        return Page {
            gap: Some("damaged page"),
            ..Page::default()
        };
    };
    // Empty lines at the ends say nothing, and a page of only spaces is an empty page.
    let text = text.trim_matches(['\n', '\r', '\0']).replace('\0', " ");
    if !text.trim().is_empty() {
        return Page { text, gap: None };
    }
    // An empty page is blank, unless it draws a picture, which may hold words.
    let content = guard(|| document.get_page_content_data(number));
    let draws = match &content {
        Some(Ok(content)) => content
            .split(u8::is_ascii_whitespace)
            .any(|word| word == b"Do" || word == b"BI"),
        _ => true,
    };
    Page {
        text: String::new(),
        gap: draws.then_some(NO_TEXT),
    }
}

struct Outline<'a> {
    document: &'a PdfDocument,
    pdf: &'a mut Pdf,
    names: HashSet<String>,
    /// The places on each page that an earlier heading has.
    taken: HashMap<usize, HashSet<At>>,
}

impl Outline<'_> {
    fn add(&mut self, entries: &[OutlineItem], above: &str) {
        for entry in entries {
            let wanted = format!("{above}{}", slug(&entry.title));
            let mut name = wanted.clone();
            let mut number = 0;
            while !self.names.insert(name.clone()) {
                number += 1;
                name = format!("{wanted}-{number}");
            }
            let below = format!("{name}/");
            let page = match &entry.dest {
                Some(Destination::PageIndex(page)) => Some(*page),
                Some(Destination::Named(place)) => guard(|| {
                    self.document
                        .resolve_named_destination(place)
                        .ok()
                        .flatten()
                })
                .flatten(),
                None => None,
            };
            match page.and_then(|p| Some((p, self.pdf.pages.get(p)?))) {
                Some((page, found)) => {
                    let taken = self.taken.entry(page).or_default();
                    let at = heading(&found.text, &entry.title, taken);
                    taken.extend(at);
                    self.pdf.sections.push(Section { name, page, at });
                }
                None => self.pdf.lost = true,
            }
            self.add(&entry.children, &below);
        }
    }
}

/// Finds the words of a heading on its page. Capital letters, spacing and punctuation may differ. A
/// place that fills whole lines comes first, then one that ends a line, as after a number.
fn heading(page: &str, title: &str, taken: &HashSet<At>) -> Option<At> {
    let words = |text: &str| -> Vec<(String, At)> {
        text::tokens(text)
            .iter()
            .filter(|t| t.word)
            .map(|t| (text[t.at[0]..t.at[1]].to_lowercase(), t.at))
            .collect()
    };
    let (title, page_words) = (words(title), words(page));
    if title.is_empty() {
        return None;
    }
    let mut best: Option<(u8, At)> = None;
    for run in page_words.windows(title.len()) {
        if !run.iter().zip(&title).all(|(a, b)| a.0 == b.0) {
            continue;
        }
        let at = [run[0].1[0], run[run.len() - 1].1[1]];
        if taken.contains(&at) {
            continue;
        }
        let plain = |text: &str| !text.contains(char::is_alphanumeric);
        let starts = plain(page[..at[0]].rsplit('\n').next().unwrap_or_default());
        let ends = plain(page[at[1]..].split('\n').next().unwrap_or_default());
        let rank = match (starts, ends) {
            (true, true) => 0,
            (false, true) => 1,
            _ => 2,
        };
        if best.is_none_or(|(earlier, _)| rank < earlier) {
            best = Some((rank, at));
        }
    }
    best.map(|(_, at)| at)
}

/// Finds the short names on a page. A PDF does not say what is code, so a type's name counts only
/// when it cannot be plain English: with its member, as in `Queue::push`, or with a capital letter
/// inside it, as in `ServiceProvider`. A function counts where it is called.
#[must_use]
pub fn names(page: &str) -> (Vec<Short<'_>>, Vec<Call<'_>>) {
    let (mut short, mut calls) = (Vec::new(), Vec::new());
    let mut previous = "";
    for token in text::tokens(page).iter().filter(|t| t.word) {
        let name = &page[token.at[0]..token.at[1]];
        let before = &page[..token.at[0]];
        let earlier = std::mem::replace(&mut previous, name);
        if name.contains('\\') || ["$", "->", "::", "\\"].iter().any(|p| before.ends_with(p)) {
            continue;
        }
        if page[token.at[1]..].starts_with('(')
            && !before.ends_with('@')
            && !matches!(earlier, "function" | "fn" | "new")
        {
            calls.push(Call { name, at: token.at });
        }
        let (member, end) = markdown::member(page, token.at[1]);
        let inner = name
            .chars()
            .zip(name.chars().skip(1))
            .any(|(a, b)| a.is_lowercase() && b.is_uppercase());
        if member.is_some() || inner {
            short.push(Short {
                name,
                member,
                at: [token.at[0], end],
            });
        }
    }
    (short, calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_is_found_where_it_stands_alone() {
        let page = "Tagging 12\nAs Tagging shows,\n2.6 Tagging\nTAGGING\ntext";
        let mut taken = HashSet::new();
        for start in [41, 33, 0] {
            let at = heading(page, "Tagging", &taken).unwrap();
            assert_eq!(at, [start, start + 7]);
            taken.insert(at);
        }
        assert_eq!(heading(page, "Branches", &taken), None);
        assert_eq!(heading(page, "…", &taken), None);
        let page = "Git\nBasics: Tagging\n";
        assert_eq!(
            heading(page, "Git Basics – Tagging", &HashSet::new()),
            Some([0, 19])
        );
    }

    #[test]
    fn plain_english_is_not_a_name() {
        let (short, calls) = names(
            "The Queue runs. Queue::push($job) needs a ServiceProvider. Call collect($a), \
             $a->map(), function mine() and \\App\\Other::x().",
        );
        let short: Vec<_> = short.iter().map(|s| (s.name, s.member)).collect();
        assert_eq!(short, [("Queue", Some("push")), ("ServiceProvider", None)]);
        let calls: Vec<_> = calls.iter().map(|c| c.name).collect();
        assert_eq!(calls, ["collect"]);
    }

    #[test]
    fn only_a_pdf_is_opened() {
        assert_eq!(check(b"<html>"), Err("not a PDF"));
        assert_eq!(check(b"%PDF-1.4\nnothing"), Err("damaged PDF"));
    }
}
