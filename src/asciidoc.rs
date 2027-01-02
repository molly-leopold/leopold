//! Reads the sections, links and code of one AsciiDoc page, such as a page of an Antora site.

use std::collections::HashMap;

use crate::markdown::{self, Code, Heading, Page};

/// Blocks whose lines are not read for headings, links or anchors.
const VERBATIM: [&str; 4] = ["----", "....", "++++", "////"];

/// Reads a page. `path` is where the page is in its source, so that a cross reference of an
/// Antora site (`xref:clauses/where.adoc`) can be turned into an address in the same source.
#[must_use]
pub fn read(text: &str, path: &str) -> Page {
    let mut page = Page::default();
    let mut headings: Vec<Heading> = Vec::new();
    // Anchors and attribute lines written just before a heading, which then starts at the first.
    let mut pending: Vec<(Option<String>, usize)> = Vec::new();
    let mut language: Option<String> = None;
    let mut verbatim: Option<(String, usize, Option<String>)> = None;
    let root = pages_root(path);
    let mut attributes: HashMap<String, String> = HashMap::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let at = start;
        start += line.len();
        let bare = line.trim_end();
        if let Some((close, from, kind)) = &verbatim {
            if bare == *close {
                if kind.as_deref() == Some("php") {
                    page.code.push((Code::Php, [*from, at]));
                }
                verbatim = None;
            }
            continue;
        }
        if delimiter(bare) {
            verbatim = Some((bare.to_owned(), start, language.take()));
            pending.clear();
            continue;
        }
        if bare.is_empty() {
            continue;
        }
        if bare.starts_with("//") {
            continue;
        }
        if let Some((name, value)) = attribute(bare) {
            attributes.insert(name.to_owned(), value.to_owned());
            continue;
        }
        if let Some(id) = block_anchor(bare) {
            page.anchors.entry(id.clone()).or_insert(at);
            pending.push((Some(id), at));
            continue;
        }
        if bare.starts_with('[') && bare.ends_with(']') {
            language = source_language(bare);
            pending.push((None, at));
            continue;
        }
        if let Some((level, title)) = heading(bare) {
            let title_at = at + (bare.len() - title.len());
            inline(title, title_at, &root, &attributes, &mut page);
            let words = plain(title);
            headings.push(Heading {
                level,
                start: pending.first().map_or(at, |(_, from)| *from),
                text: words,
                anchor: pending.iter().rev().find_map(|(id, _)| id.clone()),
            });
            pending.clear();
            language = None;
            continue;
        }
        pending.clear();
        language = None;
        inline(bare, at, &root, &attributes, &mut page);
    }
    markdown::sections(text, &headings, &mut page);
    // A link may also use the id AsciiDoc makes from a heading's words, or the words themselves.
    for heading in &headings {
        for name in [auto_id(&heading.text), heading.text.clone()] {
            page.anchors.entry(name).or_insert(heading.start);
        }
    }
    page
}

/// Whether a line opens a block whose lines are not read. It closes with the same line.
fn delimiter(line: &str) -> bool {
    line.len() >= 4
        && VERBATIM
            .iter()
            .any(|d| line.bytes().all(|b| b == d.as_bytes()[0]))
}

/// The id of `[[id]]`, `[[id, words]]`, `[#id]` or `[#id.role]` on a line of its own.
fn block_anchor(line: &str) -> Option<String> {
    if let Some(inner) = line.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
        let id = inner.split(',').next()?.trim();
        return valid(id).then(|| id.to_owned());
    }
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let first = inner.split(',').next()?;
    let (_, rest) = first.split_once('#')?;
    let id = rest.split(['.', '%']).next()?.trim();
    valid(id).then(|| id.to_owned())
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.:".contains(c))
}

/// The language of `[source,php]` and the like.
fn source_language(line: &str) -> Option<String> {
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    let mut parts = inner.split(',').map(str::trim);
    let style = parts.next()?;
    (style == "source" || style.starts_with("source%"))
        .then(|| parts.next())
        .flatten()
        .map(|l| l.to_ascii_lowercase())
}

