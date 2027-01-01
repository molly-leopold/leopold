//! Turns the files of a release into the rows of its graph. The same files give the same rows, in
//! whatever order they arrive.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::code::{self, Language, Layout, World};
use crate::epub::{self, Chapter, Places};
use crate::markdown::{self, join, Code, Page};
use crate::pdf::{self, Pdf};
use crate::php::{self, Php};
use crate::rest::{self, Ref, Roots};
use crate::template::{self, Template, Templates};
use crate::text::{self, At, Token};
use crate::{archive, site, web};

/// One file of a source, as it was read.
#[derive(Debug)]
pub struct File {
    /// The public address of its source.
    pub repo: String,
    /// Its path in the folder that the source names, or the name of a book.
    pub path: String,
    pub content: Content,
}

#[derive(Debug)]
pub enum Content {
    Bytes(Vec<u8>),
    /// A book that is a source itself. When it cannot be read, there is no graph.
    Book(Vec<u8>),
    /// A saved copy of a website, as [`site`] writes it.
    Site(Vec<u8>),
    /// Something with no content of its own, such as a link to another file, and what it is.
    Other(&'static str),
}

/// The names of the files that hold a graph, in the order [`build`] gives their text.
pub const FILES: [&str; 5] = [
    "nodes.jsonl",
    "edges.jsonl",
    "gaps.jsonl",
    "chunks.jsonl",
    "tokens.jsonl",
];

#[derive(Serialize)]
struct Node<'a> {
    id: &'a str,
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<At>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
}

#[derive(Serialize)]
struct Edge<'a> {
    from: &'a str,
    kind: &'a str,
    to: &'a str,
    /// In a book, a link or a section may hold no text, such as a picture, and then it has no place.
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<At>,
}

#[derive(Serialize)]
struct Gap<'a> {
    file: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<At>,
    reason: &'a str,
}

#[derive(Serialize)]
struct Chunk<'a> {
    of: &'a str,
    at: At,
    tokens: usize,
}

#[derive(Serialize)]
struct Count<'a> {
    token: &'a str,
    count: usize,
}

/// The rows of one file, in byte order with no repeats.
#[derive(Default)]
struct Rows(Vec<String>);

impl Rows {
    fn add(&mut self, row: &impl Serialize) -> Result<(), String> {
        self.0
            .push(serde_json::to_string(row).map_err(|e| format!("A row cannot be written: {e}"))?);
        Ok(())
    }

    fn text(mut self) -> String {
        self.0.sort_unstable();
        self.0.dedup();
        self.0.iter().flat_map(|row| [row, "\n"]).collect()
    }
}

/// An item that has a place in a file.
struct Item {
    id: String,
    kind: &'static str,
    at: At,
    /// The item that contains it, by its number in the file.
    parent: Option<usize>,
}

enum Parsed {
    Php(Php),
    /// Code in another language.
    Code(code::Code),
    Template(Template),
    Page(Page),
    /// One page of a PDF.
    Printed,
    Plain,
}

struct Read<'a> {
    repo: &'a str,
    path: &'a str,
    text: &'a str,
    /// Where the text stands in the file, when the file holds more than the text.
    places: Option<&'a Places>,
    tokens: Vec<Token>,
    parsed: Parsed,
    /// The file itself, then everything in it.
    items: Vec<Item>,
}

impl Read<'_> {
    /// The smallest item that holds a place. Of two with the same place, it is the inner one, which
    /// comes later.
    fn holder(&self, at: At) -> &str {
        let holder = self
            .items
            .iter()
            .rev()
            .filter(|i| i.at[0] <= at[0] && at[1] <= i.at[1])
            .min_by_key(|i| i.at[1] - i.at[0]);
        &holder.unwrap_or(&self.items[0]).id
    }

    /// The place in the file of a place in the text.
    fn place(&self, at: At) -> Option<At> {
        self.places.map_or(Some(at), |places| places.in_file(at))
    }

    fn item_place(&self, item: &Item) -> Option<At> {
        match self.places {
            Some(places) if item.parent.is_none() => Some([0, places.size]),
            _ => self.place(item.at),
        }
    }
}

