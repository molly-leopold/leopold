//! Reads the sections, links, code and names of one page of reStructuredText, as Python projects write
//! their documentation. The marks are those of Sphinx, such as ``:class:`flask.Flask` ``.

use std::collections::{BTreeMap, HashMap};

use crate::code::{Language, Path};
use crate::markdown::{join, sections, Code, Heading, Page};
use crate::text::At;

/// What a mark leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ref {
    /// Another page, by its path without an end. One with `/` in front starts from the top folder.
    Page(String),
    /// A file, by its path.
    File(String),
    /// A place that some page gives a name.
    Label(String),
    /// Something in the code. The first of these full names that there is counts.
    Name(Vec<Path>),
    /// The same, for what this page describes.
    Item(Vec<Path>),
    /// The same, and else what some page describes under a name with this end.
    End(Vec<Path>),
}

/// The folders that hold the `conf.py` of Sphinx, and if their pages end in `.txt`.
#[derive(Debug, Default)]
pub struct Roots(BTreeMap<(String, String), bool>);

impl Roots {
    /// Takes the source, path and bytes of every file.
    pub fn new<'f>(files: impl Iterator<Item = (&'f str, &'f str, &'f [u8])>) -> Self {
        let mut roots = BTreeMap::new();
        for (repo, path, bytes) in files {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            if name == "conf.py" {
                let text = String::from_utf8_lossy(bytes);
                let line = text.lines().find(|l| l.starts_with("source_suffix"));
                let plain = line.is_some_and(|line| line.contains(".txt"));
                roots.insert((repo.to_owned(), folder.to_owned()), plain);
            }
        }
        Self(roots)
    }

    /// The nearest folder around a file that holds a `conf.py`.
    fn around(&self, repo: &str, path: &str) -> Option<(&str, bool)> {
        let mut folder = path;
        while !folder.is_empty() {
            folder = folder.rsplit_once('/').map_or("", |(folder, _)| folder);
            let key = (repo.to_owned(), folder.to_owned());
            if let Some(((_, folder), plain)) = self.0.get_key_value(&key) {
                return Some((folder, *plain));
            }
        }
        None
    }

    /// The top folder of the documentation that a page is in.
    pub fn top(&self, repo: &str, path: &str) -> &str {
        self.around(repo, path).map_or("", |(folder, _)| folder)
    }

    /// True when a file is a page of reStructuredText.
    pub fn is_page(&self, repo: &str, path: &str) -> bool {
        match path.rsplit('.').next().unwrap_or_default() {
            "rst" | "rest" => true,
            "txt" => self.around(repo, path).is_some_and(|(_, plain)| plain),
            _ => false,
        }
    }
}

/// The paths that a [`Ref::Page`] or [`Ref::File`] may have, in a page with this path.
pub fn places(top: &str, path: &str, to: &Ref) -> Vec<String> {
    let (Ref::Page(name) | Ref::File(name)) = to else {
        return Vec::new();
    };
    let from = match name.starts_with('/') {
        true => top,
        false => path.rsplit_once('/').map_or("", |(folder, _)| folder),
    };
    let whole = join(from, name);
    match to {
        Ref::Page(_) => ["rst", "txt", "md"]
            .map(|end| format!("{whole}.{end}"))
            .into(),
        _ => vec![whole],
    }
}

/// What the pages describe, by the last part of its name.
#[derive(Debug, Default)]
pub struct Described(HashMap<String, Vec<(Path, String)>>);

impl Described {
    /// Takes the names that each item may have, and its ID.
    pub fn new<'p>(found: impl Iterator<Item = (&'p Vec<Path>, String)>) -> Self {
        let mut all: HashMap<String, Vec<(Path, String)>> = HashMap::new();
        for (tries, id) in found {
            if let Some((full, last)) = tries.first().and_then(|t| Some((t, t.last()?))) {
                let same = all.entry(last.clone()).or_default();
                same.push((full.clone(), id));
            }
        }
        Self(all)
    }

    /// The one item whose name ends in these parts. When there are several, none is certain.
    #[must_use]
    pub fn find(&self, end: &Path) -> Option<String> {
        let mut found = self.0.get(end.last()?)?.iter();
        let mut found = found.by_ref().filter(|(full, _)| full.ends_with(end));
        let (_, id) = found.next()?;
        found.all(|(_, other)| other == id).then(|| id.clone())
    }
}

