//! Reads Python. A module is a file, so a full name is the packages around the file, its name and the
//! name of the item, such as `flask.app.Flask.run`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::{
    children, field, fields, folder, folders, inside, place, Code, Item, Language, Link, Owner,
    Path, Target, Use,
};
use crate::text::At;

/// Classes that need no import.
const BUILTINS: [&str; 41] = [
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BytesWarning",
    "ConnectionError",
    "DeprecationWarning",
    "EOFError",
    "Exception",
    "ExceptionGroup",
    "FileExistsError",
    "FileNotFoundError",
    "FutureWarning",
    "IOError",
    "ImportError",
    "IndexError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "ModuleNotFoundError",
    "NotImplementedError",
    "OSError",
    "PermissionError",
    "RuntimeError",
    "RuntimeWarning",
    "StopIteration",
    "SyntaxError",
    "SystemExit",
    "TimeoutError",
    "TypeError",
    "UserWarning",
    "ValueError",
    "Warning",
    "bytes",
    "dict",
    "float",
    "frozenset",
    "int",
    "list",
    "object",
];
const MORE_BUILTINS: [&str; 5] = ["property", "set", "str", "tuple", "type"];

/// The folders of each source that are packages, which are those with an `__init__.py`.
#[derive(Debug, Default)]
pub struct Packages(HashSet<(String, String)>);

impl Packages {
    pub fn add_file(&mut self, repo: &str, path: &str) {
        if stem(path) == "__init__" {
            self.0.insert((repo.to_owned(), folder(path).to_owned()));
        }
    }

    /// The name of a file as a module, and the folder that holds its first package.
    fn module<'p>(&self, repo: &str, path: &'p str) -> (Path, &'p str) {
        // Python also takes a folder without the file, when it stands in a package.
        let mut around = folder(path);
        let has = |f: &&str| self.0.contains(&(repo.to_owned(), (*f).to_owned()));
        let top = folders(around).filter(|f| !f.is_empty()).filter(has).last();
        let mut parts = vec![stem(path).to_owned()];
        while top.is_some_and(|top| around.len() >= top.len()) {
            parts.push(inside(around, folder(around)).to_owned());
            around = folder(around);
        }
        parts.reverse();
        if parts.len() > 1 && parts.last().is_some_and(|p| p == "__init__") {
            parts.pop();
        }
        (parts, around)
    }
}

/// The text with `0;` for the `lazy` of `lazy import`, which Python 3.15 added and the parser does not
/// know. Spaces alone would change the block that the line is in.
pub fn readable(text: &str) -> Cow<'_, str> {
    if text.trim_start().starts_with(">>>") {
        return Cow::Owned(typed(text));
    }
    if !text.contains("lazy ") {
        return Cow::Borrowed(text);
    }
    let lines = text.split_inclusive('\n').map(|line| {
        let code = line.trim_start();
        let rest = code.strip_prefix("lazy ").map(str::trim_start);
        if rest.is_some_and(|r| r.starts_with("import ") || r.starts_with("from ")) {
            return Cow::Owned(line.replacen("lazy ", "0;   ", 1));
        }
        Cow::Borrowed(line)
    });
    Cow::Owned(lines.collect())
}

/// The code in an example as typed in Python itself. The prompts and the answers become spaces.
fn typed(text: &str) -> String {
    let mut found = String::new();
    for line in text.split_inclusive('\n') {
        let code = line.trim_start();
        let indent = line.len() - code.len();
        if code.starts_with(">>>") || code.starts_with("...") {
            found.push_str(&line[..indent]);
            found.push_str("   ");
            found.push_str(&code[3..]);
        } else {
            let blank = |b: u8| if b == b'\n' { '\n' } else { ' ' };
            found.extend(line.bytes().map(blank));
        }
    }
    found
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// True for names such as `__init__`, which Python itself gives a meaning.
pub fn is_special(name: &str) -> bool {
    name.len() > 4 && name.starts_with("__") && name.ends_with("__")
}

fn is_public(name: &str) -> bool {
    !name.starts_with('_') || is_special(name)
}

/// True for the files of tests and examples, which no other code uses.
fn is_closed(path: &str, module: &[String], around: &str) -> bool {
    let name = stem(path);
    let folders = folder(path);
    name == "conftest"
        || name == "setup"
        || name.starts_with("test_")
        || name.ends_with("_test")
        || module.first().is_some_and(|m| m == "test")
        || around.split('/').any(|part| part == "test")
        || folders.split('/').any(|part| {
            matches!(
                part,
                "tests" | "examples" | "scripts" | "docs" | "docs_src" | "Doc"
            )
        })
}

struct Reader<'t> {
    text: &'t str,
    module: Path,
    /// The package that a relative import starts from.
    package: Path,
    /// What each import is called in this file.
    imports: HashMap<String, Path>,
    declared: HashSet<&'t str>,
    /// What the file says that others may use, in `__all__`.
    all: HashSet<&'t str>,
    closed: bool,
    code: Code,
}