/// The level and the words of a heading such as `== Find nodes`.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|b| *b == b'=').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let title = line[level..].strip_prefix(' ')?.trim();
    let title = title.trim_end_matches('=').trim_end();
    (!title.is_empty()).then_some((level, title))
}

/// The words of a heading without its marks, as a link by title writes them.
fn plain(title: &str) -> String {
    title.chars().filter(|c| !"`*".contains(*c)).collect()
}

/// The id Asciidoctor gives a heading that has none of its own.
fn auto_id(title: &str) -> String {
    let mut id = String::from("_");
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || c == '_' {
            id.push(c);
        } else if " -.".contains(c) && !id.ends_with('_') {
            id.push('_');
        }
    }
    id.trim_end_matches('_').to_owned()
}

/// Where the pages of the Antora module that holds `path` start, such as `modules/ROOT/pages/`.
/// A source whose folder is the pages folder itself starts at its top.
fn pages_root(path: &str) -> String {
    path.rfind("/pages/")
        .map(|end| path[..end + "/pages/".len()].to_owned())
        .or_else(|| path.starts_with("pages/").then(|| "pages/".to_owned()))
        .unwrap_or_default()
}

/// The name and value of an attribute set on a line of its own, as in `:docs: https://neo4j.com`.
fn attribute(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.strip_prefix(':')?.split_once(':')?;
    let good = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_".contains(c));
    good.then(|| (name, value.trim()))
}

/// A link's address with the page's attributes filled in. An address that still names an
/// attribute is set by the site that builds the pages, so it is not known here.
fn fill(target: &str, attributes: &HashMap<String, String>) -> Option<String> {
    let mut address = target.to_owned();
    for (name, value) in attributes {
        address = address.replace(&format!("{{{name}}}"), value);
    }
    (!address.contains('{')).then_some(address)
}

/// Finds the code, links and anchors inside one line.
fn inline(
    line: &str,
    at: usize,
    root: &str,
    attributes: &HashMap<String, String>,
    page: &mut Page,
) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        let place = at + i;
        if bytes[i] == b'`' {
            if let Some(end) = rest[1..].find('`') {
                let end = i + 1 + end + 1;
                page.code.push((Code::Inline, [place, at + end]));
                i = end;
                continue;
            }
        } else if let Some(inner) = rest.strip_prefix("<<") {
            if let Some(end) = inner.find(">>") {
                let target = inner[..end].split(',').next().unwrap_or_default().trim();
                let target = target.strip_prefix('#').unwrap_or(target);
                let address = if target.contains(".adoc") {
                    target.to_owned()
                } else {
                    format!("#{target}")
                };
                let length = 2 + end + 2;
                page.links.push((address, [place, place + length]));
                i += length;
                continue;
            }
        } else if let Some(inner) = rest.strip_prefix("[[") {
            if let Some(end) = inner.find("]]") {
                let id = inner[..end].split(',').next().unwrap_or_default().trim();
                if valid(id) {
                    page.anchors.entry(id.to_owned()).or_insert(place);
                }
                i += 2 + end + 2;
                continue;
            }
        } else if let Some((target, length)) = macro_target(rest, "xref:") {
            if let Some(target) = fill(target, attributes) {
                page.links
                    .push((cross_reference(&target, root), [place, place + length]));
            }
            i += length;
            continue;
        } else if let Some((target, length)) = macro_target(rest, "link:").or_else(|| url(rest)) {
            if let Some(target) = fill(target, attributes) {
                page.links.push((target, [place, place + length]));
            }
            i += length;
            continue;
        } else if let Some((id, length)) = macro_target(rest, "anchor:") {
            if valid(id) {
                page.anchors.entry(id.to_owned()).or_insert(place);
            }
            i += length;
            continue;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
}

