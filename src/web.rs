//! Reads one web page: its text, sections, links and code. Only the part that holds the documentation
//! counts, and not the menus around it.
//!
//! The pages of the PHP manual also say which types, members and functions PHP has.

use html5gum::{DefaultEmitter, StartTag, Token, Tokenizer};
use quick_xml::escape;

use crate::epub::{self, Chapter, Element, Writer};
use crate::markdown::{Code, Declared};
use crate::text::At;

/// What counts as the text of one page.
#[derive(Debug)]
pub struct Rules {
    holder: Holder,
}

/// The element that holds the documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holder {
    Main,
    Article,
    /// The page does not say, so everything but the menus counts.
    Page,
}

impl Rules {
    pub(crate) fn holds_text(&self, element: &Element) -> bool {
        match self.holder {
            Holder::Main => is_main(element),
            Holder::Article => element.name == "article",
            Holder::Page => true,
        }
    }

    /// Parts that are no documentation: menus, buttons, and the links that a heading has to itself.
    pub(crate) fn hides(&self, element: &Element) -> bool {
        let role = element.value("role").unwrap_or_default();
        let around = matches!(element.name.as_str(), "header" | "footer" | "aside");
        matches!(
            element.name.as_str(),
            "title" | "nav" | "button" | "noscript" | "select"
        ) || matches!(role, "navigation" | "banner" | "contentinfo" | "search")
            || element.value("aria-hidden") == Some("true")
            || element.is(&["headerlink", "hash-link", "header-anchor", "anchor-link"])
            || element.is(&["navheader", "navfooter", "manualnavbar"])
            || (around && self.holder == Holder::Page)
    }
}

/// The PHP manual has a name of its own for it.
fn is_main(element: &Element) -> bool {
    element.name == "main"
        || element.value("role") == Some("main")
        || element.value("id") == Some("layout-content")
}

/// Elements that never hold anything.
fn void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Every part of a page, in order. HTML has no errors that end a page.
fn tokens(page: &str) -> Vec<Token<usize>> {
    let mut emitter = DefaultEmitter::<usize>::new_with_span();
    emitter.naively_switch_states(true);
    Tokenizer::new_with_emitter(page, emitter)
        .map(|token| match token {
            Ok(token) => token,
            Err(never) => match never {},
        })
        .collect()
}

fn element(tag: &StartTag<usize>) -> Element {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Element {
        name: text(&tag.name),
        values: tag
            .attributes
            .iter()
            .map(|(key, value)| (text(key), text(value)))
            .collect(),
    }
}

/// Reads the bytes of one page.
#[must_use]
pub fn read(file: &[u8]) -> Chapter {
    match std::str::from_utf8(file) {
        Ok(text) => page(text),
        Err(_) => epub::unread(file.len(), "not text"),
    }
}

/// Reads one page.
#[must_use]
pub fn page(file: &str) -> Chapter {
    let tokens = tokens(file);
    let count = |test: fn(&Element) -> bool| {
        let starts = tokens.iter().filter_map(|t| match t {
            Token::StartTag(tag) => Some(element(tag)),
            _ => None,
        });
        starts.filter(&test).count()
    };
    let holder = if count(is_main) > 0 {
        Holder::Main
    } else if count(|e| e.name == "article") == 1 {
        Holder::Article
    } else {
        Holder::Page
    };
    let mut writer = Writer::default();
    writer.web = Some(Rules { holder });
    for token in &tokens {
        match token {
            Token::StartTag(tag) => {
                let element = element(tag);
                let name = element.name.clone();
                // A page may leave out the end of its head.
                let head = epub::hidden(&name)
                    || matches!(&*name, "meta" | "link" | "title" | "base" | "noscript");
                if writer.last() == Some("head") && !head {
                    writer.end("head");
                }
                writer.start(element);
                if void(&name) {
                    writer.end(&name);
                }
            }
            Token::EndTag(tag) => writer.end(&String::from_utf8_lossy(&tag.name)),
            Token::String(text) => words(file, [text.span.start, text.span.end], &mut writer),
            _ => {}
        }
    }
    writer.finish(file.len(), Vec::new())
}

/// Adds the text at a place of the file, where a sign can be written as `&amp;`.
fn words(file: &str, at: At, writer: &mut Writer) {
    let mut start = at[0];
    while let Some(found) = file[start..at[1]].find('&') {
        let sign = start + found;
        let rest = &file[sign + 1..at[1]];
        let known = rest.find(';').filter(|end| *end <= 32).and_then(|end| {
            let name = &rest[..end];
            let text = match name.strip_prefix('#') {
                Some(number) => number_sign(number)?.to_string(),
                None => escape::resolve_html5_entity(name)?.to_owned(),
            };
            Some((text, sign + 1 + end + 1))
        });
        if let Some((text, end)) = known {
            writer.words((&file[start..sign], start));
            writer.sign(&text, [sign, end]);
            start = end;
        } else {
            writer.words((&file[start..=sign], start));
            start = sign + 1;
        }
    }
    writer.words((&file[start..at[1]], start));
}