/// Builds the text of each of the [`FILES`].
///
/// # Errors
/// When a parser cannot start, or a book cannot be read.
pub fn build(files: &[File]) -> Result<[String; 5], String> {
    let mut nodes = Rows::default();
    let mut edges = Rows::default();
    let mut gaps = Rows::default();
    let named = identify(files);
    let roots = Roots::new(files.iter().filter_map(|f| match &f.content {
        Content::Bytes(bytes) => Some((f.repo.as_str(), f.path.as_str(), &bytes[..])),
        _ => None,
    }));
    let mut books = Vec::new();
    for (id, file) in &named {
        books.push(book(id, file, &mut nodes, &mut edges, &mut gaps)?);
    }
    let layout = Layout::new(files.iter().filter_map(|file| match &file.content {
        Content::Bytes(bytes) => Some((file.repo.as_str(), file.path.as_str(), bytes.as_slice())),
        _ => None,
    }));
    let mut read = Vec::new();
    let mut empty = Vec::new();
    for ((id, file), book) in named.into_iter().zip(&mut books) {
        if let Some(pages) = book {
            read.extend(pages.iter_mut().map(|page| {
                let parsed = page.chapter.take().map_or(Parsed::Printed, Parsed::Page);
                let page = &*page;
                Read {
                    repo: &file.repo,
                    path: page.path.as_deref().unwrap_or(&file.path),
                    text: &page.text,
                    places: page.places.as_ref(),
                    tokens: text::tokens(&page.text),
                    parsed,
                    items: vec![Item {
                        id: page.id.clone(),
                        kind: "page",
                        at: [0, page.text.len()],
                        parent: None,
                    }],
                }
            }));
            continue;
        }
        let marked = roots.is_page(&file.repo, &file.path);
        let kind = if marked || is_page(&file.path) {
            "page"
        } else {
            "file"
        };
        let bytes = match &file.content {
            Content::Bytes(bytes) | Content::Book(bytes) | Content::Site(bytes) => bytes,
            Content::Other(reason) => {
                nodes.add(&Node {
                    id: &id,
                    kind,
                    at: None,
                    text: None,
                })?;
                gaps.add(&Gap {
                    file: &id,
                    at: None,
                    reason,
                })?;
                continue;
            }
        };
        let at = [0, bytes.len()];
        let text = std::str::from_utf8(bytes)
            .ok()
            .filter(|t| !t.contains('\0'));
        if text.is_none() {
            gaps.add(&Gap {
                file: &id,
                at: Some(at),
                reason: "not text",
            })?;
        }
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            let at = (!bytes.is_empty()).then_some(at);
            nodes.add(&Node {
                id: &id,
                kind,
                at,
                text: None,
            })?;
            // An empty `__init__.py` still makes its folder a package that has a name.
            if let Some(python @ Language::Python) = Language::of_file(&file.path) {
                let code = code::read(python, &file.repo, &file.path, "", &layout)?;
                empty.push((id, code));
            }
            continue;
        };
        let parsed = if marked {
            Parsed::Page(rest::read(text))
        } else if kind == "page" {
            Parsed::Page(markdown::read(text))
        } else if is_php(&file.path) {
            Parsed::Php(php::read(text)?)
        } else if let Some(language) = Language::of_file(&file.path).filter(|l| l.reads(text)) {
            Parsed::Code(code::read(language, &file.repo, &file.path, text, &layout)?)
        } else if let Some(template) = template::read(&file.path, text) {
            Parsed::Template(template)
        } else {
            Parsed::Plain
        };
        let broken = match &parsed {
            Parsed::Php(php) => &php.gaps[..],
            Parsed::Code(code) => &code.gaps,
            _ => &[],
        };
        for at in broken {
            gaps.add(&Gap {
                file: &id,
                at: Some(*at),
                reason: "syntax",
            })?;
        }
        read.push(Read {
            repo: &file.repo,
            path: &file.path,
            text,
            places: None,
            tokens: text::tokens(text),
            parsed,
            items: vec![Item {
                id,
                kind,
                at,
                parent: None,
            }],
        });
    }

    let world = place_items(&mut read, &empty, &layout);
    for file in &read {
        for item in &file.items {
            nodes.add(&Node {
                id: &item.id,
                kind: item.kind,
                at: file.item_place(item),
                text: None,
            })?;
            if let Some(parent) = item.parent {
                let from = &file.items[parent].id;
                edges.add(&Edge {
                    from,
                    kind: "contains",
                    to: &item.id,
                    at: file.item_place(item),
                })?;
            }
        }
    }
    code_edges(&read, &world, &mut edges)?;
    manual_edges(&read, &mut edges)?;
    let templates = Templates::new(
        read.iter()
            .map(|f| (f.items[0].id.as_str(), f.repo, f.path, f.text)),
    );
    template_edges(&read, &templates, &mut edges)?;
    page_edges(&read, &world, &mut edges)?;
    rest_edges(&read, &world, &roots, &mut edges)?;
    printed_edges(&read, &world, &mut edges)?;
    let [chunks, tokens] = passages(&read, &mut nodes, &mut edges)?;
    Ok([nodes, edges, gaps, chunks, tokens].map(Rows::text))
}

/// A part of a book that has text: one page of a PDF or one chapter of an EPUB.
struct BookPage {
    id: String,
    text: String,
    /// The path of a chapter, with the book as its first folder.
    path: Option<String>,
    places: Option<Places>,
    chapter: Option<Page>,
}

enum Format {
    Pdf,
    Epub,
    /// A folder of web pages in one file.
    Pages,
}

/// Says what kind of book some bytes are.
fn format(bytes: &[u8]) -> Result<Format, &'static str> {
    if pdf::is_pdf(bytes) {
        Ok(Format::Pdf)
    } else if epub::is_epub(bytes) {
        Ok(Format::Epub)
    } else if archive::is_archive(bytes) {
        Ok(Format::Pages)
    } else {
        Err("not a PDF, an EPUB or an archive of web pages")
    }
}