pub fn read(text: &str, root: Node, packages: &Packages, repo: &str, path: &str) -> Code {
    let (module, around) = packages.module(repo, path);
    let mut package = module.clone();
    if stem(path) != "__init__" {
        package.pop();
    }
    let mut reader = Reader {
        text,
        package,
        imports: HashMap::new(),
        declared: HashSet::new(),
        all: HashSet::new(),
        closed: is_closed(path, &module, around),
        code: Code::new(Language::Python, module.clone()),
        module,
    };
    reader.look(root);
    if let Some(doc) = reader.doc(root) {
        reader.code.links.extend(reader.doc_links(doc, None));
    }
    reader.body(root, None);
    reader.code
}

/// The blocks that stand in a statement and share its names, such as those of `if` and `try`.
fn blocks(node: Node<'_>) -> Vec<Node<'_>> {
    match node.kind() {
        "if_statement" | "elif_clause" | "else_clause" | "try_statement" | "except_clause"
        | "finally_clause" | "with_statement" | "for_statement" | "while_statement" => {
            children(node).into_iter().flat_map(|part| {
                if part.kind() == "block" {
                    vec![part]
                } else {
                    blocks(part)
                }
            })
        }
        _ => return Vec::new(),
    }
    .collect()
}

/// The names that a statement gives a value, each with the value.
fn assigned(node: Node<'_>) -> Vec<Node<'_>> {
    let first = children(node).first().copied();
    let Some(assignment) =
        first.filter(|n| node.kind() == "expression_statement" && n.kind() == "assignment")
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut next = Some(assignment);
    // `a = b = 1` holds another one on its right.
    while let Some(one) = next.filter(|n| n.kind() == "assignment") {
        if let Some(left) = field(one, "left") {
            match left.kind() {
                "identifier" => found.push(left),
                "pattern_list" | "tuple_pattern" => {
                    found.extend(children(left).iter().filter(|n| n.kind() == "identifier"));
                }
                _ => {}
            }
        }
        next = field(one, "right");
    }
    found
}

impl<'t> Reader<'t> {
    fn words(&self, node: Node) -> &'t str {
        &self.text[node.byte_range()]
    }

    /// Notes what a file imports and declares.
    fn look(&mut self, root: Node) {
        // The flag says that the names are those of the module, and not of a function or class.
        let mut waiting = vec![(root, true)];
        while let Some((node, outside)) = waiting.pop() {
            match node.kind() {
                "import_statement" | "import_from_statement" => {
                    self.import(node, outside);
                    continue;
                }
                "function_definition" | "class_definition" if outside => {
                    if let Some(name) = field(node, "name") {
                        self.declared.insert(self.words(name));
                    }
                }
                "type_alias_statement" if outside => {
                    if let Some(name) = self.alias(node) {
                        self.declared.insert(name);
                    }
                }
                "expression_statement" if outside => {
                    for name in assigned(node) {
                        self.declared.insert(self.words(name));
                    }
                    self.listed(node);
                }
                _ => {}
            }
            let outside =
                outside && !matches!(node.kind(), "function_definition" | "class_definition");
            waiting.extend(children(node).into_iter().rev().map(|n| (n, outside)));
        }
        self.code.links.sort_by_key(|l| l.at);
    }

    /// Reads `__all__ = [...]` and `__all__ += [...]`.
    fn listed(&mut self, node: Node) {
        let Some(change) = children(node).first().copied() else {
            return;
        };
        let (Some(left), Some(right)) = (field(change, "left"), field(change, "right")) else {
            return;
        };
        if self.words(left) == "__all__" {
            for name in children(right).iter().filter(|n| n.kind() == "string") {
                let name = self.words(*name).trim_matches(['\'', '"']);
                self.all.insert(name);
            }
        }
    }

    fn import(&mut self, node: Node, outside: bool) {
        let dotted = |words: &str| -> Path {
            let parts = words.split('.').map(str::trim);
            parts.filter(|p| !p.is_empty()).map(str::to_owned).collect()
        };
        let from = match field(node, "module_name") {
            None => Path::new(),
            Some(name) if name.kind() == "relative_import" => {
                let words = self.words(name);
                let up = words.chars().take_while(|c| *c == '.').count() - 1;
                let kept = self.package.len().saturating_sub(up);
                [&self.package[..kept], &dotted(words)[..]].concat()
            }
            Some(name) => dotted(self.words(name)),
        };
        let whole = node.kind() == "import_statement";
        for name in fields(node, "name") {
            let (name, new) = match name.kind() {
                "aliased_import" => match (field(name, "name"), field(name, "alias")) {
                    (Some(name), Some(new)) => (name, Some(self.words(new))),
                    _ => continue,
                },
                _ => (name, None),
            };
            let path = dotted(self.words(name));
            let to = [&from[..], &path[..]].concat();
            self.link(to.clone(), place(name));
            if !outside {
                continue;
            }
            // `import a.b` gives the name `a`.
            let (new, to) = match new {
                Some(new) => (new.to_owned(), to),
                None if whole => (path[0].clone(), path[..1].to_vec()),
                None => (path[0].clone(), to),
            };
            self.imports.insert(new.clone(), to.clone());
            self.bring(Some(new), to);
        }
        let all = children(node)
            .into_iter()
            .find(|n| n.kind() == "wildcard_import");
        if let (Some(_), Some(module)) = (all, field(node, "module_name")) {
            self.link(from.clone(), place(module));
            if outside {
                self.bring(None, from);
            }
        }
    }

    fn link(&mut self, to: Path, at: At) {
        // `from . import *` in a file outside a package leads nowhere.
        if !to.is_empty() {
            let to = Target::sure(to);
            self.code.links.push(Link {
                kind: "imports",
                to,
                at,
            });
        }
    }

    fn bring(&mut self, name: Option<String>, to: Path) {
        self.code.uses.push(Use {
            module: self.module.clone(),
            name,
            to,
            shared: true,
        });
    }

    fn own(&self, name: &str) -> Path {
        [&self.module[..], &[name.to_owned()]].concat()
    }

    /// What a name in this file stands for, with its members.
    fn resolve(&self, written: &str) -> Target {
        let mut parts = written.split('.').map(str::to_owned);
        let first = parts.next().unwrap_or_default();
        let rest: Path = parts.collect();
        let word = |p: &String| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_');
        if !word(&first) || !rest.iter().all(word) {
            return Target::default();
        }
        // What the file declares after an import, such as in `except ImportError`, stands in for it.
        if let Some(path) = self.imports.get(&first) {
            return Target::sure([&path[..], &rest].concat());
        }
        let own = [&self.own(&first)[..], &rest].concat();
        if self.declared.contains(first.as_str()) {
            return Target::sure(own);
        }
        let name = first.as_str();
        let built_in =
            rest.is_empty() && (BUILTINS.contains(&name) || MORE_BUILTINS.contains(&name));
        Target {
            // `import *` may bring it in.
            tries: vec![own],
            otherwise: built_in.then(|| vec!["builtins".to_owned(), first]),
        }
    }

    /// Reads the statements of a module, or of the class with the number `holder`.
    fn body(&mut self, body: Node, holder: Option<usize>) {
        let mut seen = HashSet::new();
        let mut waiting: Vec<Node> = children(body).into_iter().rev().collect();
        while let Some(node) = waiting.pop() {
            match node.kind() {
                "class_definition" | "function_definition" => {
                    self.definition(node, node, holder, &mut seen);
                }
                "decorated_definition" => {
                    if let Some(inner) = field(node, "definition") {
                        self.definition(inner, node, holder, &mut seen);
                    }
                }
                "type_alias_statement" => {
                    if let Some(name) = self.alias(node) {
                        self.add(name, "type", node, holder, Vec::new());
                    }
                }
                "expression_statement" => self.values(node, holder, &mut seen),
                _ => {
                    let inner = blocks(node).into_iter().flat_map(children);
                    waiting.extend(inner.collect::<Vec<_>>().into_iter().rev());
                }
            }
        }
    }

    fn alias(&self, node: Node) -> Option<&'t str> {
        let words = self.words(field(node, "left")?);
        words.split('[').next().map(str::trim)
    }

    fn values(&mut self, node: Node, holder: Option<usize>, seen: &mut HashSet<&'t str>) {
        for name in assigned(node) {
            let name = self.words(name);
            // Later values of the same name are changes to it.
            let imported = holder.is_none() && self.imports.contains_key(name);
            if name == "__all__" || name == "_" || imported || !seen.insert(name) {
                continue;
            }
            let upper =
                name.chars().any(char::is_uppercase) && !name.chars().any(char::is_lowercase);
            let kind = match holder {
                Some(number) if self.is_enum(number) && is_public(name) => "case",
                Some(_) => "property",
                None if upper => "constant",
                None => "variable",
            };
            self.add(name, kind, node, holder, Vec::new());
        }
    }

    fn is_enum(&self, number: usize) -> bool {
        self.code.items[number].links.iter().any(|link| {
            let base = link.to.otherwise.as_ref().and_then(|p| p.last());
            link.kind == "extends"
                && base.is_some_and(|b| {
                    matches!(
                        b.as_str(),
                        "Enum" | "IntEnum" | "StrEnum" | "Flag" | "IntFlag"
                    )
                })
        })
    }

    fn definition(
        &mut self,
        node: Node,
        whole: Node,
        holder: Option<usize>,
        seen: &mut HashSet<&'t str>,
    ) {
        let Some(name) = field(node, "name").map(|n| self.words(n)) else {
            return;
        };
        let decorators: Vec<&str> = children(whole)
            .into_iter()
            .filter(|n| n.kind() == "decorator")
            .map(|n| self.words(n).trim_start_matches('@').trim())
            .collect();
        let mark = |end: &str| {
            let last =
                |d: &&str| d.split('(').next().unwrap_or_default().rsplit('.').next() == Some(end);
            decorators.iter().any(last)
        };
        // A property that is read and written by two functions is one property.
        let again = ["setter", "deleter", "getter"].into_iter().any(mark);
        if again && seen.contains(name) {
            return;
        }
        let kind = match (node.kind(), holder) {
            ("class_definition", _) => "class",
            (_, Some(_)) if mark("property") || mark("cached_property") => "property",
            (_, Some(_)) => "method",
            _ => "function",
        };
        seen.insert(name);
        let mut links = Vec::new();
        for base in field(node, "superclasses")
            .map(children)
            .unwrap_or_default()
        {
            let base = match base.kind() {
                "subscript" => field(base, "value").unwrap_or(base),
                "identifier" | "attribute" => base,
                _ => continue,
            };
            let to = self.resolve(self.words(base));
            if to != Target::default() {
                links.push(Link {
                    kind: "extends",
                    to,
                    at: place(base),
                });
            }
        }
        let body = field(node, "body");
        if let Some(doc) = body.and_then(|b| self.doc(b)) {
            let class = match holder {
                _ if kind == "class" => Some(name),
                Some(number) => Some(self.code.items[number].name.as_str()),
                None => None,
            };
            links.extend(self.doc_links(doc, class));
        }
        let number = self.add(name, kind, whole, holder, links);
        if let Some(body) = body.filter(|_| kind == "class") {
            self.body(body, Some(number));
        }
    }

    fn add(
        &mut self,
        name: &str,
        kind: &'static str,
        whole: Node,
        holder: Option<usize>,
        links: Vec<Link>,
    ) -> usize {
        let public = is_public(name) || (holder.is_none() && self.all.contains(name));
        self.code.items.push(Item {
            name: name.to_owned(),
            kind,
            at: place(whole),
            public: public && !self.closed,
            owner: holder.map_or_else(|| Owner::Module(self.module.clone()), Owner::Item),
            links,
        });
        self.code.items.len() - 1
    }

    /// The text that describes a module, class or function, which is a string at its start.
    fn doc<'n>(&self, body: Node<'n>) -> Option<Node<'n>> {
        let first = children(body).into_iter().find(|n| n.kind() != "comment")?;
        let inner = children(first).first().copied()?;
        (first.kind() == "expression_statement" && inner.kind() == "string").then_some(inner)
    }

    /// The names in the marks that Sphinx reads, such as ``:class:`Flask` ``.
    fn doc_links(&self, doc: Node, class: Option<&str>) -> Vec<Link> {
        let text = self.words(doc);
        let mut links = Vec::new();
        for (at, _) in text.match_indices(":`") {
            let role = text[..at]
                .rsplit([':', ' ', '\n', '('])
                .next()
                .unwrap_or_default();
            if !matches!(
                role,
                "class" | "meth" | "func" | "attr" | "exc" | "data" | "mod" | "obj" | "const"
            ) {
                continue;
            }
            let from = at + 2;
            let Some(end) = text[from..].find('`') else {
                continue;
            };
            let whole = &text[from..from + end];
            // ``:class:`the app <flask.Flask>` `` has words of its own.
            let (skipped, name) = match whole.rfind('<') {
                Some(open) if whole.ends_with('>') => (open + 1, &whole[open + 1..whole.len() - 1]),
                _ => (0, whole),
            };
            let bare = name.trim_start_matches(['~', '!', '.']);
            let start = doc.start_byte() + from + skipped + name.len() - bare.len();
            let bare = bare.trim_end_matches("()");
            let parts: Path = bare.split('.').map(str::to_owned).collect();
            let mut tries = Vec::new();
            if let Some(class) = class {
                tries.push([&self.own(class)[..], &parts].concat());
            }
            tries.extend(self.resolve(bare).tries);
            tries.push(parts);
            links.push(Link {
                kind: "names",
                to: Target {
                    tries,
                    otherwise: None,
                },
                at: [start, start + bare.len()],
            });
        }
        links
    }
}