/// Directives whose content is not text.
const SILENT: [&str; 14] = [
    "csv-table",
    "digraph",
    "grammar-snippet",
    "graphviz",
    "highlight",
    "image",
    "index",
    "math",
    "meta",
    "productionlist",
    "raw",
    "testcleanup",
    "testoutput",
    "testsetup",
];

const BLOCKS: [&str; 8] = [
    "code",
    "code-block",
    "console",
    "doctest",
    "ipython",
    "parsed-literal",
    "sourcecode",
    "testcode",
];

/// Roles that name something in the code of Python.
const ROLES: [&str; 11] = [
    "attr", "class", "const", "data", "deco", "exc", "func", "meth", "mod", "obj", "type",
];

/// Directives that describe something in the code.
fn is_object(name: &str) -> bool {
    let name = name.strip_prefix("auto").unwrap_or(name);
    matches!(
        name,
        "attribute"
            | "class"
            | "classmethod"
            | "coroutinefunction"
            | "coroutinemethod"
            | "data"
            | "decorator"
            | "decoratormethod"
            | "exception"
            | "function"
            | "method"
            | "property"
            | "staticmethod"
            | "type"
    )
}

/// One line, without its end.
#[derive(Clone, Copy)]
struct Line<'t> {
    at: usize,
    text: &'t str,
    /// The number of spaces in front.
    indent: usize,
}

impl Line<'_> {
    fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    fn end(&self) -> usize {
        self.at + self.text.len()
    }

    /// The mark that underlines a title, when the line is nothing else.
    fn rule(&self) -> Option<char> {
        let text = self.text.trim_end();
        let first = text.chars().next().filter(char::is_ascii_punctuation)?;
        (text.len() > 1 && text.chars().all(|c| c == first)).then_some(first)
    }
}

/// `name` and the rest of a line such as `.. name:: rest`.
fn directive<'t>(line: &Line<'t>) -> Option<(&'t str, &'t str)> {
    let (name, rest) = line
        .text
        .trim_start()
        .strip_prefix(".. ")?
        .split_once("::")?;
    let fits = |c: char| c.is_alphanumeric() || "-_:+.".contains(c);
    let name = name.trim();
    (!name.is_empty() && name.chars().all(fits)).then(|| (name, rest.trim()))
}

fn part_of(whole: &str, part: &str) -> usize {
    part.as_ptr() as usize - whole.as_ptr() as usize
}

struct Reader<'t> {
    text: &'t str,
    lines: Vec<Line<'t>>,
    page: Page,
    headings: Vec<Heading>,
    /// The signs of titles, in the order of their levels.
    levels: Vec<(char, bool)>,
    module: Path,
    /// The classes and functions around a line, each with how far in it stands.
    around: Vec<(usize, Path)>,
    /// Addresses by name, from lines such as `.. _name: https://example.com`.
    addresses: HashMap<String, String>,
    /// Names in the text that such a line, or a title, explains.
    named: Vec<(String, At)>,
}

