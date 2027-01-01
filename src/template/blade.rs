//! Reads Blade, the templates of Laravel.

use std::collections::BTreeMap;

use super::{Link, Template};
use crate::markdown::join;
use crate::text::At;

/// The folders that hold templates, and the name in front of `::` for those in them.
#[derive(Debug, Default)]
pub struct Spaces(BTreeMap<(String, String), Vec<String>>);

impl Spaces {
    /// Reads how the code of a package registers its templates.
    pub fn add(&mut self, repo: &str, path: &str, text: &str) {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let has = |end: &str| path.ends_with(end);
        if !has(".php") || has(".blade.php") {
            return;
        }
        let mut add = |folder: String, name: &str| {
            let names = self.0.entry((repo.to_owned(), folder)).or_default();
            if !names.iter().any(|n| n == name) {
                names.push(name.to_owned());
            }
        };
        for (at, call) in text.match_indices("loadViewsFrom(") {
            let given = arguments(text, at + call.len() - 1).unwrap_or_default();
            let words: Vec<&str> = strings(text, given).map(|at| &text[at[0]..at[1]]).collect();
            if let ([to, name], true) = (&words[..], text[given[0]..].starts_with("__DIR__")) {
                add(join(folder, to), name);
            }
        }
        // Packages made with the tools of Spatie are named once, and their templates have one place.
        for (at, call) in text.match_indices("->hasViews(") {
            let given = arguments(text, at + call.len() - 1).unwrap_or_default();
            let name = strings(text, given).next().or_else(|| {
                ["->name(", "string $name = "].iter().find_map(|before| {
                    let at = text.find(before)? + before.len();
                    let end = text[at..].find([';', ')'])?;
                    strings(text, [at, at + end]).next()
                })
            });
            if let Some(name) = name {
                let name = &text[name[0]..name[1]];
                add(join(folder, "../resources/views"), name);
            }
        }
        // The names of mail components are written in the framework itself.
        if has("Mail/MailServiceProvider.php") || path == "MailServiceProvider.php" {
            for kind in ["html", "text"] {
                add(join(folder, &format!("resources/views/{kind}")), "mail");
            }
        }
    }

    /// The names of a template, such as `filament::components.button`. One of an application has nothing
    /// in front.
    pub fn names(&self, repo: &str, path: &str) -> Vec<String> {
        let Some(path) = path.strip_suffix(".blade.php") else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for (end, _) in path.match_indices('/') {
            let key = (repo.to_owned(), path[..end].to_owned());
            for space in self.0.get(&key).into_iter().flatten() {
                found.push(format!("{space}::{}", path[end + 1..].replace('/', ".")));
            }
        }
        if found.is_empty() {
            let own = path.strip_prefix("resources/views/");
            let own = own.or_else(|| path.rsplit_once("/resources/views/").map(|(_, own)| own));
            found.extend(own.map(|own| own.replace('/', ".")));
        }
        found
    }
}

#[must_use]
pub fn read(text: &str) -> Template {
    let mut found = Template::default();
    let mut i = 0;
    while let Some(next) = text[i..].find(['{', '@', '<']) {
        i += next;
        let rest = &text[i..];
        let skip = |open: &str, close: &str| {
            let inside = rest.strip_prefix(open)?;
            let end = inside.find(close).unwrap_or(inside.len());
            Some((i + open.len(), i + open.len() + end))
        };
        let passed = skip("{{--", "--}}")
            .or_else(|| skip("@verbatim", "@endverbatim"))
            .or_else(|| skip("{{", "}}"))
            .or_else(|| skip("{!!", "!!}"));
        if let Some((_, end)) = passed {
            i = end;
            continue;
        }
        let code = skip("<?php", "?>").or_else(|| {
            let open = rest.strip_prefix("@php")?.trim_start_matches(' ');
            let word = open.starts_with(|c: char| c == '(' || c.is_alphanumeric());
            (!word).then(|| skip("@php", "@endphp"))?
        });
        if let Some((start, end)) = code {
            uses(text, [start, end], &mut found.imports);
            i = end;
            continue;
        }
        if let Some(tag) = rest.strip_prefix("<x-") {
            let end = tag.find(|c: char| !(c.is_alphanumeric() || "-_.:".contains(c)));
            let name = tag[..end.unwrap_or(tag.len())].trim_end_matches([':', '.']);
            if !name.is_empty() && !is_slot(name) {
                component(name, [i + 1, i + 3 + name.len()], &mut found.links);
            }
            i += 3 + name.len();
            continue;
        }
        // `@@if` is text, and so is the sign in an address.
        let written = rest.starts_with('@')
            && !text[..i].ends_with(|c: char| c == '@' || c.is_alphanumeric());
        i += 1;
        if written {
            let end = rest[1..].find(|c: char| !c.is_alphanumeric());
            let name = &rest[1..=end.unwrap_or(rest.len() - 1)];
            i += name.len();
            let open = i + text[i..].len() - text[i..].trim_start_matches(' ').len();
            if let Some(given) = arguments(text, open) {
                directive(text, name, given, &mut found);
                if is_known(name) {
                    i = given[1];
                }
            }
        }
    }
    found
}