#[cfg(test)]
mod tests {
    use super::super::{read, Code, Language, Layout};

    const FILE: &str = r#""""The app. See :class:`App`."""
from __future__ import annotations
import os.path
import typing as t
from .globals import request as current, g
from . import cli
from ..other import *
from werkzeug.exceptions import HTTPException

try:
    import ujson as json
except ImportError:
    json = None

if t.TYPE_CHECKING:
    from .types import Body

__all__ = ["App", "_shown"]
LIMIT: int = 3
LIMIT = 4
a = b = 1
_shown = _hidden = 2
type Id = int

class App(Base[int], HTTPException, metaclass=Meta):
    """Runs. See :meth:`run` and :class:`the error <werkzeug.exceptions.HTTPException>`."""
    name: str = ""

    class Inner(ValueError): pass

    @property
    def size(self): return 1

    @size.setter
    def size(self, value): pass

    async def run(self) -> None:
        import socket
        self.x = 1

    def _stop(self): pass
    def __call__(self): pass

class Color(enum.Enum):
    RED = 1

@decorated
def make(): pass
"#;

    fn code(path: &str) -> Code {
        let files = ["src/pkg/__init__.py", "src/pkg/sub/__init__.py"];
        let layout = Layout::new(files.into_iter().map(|f| ("r", f, &b""[..])));
        read(Language::Python, "r", path, FILE, &layout).unwrap()
    }

