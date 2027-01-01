//! Reads the templates of Jinja, and of the tools that write them in the same way, such as Django and
//! MiniJinja.

use super::{Link, Template};
use crate::markdown::join;
use crate::text::At;

/// The tags that make a file a template, where its name does not say so.
const TAGS: [&str; 6] = ["extends", "include", "import", "from", "block", "macro"];

/// The path of the folder that holds a template, and its name there.
fn split(path: &str) -> Option<(&str, &str)> {
    let found = ["templates/", "views/"].into_iter().filter_map(|folder| {
        let at = path.rfind(folder)?;
        let whole = at == 0 || path[..at].ends_with('/');
        whole.then_some(at + folder.len())
    });
    let at = found.max()?;
    Some((&path[..at], &path[at..]))
}

/// The names that other templates may use for a file, whatever it holds.
pub fn names(path: &str) -> Vec<String> {
    if path.ends_with(".php") {
        return Vec::new();
    }
    let Some((folder, name)) = split(path) else {
        return Vec::new();
    };
    vec![near(folder, name), anywhere(name)]
}

/// A name among the templates of one folder. The space keeps it apart from the names of Blade.
fn near(folder: &str, name: &str) -> String {
    format!("jinja {folder} {name}")
}

fn anywhere(name: &str) -> String {
    format!("jinja {name}")
}

/// The path behind a name as Laravel writes it, such as `laravel::mail.layout`.
fn dotted(name: &str) -> Option<String> {
    let (_, name) = name.split_once("::")?;
    Some(format!("{}.html", name.replace('.', "/")))
}

/// A tag, such as `{% block title %}`.
struct Tag<'t> {
    name: &'t str,
    /// What stands after the name, and where.
    rest: &'t str,
    start: usize,
    whole: At,
}

/// Every tag of a template, without those that it only shows.
fn tags(text: &str) -> Vec<Tag<'_>> {
    let mut found: Vec<Tag> = Vec::new();
    let mut at = 0;
    while let Some(open) = text[at..].find('{').map(|n| at + n) {
        if text[open..].starts_with("{#") {
            at = text[open..].find("#}").map_or(text.len(), |n| open + n + 2);
            continue;
        }
        at = open + 1;
        if !text[open..].starts_with("{%") {
            continue;
        }
        let Some(close) = closing(text, open + 2) else {
            break;
        };
        let inner = text[open + 2..close].trim_start_matches(['-', '+']);
        let inner = inner.trim_end_matches(['-', '+']).trim();
        let end = inner.find(|c: char| !(c.is_alphanumeric() || c == '_'));
        let (name, rest) = inner.split_at(end.unwrap_or(inner.len()));
        at = close + 2;
        let rest = rest.trim();
        found.push(Tag {
            name,
            rest,
            start: rest.as_ptr() as usize - text.as_ptr() as usize,
            whole: [open, at],
        });
        let raw = match name {
            "raw" => "endraw",
            "verbatim" => "endverbatim",
            "comment" => "endcomment",
            _ => continue,
        };
        // Nothing in between is a tag.
        let next = text[at..].match_indices("{%").find(|(n, _)| {
            let after = text[at + n + 2..].trim_start_matches(['-', '+']);
            after.trim_start().starts_with(raw)
        });
        at = next.map_or(text.len(), |(n, _)| at + n);
    }
    found
}

/// The place of the next `%}` that is not in a string.
fn closing(text: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    for (at, c) in text[from..].char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if text[from + at..].starts_with("%}") => return Some(from + at),
            None => {}
        }
    }
    // A quotation mark that stands alone is not the start of a string.
    text[from..].find("%}").map(|n| from + n)
}

/// The place of each string in a tag, without its quotation marks.
fn strings(tag: &Tag) -> Vec<At> {
    let mut found = Vec::new();
    let mut open: Option<(usize, char)> = None;
    for (at, c) in tag.rest.char_indices() {
        match open {
            Some((start, mark)) if c == mark => {
                found.push([tag.start + start, tag.start + at]);
                open = None;
            }
            None if c == '"' || c == '\'' => open = Some((at + 1, c)),
            _ => {}
        }
    }
    found
}

pub fn is_template(path: &str, text: &str) -> bool {
    let end = path.rsplit('.').next().unwrap_or_default();
    match end {
        "j2" | "jinja" | "jinja2" => true,
        "html" | "htm" | "xml" | "txt" => {
            split(path).is_some() && tags(text).iter().any(|tag| TAGS.contains(&tag.name))
        }
        _ => false,
    }
}

pub fn read(path: &str, text: &str) -> Template {
    let mut found = Template::default();
    // The blocks and macros that are still open, by their number.
    let mut open: Vec<(&str, usize)> = Vec::new();
    for tag in tags(text) {
        match tag.name {
            "extends" | "include" | "import" | "from" => links(path, text, &tag, &mut found.links),
            "block" | "macro" => {
                let end = tag
                    .rest
                    .find(|c: char| !(c.is_alphanumeric() || "_-.".contains(c)));
                let name = &tag.rest[..end.unwrap_or(tag.rest.len())];
                if name.is_empty() {
                    continue;
                }
                let kind = if tag.name == "block" {
                    "slot"
                } else {
                    "function"
                };
                // `{% block title "Home" %}` ends where it starts.
                let short = tag.name == "block"
                    && !matches!(
                        &tag.rest[name.len()..].trim(),
                        &"" | &"scoped" | &"required" | &"scoped required"
                    );
                if !short {
                    open.push((tag.name, found.items.len()));
                }
                found.items.push((name.to_owned(), kind, tag.whole));
            }
            "endblock" | "endmacro" => {
                let last = open.iter().rposition(|(name, _)| tag.name[3..] == **name);
                if let Some(last) = last {
                    let (_, number) = open.remove(last);
                    found.items[number].2[1] = tag.whole[1];
                }
            }
            _ => {}
        }
    }
    found
}