fn is_slot(name: &str) -> bool {
    name == "slot" || name.starts_with("slot:") || name == "dynamic-component"
}

fn is_known(name: &str) -> bool {
    matches!(
        name,
        "props" | "aware" | "use" | "inject" | "each" | "yield" | "stack"
    ) || name.starts_with("include")
        || name.starts_with("extends")
        || name.starts_with("component")
}

fn directive(text: &str, name: &str, given: At, found: &mut Template) {
    let parts = parts(text, given);
    // The text of an argument that is one plain string.
    let plain = |part: Option<&At>| {
        let part = *part?;
        let string = strings(text, part).next()?;
        (string[0] == part[0] + 1 && string[1] + 1 == part[1]).then_some(string)
    };
    let mut link = |kind: &'static str, at: Option<At>| {
        // A name with a variable in it is known only when the page is made.
        if let Some(at) = at.filter(|at| !text[at[0]..at[1]].contains('$')) {
            let written = text[at[0]..at[1]].to_owned();
            found.links.push(Link {
                kind,
                names: vec![written.replace('/', ".")],
                class: None,
                written,
                at,
            });
        }
    };
    match name {
        "extends" => link("extends", plain(parts.first())),
        "include" | "includeIf" | "includeIsolated" | "component" => {
            link("includes", plain(parts.first()));
        }
        "includeWhen" | "includeUnless" => link("includes", plain(parts.get(1))),
        "extendsFirst" | "includeFirst" | "componentFirst" => {
            let kind = if name == "extendsFirst" {
                "extends"
            } else {
                "includes"
            };
            for at in parts
                .first()
                .map(|at| strings(text, *at))
                .into_iter()
                .flatten()
            {
                link(kind, Some(at));
            }
        }
        "each" => {
            link("includes", plain(parts.first()));
            link("includes", plain(parts.get(3)));
        }
        "yield" | "stack" => {
            if let Some(at) = plain(parts.first()) {
                let name = text[at[0]..at[1]].to_owned();
                found.items.push((name, "slot", at));
            }
        }
        "props" => {
            let list = parts.first().filter(|at| text[at[0]..].starts_with('['));
            let list = list.and_then(|at| arguments(text, at[0]));
            for part in list.map(|at| self::parts(text, at)).unwrap_or_default() {
                let Some(name) = strings(text, part).next() else {
                    continue;
                };
                // `'color' => 'primary'` and `'color'` both start with the name.
                if name[0] == part[0] + 1 {
                    let name = text[name[0]..name[1]].to_owned();
                    found.items.push((name, "property", part));
                }
            }
        }
        "use" | "inject" => {
            let at = if name == "use" {
                parts.first()
            } else {
                parts.get(1)
            };
            let Some(at) = at else { return };
            let at = plain(Some(at)).unwrap_or(*at);
            let class = text[at[0]..at[1]].trim_end_matches("::class");
            if class.contains('\\')
                && class
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_\\".contains(c))
            {
                let at = [at[0], at[0] + class.len()];
                found
                    .imports
                    .push((class.trim_start_matches('\\').to_owned(), at));
            }
        }
        _ => {}
    }
}