/// The target of `name:target[words]`, and the length of the whole macro.
fn macro_target<'t>(rest: &'t str, name: &str) -> Option<(&'t str, usize)> {
    let after = rest.strip_prefix(name)?;
    let open = after.find('[')?;
    let target = &after[..open];
    if target.is_empty() || target.contains(char::is_whitespace) {
        return None;
    }
    let close = after[open..].find(']')?;
    Some((target, name.len() + open + close + 1))
}

/// A web address followed by the words of its link, as in `https://neo4j.com[Neo4j]`.
fn url(rest: &str) -> Option<(&str, usize)> {
    if !(rest.starts_with("https://") || rest.starts_with("http://")) {
        return None;
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '[')
        .unwrap_or(rest.len());
    let target = &rest[..end];
    let length = if rest[end..].starts_with('[') {
        end + rest[end..].find(']').map_or(0, |c| c + 1)
    } else {
        end
    };
    Some((target, length))
}

/// An address in the same source for an Antora cross reference. A page of another component,
/// as in `xref:5@operations-manual:index.adoc`, keeps its `:` and so counts as another site.
fn cross_reference(target: &str, root: &str) -> String {
    if target.starts_with('#') {
        return target.to_owned();
    }
    if target.contains('@') {
        return target.to_owned();
    }
    if let Some((module, rest)) = target.split_once(':') {
        let within = root
            .strip_suffix("pages/")
            .and_then(|r| r.strip_suffix('/'))
            .and_then(|r| r.rsplit_once('/'));
        return match within {
            Some((modules, _)) => format!("/{modules}/{module}/pages/{rest}"),
            None => target.to_owned(),
        };
    }
    format!("/{root}{target}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_anchors_links_and_code() {
        let text = "= MATCH\n\nSee xref:clauses/where.adoc#filter[WHERE] and <<find-nodes>>.\n\n\
                    [[find-nodes]]\n[role=label]\n== Find `nodes`\n\n[source,php]\n----\n== Not a heading\n\
                    xref:no.adoc[]\n----\n\n== Other\n\nGo to https://neo4j.com[Neo4j] or \
                    xref:ROOT:index.adoc[home].\n";
        let page = read(text, "modules/ROOT/pages/clauses/match.adoc");
        let names: Vec<_> = page.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["match", "find-nodes", "other"]);
        assert_eq!(page.sections[1].parent, Some(0));
        let find = &page.sections[1];
        assert!(text[find.at[0]..].starts_with("[[find-nodes]]"));
        assert!(text[..find.at[1]].ends_with("----\n\n"));
        let links: Vec<_> = page.links.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(
            links,
            [
                "/modules/ROOT/pages/clauses/where.adoc#filter",
                "#find-nodes",
                "https://neo4j.com",
                "/modules/ROOT/pages/index.adoc",
            ]
        );
        let (_, at) = &page.links[0];
        assert_eq!(&text[at[0]..at[1]], "xref:clauses/where.adoc#filter[WHERE]");
        let php: Vec<_> = page.code.iter().filter(|(c, _)| *c == Code::Php).collect();
        assert_eq!(php.len(), 1);
        let at = php[0].1;
        assert_eq!(&text[at[0]..at[1]], "== Not a heading\nxref:no.adoc[]\n");
        assert!(page.anchors.contains_key("_other"));
        assert!(page.anchors.contains_key("Find nodes"));
    }

    #[test]
    fn a_source_at_the_pages_folder_links_from_its_top() {
        let page = read("See xref:a/b.adoc[].\n", "clauses/match.adoc");
        assert_eq!(page.links[0].0, "/a/b.adoc");
    }

    #[test]
    fn a_link_to_an_address_set_by_the_site_is_left_out() {
        let text = ":home: https://neo4j.com\nSee link:{home}/docs[docs] and link:{base}/x[x].\n";
        let page = read(text, "a.adoc");
        let links: Vec<_> = page.links.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(links, ["https://neo4j.com/docs"]);
    }

    #[test]
    fn asciidoctor_ids() {
        assert_eq!(auto_id("Find all nodes"), "_find_all_nodes");
        assert_eq!(auto_id("Node - patterns."), "_node_patterns");
    }
}