    #[test]
    fn a_module_has_the_name_of_its_packages() {
        for (path, module) in [
            ("src/pkg/sub/app.py", "pkg.sub.app"),
            ("src/pkg/sub/__init__.py", "pkg.sub"),
            ("src/pkg/plain/app.py", "pkg.plain.app"),
            ("src/script.py", "script"),
        ] {
            assert_eq!(code(path).module.join("."), module);
        }
    }

    #[test]
    fn finds_what_a_file_declares() {
        let code = code("src/pkg/sub/app.py");
        assert!(code.gaps.is_empty());
        let all = code.items.iter();
        let items: Vec<_> = all.map(|i| (i.name.as_str(), i.kind, i.public)).collect();
        assert_eq!(
            items,
            [
                ("LIMIT", "constant", true),
                ("a", "variable", true),
                ("b", "variable", true),
                ("_shown", "variable", true),
                ("_hidden", "variable", false),
                ("Id", "type", true),
                ("App", "class", true),
                ("name", "property", true),
                ("Inner", "class", true),
                ("size", "property", true),
                ("run", "method", true),
                ("_stop", "method", false),
                ("__call__", "method", true),
                ("Color", "class", true),
                ("RED", "property", true),
                ("make", "function", true),
            ]
        );
        let make = code.items.last().unwrap().at;
        assert!(FILE[make[0]..make[1]].starts_with("@decorated"));
    }