/// A component such as `<x-filament::input.wrapper>` or `<x-alert>`.
fn component(name: &str, at: At, links: &mut Vec<Link>) {
    let (space, own) = match name.split_once("::") {
        Some((space, own)) => (format!("{space}::"), own),
        None => (String::new(), name),
    };
    let last = own.rsplit('.').next().unwrap_or(own);
    let mut names = vec![
        format!("{space}components.{own}"),
        format!("{space}components.{own}.index"),
        format!("{space}components.{own}.{last}"),
    ];
    let mut class = None;
    if space.is_empty() {
        let parts: Vec<String> = own.split('.').map(studly).collect();
        class = Some(format!("App\\View\\Components\\{}", parts.join("\\")));
    } else {
        names.push(format!("{space}{own}"));
    }
    links.push(Link {
        kind: "includes",
        names,
        class,
        written: format!("x-{name}"),
        at,
    });
}

fn studly(name: &str) -> String {
    let words = name.split(['-', '_']).map(|word| {
        let mut letters = word.chars();
        let first = letters.next().map(|c| c.to_uppercase().to_string());
        first.unwrap_or_default() + letters.as_str()
    });
    words.collect()
}

/// The classes that the `use` lines of a piece of PHP import.
fn uses(text: &str, place: At, imports: &mut Vec<(String, At)>) {
    let mut start = place[0];
    for line in text[place[0]..place[1]].split_inclusive('\n') {
        let from = start + line.len() - line.trim_start().len();
        start += line.len();
        let Some(rest) = text[from..].strip_prefix("use ") else {
            continue;
        };
        // The end is looked for in the whole piece, because a group may have several lines.
        let Some(end) = rest.find(';').filter(|end| from + 4 + end <= place[1]) else {
            continue;
        };
        let special = ["function ", "const "]
            .iter()
            .find(|s| rest.starts_with(**s));
        let skip = special.map_or(0, |s| s.len());
        let (prefix, list) = match rest[..end].find('{') {
            Some(open) => (rest[skip..open].trim(), open + 1),
            None => ("", skip),
        };
        let mut at = from + 4 + list;
        for item in rest[list..end].trim_end_matches('}').split(',') {
            let name = item.split_whitespace().next().unwrap_or_default();
            let begin = at + item.find(name).unwrap_or_default();
            at += item.len() + 1;
            let full = format!("{prefix}{name}");
            if !name.is_empty() && full.contains('\\') {
                let place = [begin, begin + name.len()];
                imports.push((full.trim_start_matches('\\').to_owned(), place));
            }
        }
    }
}

/// The place inside the bracket that opens at `open`. Brackets in a string do not count.
fn arguments(text: &str, open: usize) -> Option<At> {
    if !text[open..].starts_with(['(', '[']) {
        return None;
    }
    let mut depth = 0;
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in text[open..].char_indices() {
        if let Some(mark) = quote {
            if !escaped && c == mark {
                quote = None;
            }
            escaped = c == '\\' && !escaped;
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some([open + 1, open + i]);
        }
    }
    None
}

