//! Reads the sections, links and code of one Markdown page.

use std::collections::{HashMap, HashSet};

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::code::Language;
use crate::rest::Ref;
use crate::text::At;

#[derive(Debug)]
pub struct Section {
    /// The name a link uses after `#`.
    pub name: String,
    pub parent: Option<usize>,
    pub at: At,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    /// Code inside a sentence.
    Inline,
    /// A block that does not name its language.
    Any,
    /// A block of PHP.
    Php,
    /// A block of another language that Leopold reads.
    In(Language),
}

impl Code {
    /// The code in a block with this label, when Leopold reads the language.
    #[must_use]
    pub fn of_label(label: &str) -> Option<Self> {
        match label {
            "" => Some(Self::Any),
            "php" | "blade" => Some(Self::Php),
            _ => Language::of_label(label).map(Self::In),
        }
    }
}

#[derive(Debug, Default)]
pub struct Page {
    pub sections: Vec<Section>,
    /// Every name a link can use after `#`, and the byte it points to.
    pub anchors: HashMap<String, usize>,
    /// The address of each link, as written, and its place.
    pub links: Vec<(String, At)>,
    pub code: Vec<(Code, At)>,
    /// What the page says PHP itself has. Only the PHP manual says so.
    pub declared: Vec<Declared>,
    /// What the marks of reStructuredText lead to.
    pub refs: Vec<(Ref, At)>,
    /// The places that other pages can name, which only reStructuredText has.
    pub labels: HashMap<String, usize>,
}

/// A type, member or function that a page of the PHP manual describes.
#[derive(Debug, PartialEq, Eq)]
pub struct Declared {
    pub name: String,
    pub kind: &'static str,
    /// Where the page names it.
    pub at: At,
    /// What a type extends and implements.
    pub links: Vec<(&'static str, String, At)>,
    /// The members of a type, by name alone.
    pub members: Vec<(String, At)>,
}

pub(crate) struct Heading {
    pub level: usize,
    pub start: usize,
    pub text: String,
    pub anchor: Option<String>,
}

#[must_use]
pub fn read(text: &str) -> Page {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut page = Page::default();
    let mut headings: Vec<Heading> = Vec::new();
    let mut open = false;
    // Anchors written since the last text. They belong to a heading that comes directly after them.
    let mut before: Vec<(String, At)> = Vec::new();
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        let at = [range.start, range.end];
        match event {
            Event::Start(Tag::Heading { level, id, .. }) => {
                let near: Vec<_> = std::mem::take(&mut before)
                    .into_iter()
                    .rev()
                    .scan(at[0], |next, (name, place): (String, At)| {
                        let blank = text
                            .get(place[1]..*next)
                            .is_some_and(|t| t.replace("</a>", "").trim().is_empty());
                        *next = place[0];
                        blank.then_some((name, place))
                    })
                    .collect();
                headings.push(Heading {
                    level: level as usize,
                    start: near.last().map_or(at[0], |(_, place)| place[0]),
                    text: String::new(),
                    anchor: id
                        .map(|id| id.to_string())
                        .or_else(|| near.first().map(|(name, _)| name.clone())),
                });
                open = true;
            }
            Event::End(TagEnd::Heading(_)) => open = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                page.links.push((dest_url.to_string(), at));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info
                        .split(|c: char| !c.is_alphanumeric())
                        .next()
                        .unwrap_or_default(),
                    CodeBlockKind::Indented => "",
                };
                if let Some(code) = Code::of_label(language) {
                    page.code.push((code, at));
                }
            }
            Event::Code(code) => {
                page.code.push((Code::Inline, at));
                if let (true, Some(heading)) = (open, headings.last_mut()) {
                    heading.text.push_str(&code);
                }
            }
            Event::Text(words) => {
                if let (true, Some(heading)) = (open, headings.last_mut()) {
                    heading.text.push_str(&words);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                for name in html_names(&html) {
                    page.anchors.entry(name.to_owned()).or_insert(at[0]);
                    before.push((name.to_owned(), at));
                }
            }
            _ => {}
        }
    }
    sections(text, &headings, &mut page);
    page
}