/// Checks that a file is a book that may be read.
///
/// # Errors
/// Says why it may not.
pub fn check_book(bytes: &[u8]) -> Result<(), &'static str> {
    match format(bytes)? {
        Format::Pdf => pdf::check(bytes),
        Format::Epub => epub::check(bytes),
        Format::Pages => archive::pages(bytes).map(drop),
    }
}

/// Reads a book and adds the rows that do not come from its text. Gives every page that has text, or
/// nothing when the file is not a book.
fn book(
    id: &str,
    file: &File,
    nodes: &mut Rows,
    edges: &mut Rows,
    gaps: &mut Rows,
) -> Result<Option<Vec<BookPage>>, String> {
    if let Content::Site(bytes) = &file.content {
        let pages = site::read(bytes)
            .map_err(|why| format!("The saved copy of {} cannot be read: {why}", file.repo))?;
        return chapters(None, pages, None, nodes, gaps).map(Some);
    }
    let (bytes, source) = match &file.content {
        Content::Book(bytes) => (bytes, true),
        Content::Bytes(bytes)
            if pdf::is_pdf(bytes) || (has_end(&file.path, &["epub"]) && !bytes.is_empty()) =>
        {
            (bytes, false)
        }
        _ => return Ok(None),
    };
    let at = Some([0, bytes.len()]);
    nodes.add(&Node {
        id,
        kind: "file",
        at,
        text: None,
    })?;
    let pages = match format(bytes) {
        Ok(Format::Pdf) => match pdf::read(bytes) {
            Ok(found) => Ok(printed(id, found, at, nodes, edges, gaps)?),
            Err(why) => Err(why),
        },
        Ok(Format::Epub) => match epub::read(bytes) {
            Ok(found) => Ok(chapters(Some((id, file)), found, at, nodes, gaps)?),
            Err(why) => Err(why),
        },
        Ok(Format::Pages) => match archive::pages(bytes) {
            Ok(found) => {
                let found = found.into_iter().map(|(path, page)| {
                    let mut chapter = web::read(&page);
                    chapter.path = path;
                    chapter
                });
                Ok(chapters(
                    Some((id, file)),
                    found.collect(),
                    at,
                    nodes,
                    gaps,
                )?)
            }
            Err(why) => Err(why),
        },
        Err(why) => Err(why),
    };
    match pages {
        Ok(pages) => Ok(Some(pages)),
        Err(why) if source => Err(format!("{} cannot be read: {why}.", file.repo)),
        Err(reason) => {
            gaps.add(&Gap {
                file: id,
                at,
                reason,
            })?;
            Ok(Some(Vec::new()))
        }
    }
}

/// Adds the sections of a PDF and its pages that have no text.
fn printed(
    id: &str,
    found: Pdf,
    whole: Option<At>,
    nodes: &mut Rows,
    edges: &mut Rows,
    gaps: &mut Rows,
) -> Result<Vec<BookPage>, String> {
    let mut gap = |file: &str, at, reason| gaps.add(&Gap { file, at, reason });
    if found.lost {
        gap(id, None, "outline entry without a page")?;
    }
    let name = |page: usize| format!("{id}#page={}", page + 1);
    for section in &found.sections {
        let to = format!("{id}#{}", section.name);
        let text = &found.pages[section.page].text;
        let at = section.at.or((!text.is_empty()).then_some([0, text.len()]));
        nodes.add(&Node {
            id: &to,
            kind: "section",
            at,
            text: None,
        })?;
        edges.add(&Edge {
            from: &name(section.page),
            kind: "contains",
            to: &to,
            at,
        })?;
    }
    // A scan is one gap, not one for each of its pages.
    let scan = !found.pages.is_empty() && found.pages.iter().all(|p| p.text.is_empty());
    if scan {
        gap(id, whole, pdf::NO_TEXT)?;
    }
    let mut pages = Vec::new();
    for (number, page) in found.pages.into_iter().enumerate() {
        let id = name(number);
        if let Some(why) = page.gap.filter(|why| !(scan && *why == pdf::NO_TEXT)) {
            gap(&id, None, why)?;
        }
        if page.text.is_empty() {
            nodes.add(&Node {
                id: &id,
                kind: "page",
                at: None,
                text: None,
            })?;
        } else {
            pages.push(BookPage {
                id,
                text: page.text,
                path: None,
                places: None,
                chapter: None,
            });
        }
    }
    Ok(pages)
}

/// Adds the gaps of a book of chapters and its chapters that have no text. The pages of a website
/// stand in no file, and their address is their name.
fn chapters(
    book: Option<(&str, &File)>,
    found: Vec<Chapter>,
    whole: Option<At>,
    nodes: &mut Rows,
    gaps: &mut Rows,
) -> Result<Vec<BookPage>, String> {
    let empty = |c: &Chapter| c.text.is_empty() && c.gaps.iter().all(|g| g.1 == pdf::NO_TEXT);
    let scan = book.filter(|_| found.iter().all(empty));
    if let Some((id, _)) = scan {
        gaps.add(&Gap {
            file: id,
            at: whole,
            reason: pdf::NO_TEXT,
        })?;
    }
    let mut pages = Vec::new();
    for chapter in found {
        let named = |name: &str| format!("{name}/{}", chapter.path);
        let id = book.map_or_else(|| chapter.path.clone(), |(id, _)| named(id));
        let path = book.map_or_else(|| chapter.path.clone(), |(_, file)| named(&file.path));
        for (at, reason) in chapter.gaps.iter().filter(|_| scan.is_none()) {
            gaps.add(&Gap {
                file: &id,
                at: *at,
                reason,
            })?;
        }
        if chapter.text.is_empty() {
            let size = chapter.places.size;
            nodes.add(&Node {
                id: &id,
                kind: "page",
                at: (size > 0).then_some([0, size]),
                text: None,
            })?;
        } else {
            pages.push(BookPage {
                id,
                text: chapter.text,
                path: Some(path),
                places: Some(chapter.places),
                chapter: Some(chapter.page),
            });
        }
    }
    Ok(pages)
}