#[must_use]
pub fn read(text: &str) -> Page {
    let mut at = 0;
    let lines = text.split_inclusive('\n').map(|whole| {
        let line = whole.trim_end_matches(['\n', '\r']);
        let indent = line.len() - line.trim_start().len();
        let start = at;
        at += whole.len();
        Line {
            at: start,
            text: line,
            indent,
        }
    });
    let mut reader = Reader {
        text,
        lines: lines.collect(),
        page: Page::default(),
        headings: Vec::new(),
        levels: Vec::new(),
        module: Path::new(),
        around: Vec::new(),
        addresses: HashMap::new(),
        named: Vec::new(),
    };
    let mut next = 0;
    while next < reader.lines.len() {
        next = reader.part(next).max(next + 1);
    }
    let mut page = reader.page;
    sections(text, &reader.headings, &mut page);
    for (name, at) in reader.named {
        let anchor = slug(&name);
        if let Some(address) = reader.addresses.get(&plain_label(&name)) {
            page.links.push((address.clone(), at));
        } else if page.anchors.contains_key(&anchor) {
            page.links.push((format!("#{anchor}"), at));
        }
    }
    page.links.sort_by_key(|(_, at)| *at);
    page
}

/// The name that the tools give to a title in the address of a page.
fn slug(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_end_matches('-');
    let name = if name.is_empty() { "section" } else { name };
    name.to_owned()
}