    #[test]
    fn follows_imports() {
        let code = code("src/pkg/sub/app.py");
        let links = code.links.iter().filter(|l| l.kind == "imports");
        let to: Vec<String> = links
            .map(|l| l.to.otherwise.as_ref().unwrap().join("."))
            .collect();
        assert_eq!(
            to,
            [
                "os.path",
                "typing",
                "pkg.sub.globals.request",
                "pkg.sub.globals.g",
                "pkg.sub.cli",
                "pkg.other",
                "werkzeug.exceptions.HTTPException",
                "ujson",
                "pkg.sub.types.Body",
                "socket",
            ]
        );
        let uses = code.uses.iter();
        let uses: Vec<_> = uses.map(|u| (u.name.as_deref(), u.to.join("."))).collect();
        assert!(uses.contains(&(Some("os"), "os".into())));
        assert!(uses.contains(&(Some("current"), "pkg.sub.globals.request".into())));
        assert!(uses.contains(&(None, "pkg.other".into())));
        assert!(!uses.iter().any(|u| u.0 == Some("socket")));
    }

    #[test]
    fn reads_code_that_stands_further_in() {
        let text = "\n    from a import b\n\n    def c():\n        return b\n\n    class D(b):\n        x = 1\n\n    e = 1\n";
        let code = read(Language::Python, "r", "a.py", text, &Layout::default()).unwrap();
        assert!(code.gaps.is_empty(), "{:?}", code.gaps);
        let names: Vec<_> = code.items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["c", "D", "x", "e"]);
    }

    #[test]
    fn reads_what_is_typed_in_python() {
        let text = "  >>> from a import (\n  ...     b)\n  >>> b(1)\n  {'é': 2}\n\n  >>> def c():\n  ...     pass\n";
        let code = read(Language::Python, "r", "", text, &Layout::default()).unwrap();
        assert!(code.gaps.is_empty());
        assert_eq!(code.uses[0].to, ["a", "b"]);
        assert_eq!(code.items[0].name, "c");
    }

    #[test]
    fn reads_lazy_imports() {
        let text = "if a:\n    lazy import json\n    b = 1\nlazy from re import (\n  sub)\n";
        let code = read(Language::Python, "r", "a.py", text, &Layout::default()).unwrap();
        assert!(code.gaps.is_empty());
        assert_eq!(code.links.len(), 2);
        assert_eq!(&text[code.links[1].at[0]..code.links[1].at[1]], "sub");
    }

    #[test]
    fn finds_bases_and_names_in_descriptions() {
        let code = code("src/pkg/sub/app.py");
        let app = code.items.iter().find(|i| i.name == "App").unwrap();
        let links: Vec<_> = app
            .links
            .iter()
            .map(|l| (l.kind, l.to.tries[0].join("."), &FILE[l.at[0]..l.at[1]]))
            .collect();
        let error = "werkzeug.exceptions.HTTPException";
        assert_eq!(
            links,
            [
                ("extends", "pkg.sub.app.Base".into(), "Base"),
                ("extends", error.into(), "HTTPException"),
                ("names", "pkg.sub.app.App.run".into(), "run"),
                ("names", format!("pkg.sub.app.App.{error}"), error),
            ]
        );
        let inner = code.items.iter().find(|i| i.name == "Inner").unwrap();
        let to = inner.links[0].to.otherwise.as_ref().unwrap();
        assert_eq!(to.join("."), "builtins.ValueError");
        assert_eq!(&FILE[code.links[0].at[0]..code.links[0].at[1]], "os.path");
    }
}