fn has_end(path: &str, ends: &[&str]) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, end)| ends.iter().any(|e| end.eq_ignore_ascii_case(e)))
}

fn is_page(path: &str) -> bool {
    has_end(path, &["md", "markdown"])
}

/// A Blade template ends in `.php` but is not written in PHP.
fn is_php(path: &str) -> bool {
    has_end(path, &["php"]) && !path.ends_with(".blade.php")
}

/// Names each file by its path, in byte order. A path that several sources have is named with the
/// address of its source in front.
fn identify(files: &[File]) -> Vec<(String, &File)> {
    let mut sources: HashMap<&str, usize> = HashMap::new();
    for file in files {
        *sources.entry(&file.path).or_default() += 1;
    }
    let mut named: Vec<(String, &File)> = files
        .iter()
        .map(|file| {
            let shared = sources[file.path.as_str()] > 1;
            let id = if shared {
                let address = file.repo.trim_start_matches("https://");
                format!("{address}:{}", file.path)
            } else {
                file.path.clone()
            };
            (id, file)
        })
        .collect();
    named.sort_by(|a, b| a.0.cmp(&b.0));
    named
}

/// Gives every type, member and section its ID. When a name is declared again, as PHP allows inside
/// conditions, the later ones get `~2`, `~3` and so on.
fn place_items(read: &mut [Read], empty: &[(String, code::Code)], layout: &Layout) -> World {
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut unique = |id: String| {
        let count = used.entry(id.clone()).or_default();
        *count += 1;
        if *count == 1 {
            id
        } else {
            format!("{id}~{count}")
        }
    };
    for file in read.iter_mut() {
        match &file.parsed {
            Parsed::Php(php) => {
                for found in &php.types {
                    let id = unique(found.name.clone());
                    let number = file.items.len();
                    let parent = Some(number);
                    for member in &found.members {
                        let id = unique(format!("{id}::{}", member.name));
                        file.items.push(Item {
                            id,
                            kind: member.kind,
                            at: member.at,
                            parent,
                        });
                    }
                    let item = Item {
                        id,
                        kind: found.kind,
                        at: found.at,
                        parent: Some(0),
                    };
                    file.items.insert(number, item);
                }
                for (name, at) in &php.functions {
                    let id = unique(name.clone());
                    file.items.push(Item {
                        id,
                        kind: "function",
                        at: *at,
                        parent: Some(0),
                    });
                }
            }
            Parsed::Page(page) => {
                for section in &page.sections {
                    let id = format!("{}#{}", file.items[0].id, section.name);
                    let parent = Some(section.parent.map_or(0, |p| p + 1));
                    file.items.push(Item {
                        id,
                        kind: "section",
                        at: section.at,
                        parent,
                    });
                }
            }
            Parsed::Template(template) => {
                for (name, kind, at) in &template.items {
                    file.items.push(Item {
                        id: unique(format!("{}:{name}", file.items[0].id)),
                        kind,
                        at: *at,
                        parent: Some(0),
                    });
                }
            }
            Parsed::Code(_) | Parsed::Printed | Parsed::Plain => {}
        }
    }
    let codes: Vec<(&str, &code::Code)> = read
        .iter()
        .filter_map(|file| match &file.parsed {
            Parsed::Code(code) => Some((file.items[0].id.as_str(), code)),
            _ => None,
        })
        .chain(empty.iter().map(|(id, code)| (id.as_str(), code)))
        .collect();
    let (world, placed) = World::new(&codes, layout, &mut unique);
    let coded = read
        .iter_mut()
        .filter(|f| matches!(f.parsed, Parsed::Code(_)));
    for (file, placed) in coded.zip(placed) {
        file.items.extend(placed.into_iter().map(|item| Item {
            id: item.id,
            kind: item.kind,
            at: item.at,
            parent: Some(item.parent.map_or(0, |p| p + 1)),
        }));
    }
    // What the code itself declares comes first, and the PHP manual adds only what is missing.
    for file in read.iter_mut() {
        let Parsed::Page(page) = &file.parsed else {
            continue;
        };
        for found in &page.declared {
            if !used.contains_key(&found.name) {
                used.insert(found.name.clone(), 1);
                file.items.push(Item {
                    id: found.name.clone(),
                    kind: found.kind,
                    at: found.at,
                    parent: Some(0),
                });
            }
        }
    }
    world
}