/// The sign that `&#60;` or `&#x3c;` stands for.
fn number_sign(number: &str) -> Option<char> {
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => number.parse(),
    };
    char::from_u32(code.ok()?)
}

/// The address of every link on a page, as written, menus included, and the address that the page says
/// they start from.
#[must_use]
pub fn links(file: &str) -> (Option<String>, Vec<String>) {
    let mut base = None;
    let mut links = Vec::new();
    for token in tokens(file) {
        let Token::StartTag(tag) = token else {
            continue;
        };
        let element = element(&tag);
        let Some(address) = element.value("href") else {
            continue;
        };
        match element.name.as_str() {
            "a" | "area" => links.push(address.trim().to_owned()),
            "base" if base.is_none() => base = Some(address.trim().to_owned()),
            _ => {}
        }
    }
    (base, links)
}

/// What a block of code is in, when Leopold reads the language. `around` is what holds the block, from
/// the inside out.
pub(crate) fn code<'a>(
    block: &'a Element,
    around: impl Iterator<Item = &'a Element>,
) -> Option<Code> {
    for (i, element) in std::iter::once(block).chain(around).take(4).enumerate() {
        for (key, value) in &element.values {
            let named = matches!(
                key.as_str(),
                "data-lang" | "data-language" | "data-code-language"
            );
            for word in value.split_whitespace().filter(|_| named || key == "class") {
                let language = ["language-", "lang-", "highlight-source-", "highlight-"]
                    .iter()
                    .find_map(|start| word.strip_prefix(start));
                // The PHP manual writes `phpcode`, `shellcode` and so on.
                let manual = (i < 2).then(|| word.strip_suffix("code")).flatten();
                if let Some(language) = language.or(manual).or(named.then_some(word)) {
                    if !language.is_empty() {
                        return match language.to_lowercase().as_str() {
                            "text-html-php" => Some(Code::Php),
                            language => Code::of_label(language),
                        };
                    }
                }
                if matches!(word, "cdata" | "screen") {
                    return None;
                }
            }
        }
    }
    Some(Code::Any)
}

/// Notes what a part of the PHP manual declares. `around` is what holds the part.
pub(crate) fn declare<'a>(
    element: &Element,
    text: &str,
    at: At,
    mut around: impl Iterator<Item = &'a Element>,
    found: &mut Vec<Declared>,
) {
    let words = text[at[0]..at[1]].trim();
    let new = |name: &str, kind, at| Declared {
        name: name.to_owned(),
        kind,
        at,
        links: Vec::new(),
        members: Vec::new(),
    };
    if element.name == "h1" && element.is(&["refname"]) {
        let (owner, member) = words
            .split_once("::")
            .map_or((None, words), |(o, m)| (Some(o), m));
        let plain = member
            .strip_prefix('$')
            .filter(|_| owner.is_some())
            .unwrap_or(member);
        // The manual describes variables such as `$_GET` on pages of the same kind.
        let variable = |e: &Element| {
            e.value("id").is_some_and(|id| {
                id.starts_with("language.variables") || id.starts_with("reserved.variables")
            })
        };
        if !is_name(plain) || !owner.is_none_or(is_name) || around.any(variable) {
            return;
        }
        let kind = match owner {
            None => "function",
            Some(_) if member.starts_with('$') => "property",
            Some(_) => "method",
        };
        found.push(new(words, kind, at));
    } else if element.value("class") == Some("classsynopsisinfo") {
        let mut role = "";
        let mut declared = None;
        for (start, part) in parts(text, at) {
            let place = [start, start + part.len()];
            match part {
                "class" | "interface" | "trait" | "enum" | "extends" | "implements" => role = part,
                _ if !is_name(part) => {}
                _ => match (role, &mut declared) {
                    ("class", None) => declared = Some(new(part, "class", place)),
                    ("interface", None) => declared = Some(new(part, "interface", place)),
                    ("trait", None) => declared = Some(new(part, "trait", place)),
                    ("enum", None) => declared = Some(new(part, "enum", place)),
                    ("extends", Some(d)) => d.links.push(("extends", part.to_owned(), place)),
                    ("implements", Some(d)) => d.links.push(("implements", part.to_owned(), place)),
                    _ => {}
                },
            }
        }
        found.extend(declared);
    } else if element.name == "span"
        && element.is(&["methodname"])
        && is_name(words)
        && around.any(|e| e.is(&["classsynopsis"]))
    {
        if let Some(owner) = found.last_mut() {
            owner.members.push((words.to_owned(), at));
        }
    }
}

/// The words at a place of a text, without the commas, and where each starts.
fn parts(text: &str, at: At) -> impl Iterator<Item = (usize, &str)> {
    let mut start = at[0];
    text[at[0]..at[1]]
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(move |part| {
            let here = start;
            start += part.len() + 1;
            (here, part)
        })
        .filter(|(_, part)| !part.is_empty())
}

/// True for a name as PHP writes it, such as `Random\Randomizer`.
fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '\\')
}