/// A label as it is compared: in small letters and with single spaces.
fn plain_label(label: &str) -> String {
    let words: Vec<&str> = label.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// The words of a title without its marks.
fn words(title: &str) -> String {
    let mut found = String::new();
    for (i, part) in title.split('`').enumerate() {
        if i % 2 == 1 {
            let part = part.rsplit_once('<').map_or(part, |(words, _)| words);
            found.push_str(part.trim_start_matches(['!', '~']));
            continue;
        }
        let role = part
            .strip_suffix(':')
            .and_then(|p| p.rfind(':').map(|at| &p[..at]));
        let role = role.filter(|before| before.is_empty() || before.ends_with([' ', '(']));
        found.push_str(role.unwrap_or(part));
    }
    found.trim().to_owned()
}

impl<'t> Reader<'t> {
    /// Reads what starts at a line, and gives the line after it.
    fn part(&mut self, i: usize) -> usize {
        let line = self.lines[i];
        if line.is_blank() {
            return i + 1;
        }
        self.around.retain(|(indent, _)| *indent < line.indent);
        if let Some(next) = self.title(i) {
            return next;
        }
        let words = line.text.trim_start();
        if words.starts_with(">>> ") {
            return self.prompts(i);
        }
        if words == ".." || words.starts_with(".. ") {
            return self.marked(i);
        }
        self.paragraph(i, line.at, line.indent)
    }

    fn title(&mut self, i: usize) -> Option<usize> {
        let line = self.lines[i];
        let under = |n: usize| self.lines.get(n).and_then(Line::rule);
        let (title, sign, over) = match line.rule() {
            Some(sign) if line.indent == 0 => {
                let title = self.lines.get(i + 1).filter(|l| !l.is_blank())?;
                (*title, (under(i + 2)? == sign).then_some(sign)?, true)
            }
            Some(_) => return None,
            None => (line, under(i + 1)?, false),
        };
        let rule = self.lines[if over { i } else { i + 1 }].text.trim_end();
        let width = title.text.trim().chars().count();
        if (!over && title.indent > 0) || rule.len() < width.min(4) {
            return None;
        }
        let level = (sign, over);
        let level = self
            .levels
            .iter()
            .position(|l| *l == level)
            .unwrap_or_else(|| {
                self.levels.push(level);
                self.levels.len() - 1
            });
        // The names that stand directly before a title belong to it.
        let mut start = i;
        let mut before = i;
        while before > 0 {
            before -= 1;
            let line = &self.lines[before];
            if line.text.starts_with(".. _") && line.text.trim_end().ends_with(':') {
                start = before;
            } else if !line.is_blank() {
                break;
            }
        }
        let name = words(title.text);
        self.headings.push(Heading {
            level,
            start: self.lines[start].at,
            anchor: Some(slug(&name)),
            text: name,
        });
        self.scan([title.at, title.end()]);
        Some(i + if over { 3 } else { 2 })
    }

    /// The line after everything that stands further in than `indent`.
    fn after(&self, mut i: usize, indent: usize) -> usize {
        let mut end = i;
        while let Some(line) = self.lines.get(i) {
            if !line.is_blank() {
                if line.indent <= indent {
                    break;
                }
                end = i + 1;
            }
            i += 1;
        }
        end
    }

    /// Notes a block of code between two lines.
    fn block(&mut self, mut from: usize, to: usize, code: Code) {
        while from < to && self.lines[from].is_blank() {
            from += 1;
        }
        if from < to {
            let prompt = self.lines[from].text.trim_start().starts_with(">>>");
            let code = if prompt {
                Code::In(Language::Python)
            } else {
                code
            };
            let at = [self.lines[from].at, self.lines[to - 1].end()];
            self.page.code.push((code, at));
        }
    }

    /// Code as typed in Python itself. Examples that follow each other are one.
    fn prompts(&mut self, i: usize) -> usize {
        let indent = self.lines[i].indent;
        let mut end = i;
        let mut next = i;
        while let Some(line) = self.lines.get(next) {
            if line.is_blank() {
                let after = self.lines[next..].iter().find(|l| !l.is_blank());
                let more = |l: &Line| l.indent == indent && l.text.trim_start().starts_with(">>> ");
                if !after.is_some_and(more) {
                    break;
                }
            } else if line.indent < indent {
                break;
            } else {
                end = next + 1;
            }
            next += 1;
        }
        self.block(i, end, Code::In(Language::Python));
        end
    }

    /// Reads a line that starts with two dots.
    fn marked(&mut self, i: usize) -> usize {
        let line = self.lines[i];
        let rest = line.text.trim_start()[2..].trim_start();
        if let Some(label) = rest.strip_prefix('_') {
            let (label, address) = match label.strip_prefix('`').and_then(|l| l.split_once("`:")) {
                Some(found) => found,
                None => label
                    .split_once(": ")
                    .unwrap_or((label.trim_end().trim_end_matches(':'), "")),
            };
            let label = plain_label(label);
            if address.trim().is_empty() {
                self.page.labels.entry(label).or_insert(line.at);
            } else {
                self.addresses.insert(label, address.trim().to_owned());
            }
            return i + 1;
        }
        // `.. |name| image:: x` and footnotes have text. What is left is a comment.
        if rest.starts_with('[') {
            return self.paragraph(i, line.at, line.indent);
        }
        let Some((name, given)) = directive(&line) else {
            return self.after(i + 1, line.indent);
        };
        let name = name.strip_prefix("py:").unwrap_or(name);
        let end = self.after(i + 1, line.indent);
        // The lines directly below are options, such as `:members:`.
        let mut body = i + 1;
        while body < end && self.lines[body].text.trim_start().starts_with(':') {
            body += 1;
        }
        let given_at = [line.at + part_of(line.text, given), line.end()];
        if BLOCKS.contains(&name) {
            let code = match (name, given) {
                ("doctest" | "testcode" | "ipython", _) => Some(Code::In(Language::Python)),
                ("console", _) => None,
                (_, "pycon" | "pycon3" | "python-console" | "default") => {
                    Some(Code::In(Language::Python))
                }
                _ => Code::of_label(given),
            };
            if let Some(code) = code {
                self.block(body, end, code);
            }
            return end;
        }
        if SILENT.contains(&name) {
            return end;
        }
        match name {
            "module" | "currentmodule" | "automodule" => {
                self.module = given.split('.').map(str::to_owned).collect();
                if given == "None" {
                    self.module.clear();
                } else if name != "currentmodule" {
                    self.refer(Ref::Name(vec![self.module.clone()]), given_at);
                }
                return body;
            }
            "include" | "literalinclude" => {
                self.refer(Ref::File(given.to_owned()), given_at);
                return end;
            }
            "toctree" => {
                for n in body..end {
                    self.entry(n);
                }
                return end;
            }
            _ if is_object(name) => return self.object(i, given),
            _ => {}
        }
        if given.is_empty() {
            return body;
        }
        self.paragraph(i, given_at[0], line.indent)
    }

    /// A line in a list of pages: `path` or `Title <path>`.
    fn entry(&mut self, n: usize) {
        let line = self.lines[n];
        let words = line.text.trim();
        let path = words
            .strip_suffix('>')
            .and_then(|w| w.rsplit_once('<'))
            .map_or(words, |(_, path)| path);
        let at = line.at + part_of(line.text, path);
        if path.contains("://") {
            self.page
                .links
                .push((path.to_owned(), [at, at + path.len()]));
        } else if !path.is_empty() && path != "self" && !path.contains('*') {
            self.refer(page(path), [at, at + path.len()]);
        }
    }

    /// Reads a directive that describes a class, a function or a member, and all its signatures.
    fn object(&mut self, i: usize, given: &'t str) -> usize {
        let indent = self.lines[i].indent;
        let mut scope = None;
        let mut next = i;
        loop {
            let signature = if next == i {
                given
            } else {
                self.lines[next].text.trim()
            };
            let at = self.lines[next].at + part_of(self.lines[next].text, signature);
            let mut name = signature;
            for word in ["async ", "abstractmethod ", "static ", "class "] {
                name = name.strip_prefix(word).unwrap_or(name).trim_start();
            }
            let at = at + part_of(signature, name);
            let end = name.find(|c: char| !(c.is_alphanumeric() || "_.".contains(c)));
            let name = name[..end.unwrap_or(name.len())].trim_end_matches('.');
            if !name.is_empty() {
                let tries = self.tries(name);
                // Without a class around it, the name starts from the module.
                let full = tries[0].clone();
                scope.get_or_insert(full);
                self.refer(Ref::Item(tries), [at, at + name.len()]);
            }
            let open = self.lines[next].text.trim_end().ends_with('\\');
            next += 1;
            while open
                && next < self.lines.len()
                && self.lines[next - 1].text.trim_end().ends_with('\\')
            {
                next += 1;
            }
            let more = self.lines.get(next);
            let more = more.filter(|l| !l.is_blank() && l.indent > indent);
            if more.is_none_or(|l| l.text.trim_start().starts_with(':')) {
                break;
            }
        }
        if let Some(scope) = scope {
            self.around.push((indent, scope));
        }
        next
    }

    /// The full names that a name may stand for at this place.
    fn tries(&self, name: &str) -> Vec<Path> {
        let parts: Path = name.split('.').map(str::to_owned).collect();
        let mut tries: Vec<Path> = Vec::new();
        for (_, scope) in self.around.iter().rev() {
            tries.push([&scope[..], &parts].concat());
        }
        if !self.module.is_empty() {
            tries.push([&self.module[..], &parts].concat());
        }
        tries.push(parts);
        tries
    }

    /// Reads lines of text up to the next empty one, and the code that follows a `::` at their end.
    fn paragraph(&mut self, i: usize, start: usize, indent: usize) -> usize {
        let mut next = i + 1;
        while let Some(line) = self.lines.get(next) {
            let marked = line.text.trim_start().starts_with(".. ");
            if line.is_blank() || (marked && directive(line).is_some()) {
                break;
            }
            next += 1;
        }
        let end = self.lines[next - 1].end();
        self.scan([start.min(end), end]);
        if !self.text[start.min(end)..end].trim_end().ends_with("::") {
            return next;
        }
        // The last line may stand further in, as in a list.
        let indent = if next - 1 > i {
            self.lines[next - 1].indent
        } else {
            indent
        };
        let after = self.after(next, indent);
        self.block(next, after, Code::Any);
        after.max(next)
    }

    fn refer(&mut self, to: Ref, at: At) {
        self.page.refs.push((to, at));
    }

    /// Finds the marks in a piece of text.
    fn scan(&mut self, [start, end]: At) {
        let all = self.text;
        let text = &all[start..end];
        let mut from = 0;
        while let Some(open) = text[from..].find('`').map(|n| from + n) {
            if text[open..].starts_with("``") {
                let Some(close) = text[open + 2..].find("``").map(|n| open + 2 + n) else {
                    return;
                };
                // A quotation mark of its own may stand at the end.
                let extra = text[close + 2..].chars().take_while(|c| *c == '`').count();
                from = close + 2 + extra;
                self.page
                    .code
                    .push((Code::Inline, [start + open, start + from]));
                continue;
            }
            let Some(close) = text[open + 1..].find('`').map(|n| open + 1 + n) else {
                return;
            };
            from = close + 1;
            let inner = [open + 1, close];
            let before = text[..open].strip_suffix(':');
            let role = before.and_then(|b| {
                let word = |c: char| c.is_alphanumeric() || "-_:".contains(c);
                let at = b
                    .rfind(|c: char| !word(c))
                    .map_or(0, |n| n + b[n..].chars().next().map_or(1, char::len_utf8));
                b[at..].strip_prefix(':')
            });
            if let Some(role) = role {
                self.role(role, inner.map(|n| n + start));
            } else if text[from..].starts_with('_') {
                let at = [start + open, start + from];
                let words = &text[inner[0]..inner[1]];
                match words.strip_suffix('>').and_then(|w| w.rsplit_once('<')) {
                    Some((_, name)) if name.ends_with('_') => {
                        let name = name.trim_end_matches('_').trim_matches('`');
                        self.named.push((name.to_owned(), at));
                    }
                    Some((_, address)) => {
                        let address: String = address.split_whitespace().collect();
                        self.page.links.push((address, at));
                    }
                    None => self.named.push((words.to_owned(), at)),
                }
            }
        }
    }

    fn role(&mut self, role: &str, [start, end]: At) {
        let role = role.strip_prefix("py:").unwrap_or(role);
        let all = self.text;
        let whole = &all[start..end];
        if whole.starts_with('!') {
            return;
        }
        // The mark may have words of its own: `words <target>`.
        let given = whole.strip_suffix('>').and_then(|w| w.rsplit_once('<'));
        let target = given.map_or(whole, |(_, target)| target).trim();
        let at = start + part_of(whole, target);
        let at = [at, at + target.len()];
        match role {
            "doc" => self.refer(page(target), at),
            "ref" | "numref" => self.refer(Ref::Label(plain_label(target)), at),
            _ if ROLES.contains(&role) => {
                let name = target.trim_start_matches(['~', '.', '@']);
                let from = at[1] - name.len();
                let name = name.split('(').next().unwrap_or_default();
                let fits = |c: char| c.is_alphanumeric() || "_.".contains(c);
                if !name.is_empty() && name.chars().all(fits) {
                    let tries = self.tries(name);
                    let end = target.trim_start_matches('~').starts_with('.');
                    let to = if end {
                        Ref::End(tries)
                    } else {
                        Ref::Name(tries)
                    };
                    self.refer(to, [from, from + name.len()]);
                }
            }
            _ => {}
        }
    }
}

fn page(path: &str) -> Ref {
    let ends = [".rst", ".txt", ".md"];
    let bare = ends.iter().find_map(|end| path.strip_suffix(end));
    Ref::Page(bare.unwrap_or(path).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"=====
 App
=====

.. currentmodule:: flask
.. _Flask site: https://example.com/flask

See :class:`~flask.Flask`, :meth:`the run
<Flask.run>`, ``app.run()`` and :doc:`/cli`. Not :class:`!Hidden` or :c:func:`x`.
The `Flask site`_, `docs <https://example.com/a>`_ and `More Things`_.

.. a comment with :class:`No`
   and ``more``

.. _some-label:

:mod:`!json` --- More Things
----------------------------

Use it::

    from flask import Flask

    app = Flask()

Then :ref:`this <Some-Label>`.

.. code-block:: python
   :caption: a.py

   import a

.. code-block:: text

   $ ls

.. class:: Flask(name)
           Flask()

   .. method:: run(x)
      :async:

      Like :attr:`debug`.

   .. note:: Text with ``x``

>>> import json
1

>>> json.dumps(1)

More Things
-----------

.. toctree::
   :maxdepth: 2

   install
   The API <ref/api>
"#;

    fn cut(at: At) -> &'static str {
        &PAGE[at[0]..at[1]]
    }

    #[test]
    fn finds_sections() {
        let page = read(PAGE);
        let found: Vec<_> = page
            .sections
            .iter()
            .map(|s| (s.name.as_str(), s.parent))
            .collect();
        assert_eq!(
            found,
            [
                ("app", None),
                ("json-more-things", Some(0)),
                ("more-things", Some(0))
            ]
        );
        assert!(cut(page.sections[1].at).starts_with(".. _some-label:"));
        assert_eq!(page.labels["some-label"], page.sections[1].at[0]);
    }

    #[test]
    fn finds_code() {
        let page = read(PAGE);
        let python = Code::In(Language::Python);
        let found: Vec<_> = page.code.iter().map(|(c, at)| (*c, cut(*at))).collect();
        assert_eq!(
            found,
            [
                (Code::Inline, "``app.run()``"),
                (
                    Code::Any,
                    "    from flask import Flask\n\n    app = Flask()"
                ),
                (python, "   import a"),
                (Code::Inline, "``x``"),
                (python, ">>> import json\n1\n\n>>> json.dumps(1)"),
            ]
        );
    }

    #[test]
    fn finds_links_and_names() {
        let page = read(PAGE);
        let links: Vec<_> = page.links.iter().map(|(to, _)| to.as_str()).collect();
        assert_eq!(
            links,
            [
                "https://example.com/flask",
                "https://example.com/a",
                "#more-things"
            ]
        );
        let names = |names: &[&str]| -> Vec<Path> {
            let split = |n: &&str| n.split('.').map(str::to_owned).collect();
            names.iter().map(split).collect()
        };
        let found: Vec<_> = page
            .refs
            .iter()
            .map(|(to, at)| (to.clone(), cut(*at)))
            .collect();
        assert_eq!(
            found,
            [
                (
                    Ref::Name(names(&["flask.flask.Flask", "flask.Flask"])),
                    "flask.Flask"
                ),
                (
                    Ref::Name(names(&["flask.Flask.run", "Flask.run"])),
                    "Flask.run"
                ),
                (Ref::Page("/cli".into()), "/cli"),
                (Ref::Label("some-label".into()), "Some-Label"),
                (Ref::Item(names(&["flask.Flask", "Flask"])), "Flask"),
                (Ref::Item(names(&["flask.Flask", "Flask"])), "Flask"),
                (
                    Ref::Item(names(&["flask.Flask.run", "flask.run", "run"])),
                    "run"
                ),
                (
                    Ref::Name(names(&[
                        "flask.Flask.run.debug",
                        "flask.Flask.debug",
                        "flask.debug",
                        "debug"
                    ])),
                    "debug"
                ),
                (Ref::Page("install".into()), "install"),
                (Ref::Page("ref/api".into()), "ref/api"),
            ]
        );
    }

    #[test]
    fn a_page_is_found_from_the_top_or_from_its_folder() {
        let conf = &b"x = 1\nsource_suffix = {\".txt\": \"restructuredtext\"}\n"[..];
        let files = [("r", "docs/conf.py", conf), ("r", "doc/conf.py", b"")];
        let roots = Roots::new(files.into_iter());
        assert!(roots.is_page("r", "docs/a/b.txt") && roots.is_page("r", "README.rst"));
        assert!(!roots.is_page("r", "doc/b.txt") && !roots.is_page("r", "LICENSE.txt"));
        let top = roots.top("r", "docs/a/b.txt");
        assert_eq!(places(top, "docs/a/b.txt", &page("/c"))[1], "docs/c.txt");
        assert_eq!(places(top, "docs/a/b.txt", &page("../c"))[0], "docs/c.rst");
    }

    #[test]
    fn unfinished_pages_are_read_as_far_as_they_go() {
        for end in (0..PAGE.len()).filter(|n| PAGE.is_char_boundary(*n)) {
            let _ = read(&PAGE[..end]);
        }
    }
}