fn links(path: &str, text: &str, tag: &Tag, links: &mut Vec<Link>) {
    let kind = match tag.name {
        "extends" => "extends",
        "include" => "includes",
        _ => "imports",
    };
    // What stands after these words is not the name of a template.
    let end = [" with ", " import ", " as "]
        .iter()
        .filter_map(|word| tag.rest.find(word))
        .min();
    let end = tag.start + end.unwrap_or(tag.rest.len());
    let given: Vec<At> = strings(tag).into_iter().filter(|at| at[1] <= end).collect();
    let mut words = text[tag.start..end].to_owned();
    for at in given.iter().rev() {
        words.replace_range(at[0] - tag.start..at[1] - tag.start, "");
    }
    // `"mail/" ~ name` is only known when the page is made.
    if given.is_empty() || words.contains(['~', '+', '|', '%']) {
        return;
    }
    let (folder, own) = split(path).unwrap_or((path, ""));
    let names = |at: &At| {
        let written = &text[at[0]..at[1]];
        // `./` and `../` start from the folder of the template itself.
        let name = if written.starts_with('.') {
            join(own.rsplit_once('/').map_or("", |(f, _)| f), written)
        } else {
            written.to_owned()
        };
        let name = dotted(&name).unwrap_or(name);
        // A template that extends its own name means the one that it stands in for.
        let near = (name != own).then(|| near(folder, &name));
        near.into_iter()
            .chain([anywhere(&name)])
            .collect::<Vec<_>>()
    };
    let mut add = |names: Vec<String>, at: At| {
        links.push(Link {
            kind,
            names,
            class: None,
            written: text[at[0]..at[1]].to_owned(),
            at,
        });
    };
    if words.starts_with(['[', '(']) {
        // The first one that there is counts.
        add(given.iter().flat_map(names).collect(), given[0]);
    } else {
        for at in &given {
            add(names(at), *at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"{# {% include "no.html" %} #}
{%- extends "base.html" if full else 'bare.html' -%}
{% from "forms/macros.html" import field as input %}
{% import './parts.html' as parts %}
{% block title "Home" %}
{% block body scoped %}
  {% block inner %}{{ x }}{% endblock inner %}
  {% include ["a.html", "b.html"] ignore missing with context %}
  {% include "mail/" ~ name %}{% include name %}
  {% raw %}{% include "no.html" %}{% endraw %}
  {% include "50 %} off.html" %}
{% endblock %}
{% macro button(text, kind="no.html") -%}{{ text }}{%- endmacro %}
"#;

    #[test]
    fn finds_links() {
        let found = read("app/templates/shop/page.html", PAGE);
        let links: Vec<_> = found
            .links
            .iter()
            .map(|l| {
                (
                    l.kind,
                    l.names.last().unwrap().as_str(),
                    &PAGE[l.at[0]..l.at[1]],
                )
            })
            .collect();
        assert_eq!(
            links,
            [
                ("extends", "jinja base.html", "base.html"),
                ("extends", "jinja bare.html", "bare.html"),
                ("imports", "jinja forms/macros.html", "forms/macros.html"),
                ("imports", "jinja shop/parts.html", "./parts.html"),
                ("includes", "jinja b.html", "a.html"),
                ("includes", "jinja 50 %} off.html", "50 %} off.html"),
            ]
        );
        assert_eq!(found.links[0].names[0], "jinja app/templates/ base.html");
        assert_eq!(found.links[4].names.len(), 4);
    }

    #[test]
    fn a_name_as_laravel_writes_it_is_a_path() {
        let found = read(
            "resources/views/a.html",
            "{% extends 'laravel::mail.layout' %}",
        );
        assert_eq!(found.links[0].names[1], "jinja mail/layout.html");
    }

    #[test]
    fn finds_blocks_and_macros() {
        let found = read("page.j2", PAGE);
        let items: Vec<_> = found
            .items
            .iter()
            .map(|(name, kind, at)| (name.as_str(), *kind, &PAGE[at[0]..at[1]]))
            .collect();
        assert_eq!(items[0], ("title", "slot", "{% block title \"Home\" %}"));
        assert!(items[1].2.starts_with("{% block body") && items[1].2.ends_with("{% endblock %}"));
        assert!(items[2].2.ends_with("{% endblock inner %}"));
        assert_eq!((items[3].0, items[3].1), ("button", "function"));
        assert!(items[3].2.ends_with("endmacro %}"));
        assert_eq!(items.len(), 4);
    }

    #[test]
    fn a_file_is_a_template_by_its_name_or_its_tags() {
        assert!(is_template("deploy/site.conf.j2", "x"));
        assert!(is_template("app/templates/a.html", PAGE));
        assert!(!is_template(
            "app/templates/a.html",
            "{% if a %}{% endif %}"
        ));
        assert!(!is_template("docs/a.html", PAGE));
        assert!(!is_template("app/mytemplates/a.html", PAGE));
    }

    #[test]
    fn unfinished_templates_are_read_as_far_as_they_go() {
        for end in (0..PAGE.len()).filter(|n| PAGE.is_char_boundary(*n)) {
            read("a.j2", &PAGE[..end]);
        }
    }
}