pub(crate) fn sections(text: &str, headings: &[Heading], page: &mut Page) {
    let mut used = HashSet::new();
    let mut parents: Vec<usize> = Vec::new();
    for (i, heading) in headings.iter().enumerate() {
        let wanted = heading
            .anchor
            .clone()
            .unwrap_or_else(|| slug(&heading.text));
        let mut name = wanted.clone();
        let mut number = 0;
        while !used.insert(name.clone()) {
            number += 1;
            name = format!("{wanted}-{number}");
        }
        while parents
            .last()
            .is_some_and(|p| headings[*p].level >= heading.level)
        {
            parents.pop();
        }
        let end = headings[i + 1..]
            .iter()
            .find(|h| h.level <= heading.level)
            .map_or(text.len(), |h| h.start);
        page.anchors.insert(name.clone(), heading.start);
        page.sections.push(Section {
            name,
            parent: parents.last().copied(),
            at: [heading.start, end],
        });
        parents.push(i);
    }
    // A link may also use the words of a heading that has its own anchor.
    for heading in headings {
        page.anchors
            .entry(slug(&heading.text))
            .or_insert(heading.start);
    }
}

/// The name GitHub gives a heading.
pub(crate) fn slug(heading: &str) -> String {
    let name: String = heading
        .trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
        .map(|c| if c == ' ' { '-' } else { c })
        .flat_map(char::to_lowercase)
        .collect();
    if name.is_empty() {
        "section".to_owned()
    } else {
        name
    }
}

/// The path that a link in a file of this folder leads to.
pub(crate) fn join(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

/// The values of `name` and `id` in a piece of HTML.
fn html_names(html: &str) -> impl Iterator<Item = &str> {
    [" name=\"", " id=\""].into_iter().flat_map(move |key| {
        html.split(key)
            .skip(1)
            .filter_map(|rest| rest.split_once('"').map(|(name, _)| name))
            .filter(|name| !name.is_empty())
    })
}

/// A type, and perhaps its member, named in code by its short name.
#[derive(Debug, PartialEq, Eq)]
pub struct Short<'t> {
    pub name: &'t str,
    /// As PHP writes it after `::`.
    pub member: Option<&'t str>,
    pub at: At,
}

/// A function that code calls by its short name.
#[derive(Debug, PartialEq, Eq)]
pub struct Call<'t> {
    pub name: &'t str,
    pub at: At,
}

/// What a piece of code says about the names in it.
#[derive(Debug, Default)]
pub struct Names<'t> {
    pub short: Vec<Short<'t>>,
    pub calls: Vec<Call<'t>>,
    /// Each type the code imports, with its full name.
    pub imports: HashMap<&'t str, String>,
    /// Each function the code imports, with its full name.
    pub functions: HashMap<&'t str, String>,
    /// Types the code declares itself.
    pub declared: HashSet<&'t str>,
}

/// Finds the names in the code at a place of a page. Comments are passed over, as their words are
/// rarely names.
#[must_use]
pub fn names(page: &str, place: At) -> Names<'_> {
    let code = &page[place[0]..place[1]];
    let comments = comments(code);
    let mut names = Names::default();
    let mut previous = "";
    for token in crate::text::tokens(code).iter().filter(|t| t.word) {
        let word = &code[token.at[0]..token.at[1]];
        let before = &code[..token.at[0]];
        let earlier = std::mem::replace(&mut previous, word);
        if comments
            .iter()
            .any(|c| c[0] <= token.at[0] && token.at[0] < c[1])
        {
            continue;
        }
        if matches!(earlier, "class" | "interface" | "trait" | "enum") && before.ends_with(' ') {
            names.declared.insert(word);
        }
        // Blade writes its own commands as `@name(`, and they are not functions.
        let called = code[token.at[1]..].starts_with('(')
            && !matches!(earlier, "function" | "fn" | "new")
            && !["$", "->", "::", "@"].iter().any(|p| before.ends_with(p));
        if called && !word.contains('\\') {
            let at = [place[0] + token.at[0], place[0] + token.at[1]];
            names.calls.push(Call { name: word, at });
        }
        if word.contains('\\') || ["$", "->", "::", "\\"].iter().any(|p| before.ends_with(p)) {
            continue;
        }
        let (member, end) = member(code, token.at[1]);
        names.short.push(Short {
            name: word,
            member,
            at: [place[0] + token.at[0], place[0] + end],
        });
    }
    for line in code.lines() {
        import(line.trim(), &mut names);
    }
    names
}

/// The member after a type's name, and where it ends.
#[must_use]
pub fn member(text: &str, end: usize) -> (Option<&str>, usize) {
    let Some(rest) = text[end..].strip_prefix("::") else {
        return (None, end);
    };
    let name = rest.strip_prefix('$').unwrap_or(rest);
    let sign = rest.len() - name.len();
    let length = name
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(name.len());
    if length == 0 || &rest[..sign + length] == "class" {
        return (None, end);
    }
    (Some(&rest[..sign + length]), end + 2 + sign + length)
}