/// Links each type in the PHP manual to what it extends and implements, and to its members.
fn manual_edges(read: &[Read], edges: &mut Rows) -> Result<(), String> {
    let index = Index::new(read);
    for file in read {
        let Parsed::Page(page) = &file.parsed else {
            continue;
        };
        for found in &page.declared {
            if !file.items.iter().any(|i| i.id == found.name) {
                continue;
            }
            for (kind, to, at) in &found.links {
                edges.add(&Edge {
                    from: &found.name,
                    kind,
                    to,
                    at: file.place(*at),
                })?;
            }
            for (member, at) in &found.members {
                let id = format!("{}::{member}", found.name);
                if let Some(to) = index.ids.get(id.as_str()) {
                    edges.add(&Edge {
                        from: &found.name,
                        kind: "contains",
                        to,
                        at: file.place(*at),
                    })?;
                }
            }
        }
    }
    Ok(())
}

/// Links each item of a file to what its code says it extends, holds, imports or names.
fn linked(file: &Read, code: &code::Code, world: &World, edges: &mut Rows) -> Result<(), String> {
    let links = std::iter::once(&code.links).chain(code.items.iter().map(|i| &i.links));
    for (item, links) in file.items.iter().zip(links) {
        for link in links {
            if let Some(to) = world.id(code.language, &link.to) {
                edges.add(&Edge {
                    from: &item.id,
                    kind: link.kind,
                    to: &to,
                    at: Some(link.at),
                })?;
            }
        }
    }
    Ok(())
}

fn code_edges(read: &[Read], world: &World, edges: &mut Rows) -> Result<(), String> {
    for file in read {
        if let Parsed::Code(code) = &file.parsed {
            linked(file, code, world, edges)?;
        }
        let Parsed::Php(php) = &file.parsed else {
            continue;
        };
        for (to, at) in &php.imports {
            edges.add(&Edge {
                from: &file.items[0].id,
                kind: "imports",
                to,
                at: Some(*at),
            })?;
        }
        // The types come first, in the order they were read, and the functions after them.
        let types = file.items.iter().filter(|i| i.parent == Some(0));
        for (item, found) in types.zip(&php.types) {
            for (kind, to, at) in &found.links {
                edges.add(&Edge {
                    from: &item.id,
                    kind,
                    to,
                    at: Some(*at),
                })?;
            }
        }
    }
    Ok(())
}