/// The parts between the commas of a list, without the spaces around them.
fn parts(text: &str, place: At) -> Vec<At> {
    let mut found = Vec::new();
    let mut start = place[0];
    let mut i = place[0];
    let mut add = |start: usize, end: usize| {
        let part = &text[start..end];
        let from = start + part.len() - part.trim_start().len();
        if !part.trim().is_empty() {
            found.push([from, from + part.trim().len()]);
        }
    };
    while i < place[1] {
        match text.as_bytes()[i] {
            b'(' | b'[' => i = arguments(text, i).map_or(place[1], |at| at[1]),
            b'\'' | b'"' => {
                let string = strings(text, [i, place[1]]).next();
                i = string.map_or(place[1], |at| at[1]);
            }
            b',' => {
                add(start, i);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    add(start, place[1]);
    found
}

/// The place of every string in a piece of PHP, without its quotes.
fn strings(text: &str, place: At) -> impl Iterator<Item = At> + '_ {
    let mut i = place[0];
    std::iter::from_fn(move || {
        let open = i + text.get(i..place[1])?.find(['\'', '"'])?;
        let mark = text.as_bytes()[open];
        let mut end = open + 1;
        while end < place[1] && text.as_bytes()[end] != mark {
            end += 1 + usize::from(text.as_bytes()[end] == b'\\');
        }
        i = end + 1;
        (end < place[1]).then_some([open + 1, end])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"@extends('layouts.app', ['a' => 1])
@use('App\Models\User')
@use(App\Enums\Kind)
{{-- @include('no') --}}
@props([
    'color' => fn ($x) => [1, 'no'],
    'size',
])
@php
    use App\{One, Two as Deux};
    use function App\help;
@endphp
<?php use App\Three; ?>
<x-slot:header>me@include.com @@include('no')</x-slot:header>
<x-filament::input.wrapper :valid="$a > 1">{{ "<x-no />" }}</x-filament::input.wrapper>
<x-user-card.top />
@includeWhen(f('no', ")"), 'parts/é', ['x' => 'no'])
@if (view()->exists('no')) @includeFirst(['one', "two"]) @endif
@yield('content', 'no')
@inject('m', 'App\Metrics')
@verbatim <x-no/> @endverbatim
@each('row', $rows, 'row', 'empty') @include("no.$x")"#;

    fn cut(at: At) -> &'static str {
        &FILE[at[0]..at[1]]
    }

    #[test]
    fn links_imports_and_what_a_template_declares_are_found() {
        let found = read(FILE);
        let links: Vec<(&str, &str, &str)> = found
            .links
            .iter()
            .map(|l| (l.kind, l.names[0].as_str(), cut(l.at)))
            .collect();
        assert_eq!(
            links,
            [
                ("extends", "layouts.app", "layouts.app"),
                (
                    "includes",
                    "filament::components.input.wrapper",
                    "x-filament::input.wrapper"
                ),
                ("includes", "components.user-card.top", "x-user-card.top"),
                ("includes", "parts.é", "parts/é"),
                ("includes", "one", "one"),
                ("includes", "two", "two"),
                ("includes", "row", "row"),
                ("includes", "empty", "empty"),
            ]
        );
        assert_eq!(
            found.links[2].class.as_deref(),
            Some("App\\View\\Components\\UserCard\\Top")
        );
        let items: Vec<(&str, &str, &str)> = found
            .items
            .iter()
            .map(|(name, kind, at)| (name.as_str(), *kind, cut(*at)))
            .collect();
        assert_eq!(
            items,
            [
                ("color", "property", "'color' => fn ($x) => [1, 'no']"),
                ("size", "property", "'size'"),
                ("content", "slot", "content"),
            ]
        );
        let imports: Vec<(&str, &str)> = found
            .imports
            .iter()
            .map(|(name, at)| (name.as_str(), cut(*at)))
            .collect();
        assert_eq!(
            imports,
            [
                ("App\\Models\\User", "App\\Models\\User"),
                ("App\\Enums\\Kind", "App\\Enums\\Kind"),
                ("App\\One", "One"),
                ("App\\Two", "Two"),
                ("App\\help", "App\\help"),
                ("App\\Three", "App\\Three"),
                ("App\\Metrics", "App\\Metrics"),
            ]
        );
    }

    #[test]
    fn a_template_has_the_name_that_its_package_registers() {
        let mut spaces = Spaces::default();
        spaces.add(
            "r",
            "a/src/P.php",
            "$this->loadViewsFrom(__DIR__.'/../views', 'mine');",
        );
        spaces.add("r", "b/src/P.php", "$p->name('ours')->hasViews();");
        let names = |path: &str| spaces.names("r", path);
        assert_eq!(names("a/views/x/y.blade.php"), ["mine::x.y"]);
        assert_eq!(names("b/resources/views/z.blade.php"), ["ours::z"]);
        assert_eq!(names("resources/views/app.blade.php"), ["app"]);
        assert_eq!(names("c/app/resources/views/p/q.blade.php"), ["p.q"]);
        assert!(names("other/x.blade.php").is_empty() && names("a/views/x.php").is_empty());
    }

    #[test]
    fn unfinished_templates_are_read_as_far_as_they_go() {
        for text in [
            "@include('a",
            "@props(['a' => ",
            "<x-",
            "{{ 'é",
            "@",
            "@php use A\\B",
            "@use()",
            "@include('\\",
        ] {
            let _ = read(text);
        }
    }
}