fn import<'t>(line: &'t str, names: &mut Names<'t>) {
    let Some(rest) = line.strip_prefix("use ") else {
        return;
    };
    let (rest, imports) = match rest.strip_prefix("function ") {
        Some(rest) => (rest, &mut names.functions),
        None => (rest, &mut names.imports),
    };
    let Some((rest, _)) = rest.split_once(';') else {
        return;
    };
    if !rest.contains('\\') || rest.starts_with("const ") {
        return;
    }
    let (prefix, list) = match rest.split_once('{') {
        Some((prefix, list)) => (prefix, list.trim_end_matches('}')),
        None => ("", rest),
    };
    for item in list.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let (name, alias) = item.split_once(" as ").unwrap_or((item, item));
        let full = format!("{prefix}{}", name.trim());
        let short = alias.trim().rsplit('\\').next().unwrap_or_default();
        imports.insert(short, full.trim_start_matches('\\').to_owned());
    }
}

fn comments(code: &str) -> Vec<At> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < code.len() {
        let rest = &code.as_bytes()[i..];
        let end = if rest.starts_with(b"//") && !code.as_bytes()[..i].ends_with(b":") {
            code[i..].find('\n')
        } else if rest.starts_with(b"/*") {
            code[i..].find("*/")
        } else if rest.starts_with(b"{{--") {
            code[i..].find("--}}")
        } else {
            i += 1;
            continue;
        };
        let end = end.map_or(code.len(), |n| i + n);
        found.push([i, end]);
        i = end.max(i + 1);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "# Queues\n\n- [Retry](#retry)\n\n<a name=\"retry\"></a>\n## Retrying `failed` Jobs\n\nSee \
                        [cache](/docs/{{version}}/cache#x).\n\n### More {.collection-method}\n\n\
                        ```php\n# not a heading\n```\n\n## More\n\n```shell\nls\n```\n";

    #[test]
    fn sections_nest_and_start_at_their_anchor() {
        let page = read(PAGE);
        let sections: Vec<(&str, Option<usize>)> = page
            .sections
            .iter()
            .map(|s| (s.name.as_str(), s.parent))
            .collect();
        assert_eq!(
            sections,
            [
                ("queues", None),
                ("retry", Some(0)),
                ("more", Some(1)),
                ("more-1", Some(0))
            ]
        );
        let at = page.sections[1].at;
        assert!(PAGE[at[0]..at[1]].starts_with("<a name") && PAGE[at[1]..].starts_with("## More"));
        assert_eq!(page.sections[0].at, [0, PAGE.len()]);
        assert_eq!(page.anchors["retrying-failed-jobs"], at[0]);
    }

    #[test]
    fn links_and_php_are_found() {
        let page = read(PAGE);
        let links: Vec<&str> = page.links.iter().map(|l| l.0.as_str()).collect();
        assert_eq!(links, ["#retry", "/docs/{{version}}/cache#x"]);
        let code: Vec<Code> = page.code.iter().map(|c| c.0).collect();
        assert_eq!(code, [Code::Inline, Code::Php]);
    }

    #[test]
    fn code_says_what_it_imports_declares_and_names() {
        let code = "use A\\B;\nuse C\\D as E;\nuse F\\{G, H};\n// Route here\nclass Mine extends Base {}\n\
                    Queue::push($Job); $x->Name; Cache::class; \\Log::info();\n\
                    use function F\\helper;\n@csrf(1) \\now() function no() {} new Yes(); $a->b(); C::d();";
        let names = names(code, [0, code.len()]);
        assert_eq!(names.imports["B"], "A\\B");
        assert_eq!(names.imports["E"], "C\\D");
        assert_eq!(names.imports["H"], "F\\H");
        assert!(names.declared.contains("Mine"));
        let has = |name, member| {
            names
                .short
                .iter()
                .any(|s| s.name == name && s.member == member)
        };
        assert!(has("Base", None) && has("Queue", Some("push")) && has("Cache", None));
        let calls: Vec<&str> = names.calls.iter().map(|c| c.name).collect();
        assert_eq!(calls, ["now"]);
        assert_eq!(names.functions["helper"], "F\\helper");
        for not in ["Route", "Job", "Name", "Log"] {
            assert!(!names.short.iter().any(|s| s.name == not), "{not}");
        }
    }
}