/// Links each template to the templates it uses, and the pages to the templates in their code.
fn template_edges(read: &[Read], templates: &Templates, edges: &mut Rows) -> Result<(), String> {
    let index = Index::new(read);
    for file in read {
        let mut add = |kind, to: &str, at| {
            edges.add(&Edge {
                from: file.holder(at),
                kind,
                to,
                at: file.place(at),
            })
        };
        match &file.parsed {
            Parsed::Template(template) => {
                for (to, at) in &template.imports {
                    add("imports", to, *at)?;
                }
                for link in &template.links {
                    let class = link.class.as_deref().and_then(|c| index.find(c, None));
                    // A template that extends its own name means another one.
                    let other = |id: &&str| *id != file.items[0].id;
                    let found: Vec<&str> = templates.find(link).filter(other).collect();
                    match (class, &found[..]) {
                        (Some(one), _) | (None, &[one]) => add(link.kind, one, link.at)?,
                        (None, []) => add(link.kind, &link.written, link.at)?,
                        (None, several) => {
                            for to in several {
                                add("may_name", to, link.at)?;
                            }
                        }
                    }
                }
            }
            Parsed::Page(page) if !templates.is_empty() => {
                for (code, at) in &page.code {
                    if matches!(code, Code::In(_)) {
                        continue;
                    }
                    for link in template::blade::read(&file.text[at[0]..at[1]]).links {
                        let found: Vec<&str> = templates.find(&link).collect();
                        // A name without a package is one of the reader's own application.
                        let sure = found.len() == 1 && link.written.contains("::");
                        for to in found {
                            let kind = if sure { "names" } else { "may_name" };
                            add(kind, to, link.at.map(|n| n + at[0]))?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Every type, member and function of the code, found by full or short name.
#[derive(Default)]
struct Index<'a> {
    ids: HashSet<&'a str>,
    short: HashMap<&'a str, Vec<&'a str>>,
    functions: HashMap<&'a str, Vec<&'a str>>,
    /// Methods, and properties with their `$`, by their name alone.
    members: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Index<'a> {
    fn new(read: &'a [Read]) -> Self {
        let mut index = Index::default();
        for file in read {
            if !matches!(file.parsed, Parsed::Php(_) | Parsed::Page(_)) {
                continue;
            }
            let named = |i: &&Item| i.kind != "section" && !i.id.contains('~');
            for item in file.items.iter().skip(1).filter(named) {
                index.ids.insert(&item.id);
                if let Some((_, name)) = item.id.split_once("::") {
                    if matches!(item.kind, "method" | "property") {
                        index.members.entry(name).or_default().push(&item.id);
                    }
                } else {
                    let name = item.id.rsplit('\\').next().unwrap_or_default();
                    let names = if item.kind == "function" {
                        &mut index.functions
                    } else {
                        &mut index.short
                    };
                    names.entry(name).or_default().push(&item.id);
                }
            }
        }
        index
    }

    fn function(&self, full: &str) -> Option<&'a str> {
        let name = full.rsplit('\\').next().unwrap_or_default();
        let found = self.functions.get(name)?;
        found.iter().find(|id| **id == full).copied()
    }

    /// The member when the type itself has it, or else the type.
    fn find(&self, full: &str, member: Option<&str>) -> Option<&'a str> {
        let exact = member.and_then(|m| self.ids.get(format!("{full}::{m}").as_str()));
        exact.or_else(|| self.ids.get(full)).copied()
    }
}

/// Links each full name to what it names, wherever it stands.
fn full_names(file: &Read, index: &Index, edges: &mut Rows) -> Result<(), String> {
    for token in file.tokens.iter().filter(|t| t.word) {
        let word = &file.text[token.at[0]..token.at[1]];
        if !word.contains('\\') {
            continue;
        }
        let (member, end) = markdown::member(file.text, token.at[1]);
        if let Some(to) = index.find(word, member) {
            let at = [token.at[0], end];
            edges.add(&Edge {
                from: file.holder(at),
                kind: "names",
                to,
                at: file.place(at),
            })?;
        }
    }
    Ok(())
}

/// Links the pages of books to the names on them. A short name stays uncertain, because a PDF does
/// not say where code starts.
fn printed_edges(read: &[Read], world: &World, edges: &mut Rows) -> Result<(), String> {
    let index = Index::new(read);
    for file in read {
        if !matches!(file.parsed, Parsed::Printed) {
            continue;
        }
        full_names(file, &index, edges)?;
        let from = &file.items[0].id;
        named_edges(file, world.printed(file.text), edges)?;
        let (short, calls) = pdf::names(file.text);
        for name in short {
            for full in index.short.get(name.name).into_iter().flatten() {
                if let Some(to) = index.find(full, name.member) {
                    edges.add(&Edge {
                        from,
                        kind: "may_name",
                        to,
                        at: file.place(name.at),
                    })?;
                }
            }
        }
        for call in calls {
            for to in index.functions.get(call.name).into_iter().flatten() {
                edges.add(&Edge {
                    from,
                    kind: "may_name",
                    to,
                    at: file.place(call.at),
                })?;
            }
        }
    }
    Ok(())
}

/// Links the code of a page to the names of languages other than PHP.
fn named_edges(file: &Read, names: Vec<code::Named>, edges: &mut Rows) -> Result<(), String> {
    for name in names {
        edges.add(&Edge {
            from: file.holder(name.at),
            kind: if name.sure { "names" } else { "may_name" },
            to: &name.to,
            at: file.place(name.at),
        })?;
    }
    Ok(())
}

fn page_edges(read: &[Read], world: &World, edges: &mut Rows) -> Result<(), String> {
    let index = Index::new(read);
    let paths: HashMap<(&str, &str), &Read> = read
        .iter()
        .filter(|f| !matches!(f.parsed, Parsed::Printed))
        .map(|f| ((f.repo, f.path), f))
        .collect();
    let sites = sites(read);
    for file in read {
        let Parsed::Page(page) = &file.parsed else {
            continue;
        };
        for (address, at) in &page.links {
            if let Some(to) = target(file, address, &paths, &sites) {
                edges.add(&Edge {
                    from: file.holder(*at),
                    kind: "links_to",
                    to: &to,
                    at: file.place(*at),
                })?;
            }
        }
        full_names(file, &index, edges)?;
        // A short name counts only in code, because words such as "Queue" are also plain English.
        for (code, place) in &page.code {
            let inline = *code == Code::Inline;
            let others = match code {
                Code::Php => Vec::new(),
                Code::In(language) => world.names(file.text, *place, Some(*language), inline)?,
                Code::Any | Code::Inline => world.names(file.text, *place, None, inline)?,
            };
            named_edges(file, others, edges)?;
            if matches!(code, Code::In(_)) {
                continue;
            }
            let names = markdown::names(file.text, *place);
            for short in &names.short {
                let from = file.holder(short.at);
                if let Some(full) = names.imports.get(short.name) {
                    if let Some(to) = index.find(full, short.member) {
                        edges.add(&Edge {
                            from,
                            kind: "names",
                            to,
                            at: file.place(short.at),
                        })?;
                    }
                    continue;
                }
                if names.declared.contains(short.name) {
                    continue;
                }
                for full in index.short.get(short.name).into_iter().flatten() {
                    if let Some(to) = index.find(full, short.member) {
                        edges.add(&Edge {
                            from,
                            kind: "may_name",
                            to,
                            at: file.place(short.at),
                        })?;
                    }
                }
            }
            let (lone, place) = lone_name(file.text, *place);
            let lone = (*code == Code::Inline).then_some(lone);
            if let Some(name) = lone {
                let members = index.members.get(name).into_iter().flatten();
                for to in members.chain(index.functions.get(name).into_iter().flatten()) {
                    edges.add(&Edge {
                        from: file.holder(place),
                        kind: "may_name",
                        to,
                        at: file.place(place),
                    })?;
                }
            }
            // Alone in a sentence, `dispatch()` can also be a method, so it stays uncertain.
            for call in names.calls.iter().filter(|c| lone != Some(c.name)) {
                let from = file.holder(call.at);
                let imported = names.functions.get(call.name).map(String::as_str);
                // Without an import, PHP looks for the name among the global functions.
                let full = imported.unwrap_or(call.name);
                if let Some(to) = index.function(full) {
                    edges.add(&Edge {
                        from,
                        kind: "names",
                        to,
                        at: file.place(call.at),
                    })?;
                } else if imported.is_none() {
                    for to in index.functions.get(call.name).into_iter().flatten() {
                        edges.add(&Edge {
                            from,
                            kind: "may_name",
                            to,
                            at: file.place(call.at),
                        })?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// The name of a member or function in code such as `dispatch`, `dispatch()` or `$tries`, when it is all there is.
fn lone_name(text: &str, place: At) -> (&str, At) {
    let code = &text[place[0]..place[1]];
    let name = code.trim_matches(|c: char| c == '`' || c.is_whitespace());
    let start = place[0] + code.find(name).unwrap_or_default();
    let open = name.find('(').filter(|_| name.ends_with(')'));
    let name = &name[..open.unwrap_or(name.len())];
    (name, [start, start + name.len()])
}

/// Where a website shows a page of the documentation. Numbers that only put pages in order are left
/// out, as in `docs/08-styling/04-icons.md`, which is `styling/icons`. A package with its own `docs`
/// folder is shown under its name, so `packages/forms/docs/03-select.md` is `forms/select`.
fn site(path: &str) -> String {
    let path = path.rsplit_once('.').map_or(path, |(name, _)| name);
    let parts: Vec<&str> = path.split('/').collect();
    let start = match parts.iter().rposition(|p| *p == "docs") {
        Some(docs) => docs.saturating_sub(1),
        None => 0,
    };
    let parts: Vec<&str> = parts[start..]
        .iter()
        .filter(|p| **p != "docs")
        .map(|p| {
            p.split_once('-')
                .filter(|(n, name)| {
                    !name.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                })
                .map_or(*p, |(_, name)| name)
        })
        .collect();
    parts.join("/")
}

/// Links from the marks of reStructuredText, to pages, places with a name and the code of Python.
fn rest_edges(read: &[Read], world: &World, roots: &Roots, edges: &mut Rows) -> Result<(), String> {
    let mut paths: HashMap<(&str, &str), &str> = HashMap::new();
    let mut labels: HashMap<(&str, &str, &str), &str> = HashMap::new();
    for file in read.iter().filter(|f| f.places.is_none()) {
        paths.insert((file.repo, file.path), &file.items[0].id);
        if let Parsed::Page(page) = &file.parsed {
            let top = roots.top(file.repo, file.path);
            for (label, at) in &page.labels {
                let to = file.holder([*at, *at + 1]);
                labels.entry((file.repo, top, label)).or_insert(to);
            }
        }
    }
    let described = rest::Described::new(
        read.iter()
            .filter_map(|file| match &file.parsed {
                Parsed::Page(page) => Some(&page.refs),
                _ => None,
            })
            .flatten()
            .filter_map(|(to, _)| match to {
                Ref::Item(tries) => Some((tries, world.known(Language::Python, tries)?)),
                _ => None,
            }),
    );
    for file in read {
        let Parsed::Page(page) = &file.parsed else {
            continue;
        };
        let top = roots.top(file.repo, file.path);
        for (to, at) in &page.refs {
            let (kind, found) = match to {
                Ref::Name(tries) | Ref::Item(tries) | Ref::End(tries) => {
                    let found = world.known(Language::Python, tries);
                    let end = || match to {
                        Ref::End(tries) => described.find(tries.last()?),
                        _ => None,
                    };
                    ("names", found.or_else(end))
                }
                Ref::Label(label) => {
                    let found = labels.get(&(file.repo, top, label.as_str()));
                    ("links_to", found.map(|to| (*to).to_owned()))
                }
                Ref::Page(_) | Ref::File(_) => {
                    let places = rest::places(top, file.path, to);
                    let found = places
                        .iter()
                        .find_map(|p| paths.get(&(file.repo, p.as_str())));
                    ("links_to", found.map(|to| (*to).to_owned()))
                }
            };
            if let Some(to) = found {
                edges.add(&Edge {
                    from: file.holder(*at),
                    kind,
                    to: &to,
                    at: file.place(*at),
                })?;
            }
        }
    }
    Ok(())
}

/// Every page by where a website shows it. A folder leads to its first page. An address that two
/// pages share leads to none of them.
fn sites<'a>(read: &'a [Read]) -> HashMap<(&'a str, String), Option<&'a Read<'a>>> {
    let mut sites = HashMap::new();
    for file in read
        .iter()
        .filter(|f| f.places.is_none() && matches!(f.parsed, Parsed::Page(_)))
    {
        let place = site(file.path);
        let folder = place
            .rsplit_once('/')
            .filter(|(_, name)| matches!(*name, "overview" | "index" | "README"))
            .map(|(folder, _)| folder.to_owned());
        for place in folder.into_iter().chain([place]) {
            sites
                .entry((file.repo, place))
                .and_modify(|page| *page = None)
                .or_insert(Some(file));
        }
    }
    sites
}

/// What a link inside the documentation points to. A link to another site is not part of the graph.
fn target(
    file: &Read,
    address: &str,
    paths: &HashMap<(&str, &str), &Read>,
    sites: &HashMap<(&str, String), Option<&Read>>,
) -> Option<String> {
    let (path, anchor) = address.split_once('#').unwrap_or((address, ""));
    // The pages of a website are named by their full address.
    let whole = paths
        .get(&(file.repo, path))
        .copied()
        .filter(|_| path.contains("://"));
    let path = path.split('?').next().unwrap_or_default();
    if whole.is_none() && (address.starts_with("//") || path.contains(':'))
        || (path.is_empty() && anchor.is_empty())
    {
        return None;
    }
    let page = if let Some(page) = whole {
        page
    } else if path.is_empty() {
        file
    } else {
        // A website puts its pages under an address such as `/docs/{{version}}/`.
        let top = match (path.split_once("{{version}}/"), path.strip_prefix('/')) {
            (Some((_, rest)), _) | (None, Some(rest)) => Some(rest),
            (None, None) => None,
        };
        let from = |place: &str| match top {
            Some(rest) => join("", rest),
            None => join(place.rsplit_once('/').map_or("", |(f, _)| f), path),
        };
        let full = from(file.path);
        let found = [full.clone(), format!("{full}.md")]
            .iter()
            .find_map(|p| paths.get(&(file.repo, p.as_str())).copied())
            .or_else(|| {
                let place = from(&site(file.path));
                sites.get(&(file.repo, place)).copied().flatten()
            });
        match found {
            Some(page) => page,
            None if anchor.is_empty() => return Some(full),
            None => return Some(format!("{full}#{anchor}")),
        }
    };
    let id = &page.items[0].id;
    if anchor.is_empty() {
        return Some(id.clone());
    }
    let place = match &page.parsed {
        Parsed::Page(found) => found.anchors.get(anchor),
        _ => None,
    };
    Some(place.map_or_else(
        || format!("{id}#{anchor}"),
        |start| page.holder([*start, start + 1]).to_owned(),
    ))
}

/// Writes the repeated passages, and gives the chunks and the word counts of what is left.
fn passages(read: &[Read], nodes: &mut Rows, edges: &mut Rows) -> Result<[Rows; 2], String> {
    let texts: Vec<(&str, &[Token])> = read.iter().map(|f| (f.text, &f.tokens[..])).collect();
    let repeats = text::repeats(&texts);
    // For each file, where its repeats start and end, and if they are counted there.
    let mut cut: Vec<BTreeMap<usize, (usize, bool)>> = vec![BTreeMap::new(); read.len()];
    for repeat in &repeats {
        let (id, text) = (&repeat.id, Some(repeat.text.as_str()));
        nodes.add(&Node {
            id,
            kind: "repeat",
            at: None,
            text,
        })?;
        for (i, (file, at)) in repeat.places.iter().enumerate() {
            let from = read[*file].holder(*at);
            edges.add(&Edge {
                from,
                kind: "repeats",
                to: id,
                at: read[*file].place(*at),
            })?;
            cut[*file].insert(at[0], (at[1], i == 0));
        }
    }

    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut chunks = Rows::default();
    for (file, cut) in read.iter().zip(&cut) {
        let mut order: Vec<&Item> = file.items.iter().collect();
        order.sort_by_key(|i| (i.at[0], std::cmp::Reverse(i.at[1])));
        let mut next = order.into_iter().peekable();
        let mut open: Vec<&Item> = Vec::new();
        let mut kept: Vec<(&str, Token)> = Vec::new();
        for token in &file.tokens {
            let start = token.at[0];
            let repeat = cut.range(..=start).next_back().filter(|(_, r)| start < r.0);
            if token.word && repeat.is_none_or(|(_, r)| r.1) {
                *counts.entry(&file.text[start..token.at[1]]).or_default() += 1;
            }
            if repeat.is_some() {
                continue;
            }
            while let Some(item) = next.next_if(|i| i.at[0] <= start) {
                open.push(item);
            }
            open.retain(|i| start < i.at[1]);
            let of = open.last().map_or(file.items[0].id.as_str(), |i| &i.id);
            kept.push((of, *token));
        }
        for run in kept.chunk_by(|a, b| a.0 == b.0) {
            let tokens: Vec<Token> = run.iter().map(|(_, t)| *t).collect();
            for (at, tokens) in text::chunks(&tokens) {
                if let Some(at) = file.place(at) {
                    chunks.add(&Chunk {
                        of: run[0].0,
                        at,
                        tokens,
                    })?;
                }
            }
        }
    }
    let mut tokens = Rows::default();
    for (token, count) in counts {
        tokens.add(&Count { token, count })?;
    }
    Ok([chunks, tokens])
}
