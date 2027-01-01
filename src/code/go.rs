//! Reads Go. A full name is the import path, the name and perhaps the member, such as
//! `net/http.Client.Do`.

use std::borrow::Cow;
use std::collections::HashMap;

use tree_sitter::Node;

use super::{
    children, field, fields, folder, folders, inside, place, Code, Item, Language, Link, Owner,
    Path, Target, Use,
};
use crate::text::At;

/// The names that every Go file knows, for types.
const BUILTIN: [&str; 23] = [
    "any",
    "bool",
    "byte",
    "comparable",
    "complex128",
    "complex64",
    "error",
    "float32",
    "float64",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "rune",
    "string",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
    "nil",
];

/// The modules of each source, by the folder that holds `go.mod`.
#[derive(Debug, Default)]
pub struct Modules(HashMap<(String, String), String>);

impl Modules {
    pub fn add(&mut self, repo: &str, folder: &str, text: &str) {
        let name = text.lines().find_map(|line| {
            let line = line.split("//").next().unwrap_or_default();
            let name = line.trim().strip_prefix("module")?;
            name.starts_with([' ', '\t', '"', '`'])
                .then(|| name.trim().trim_matches(['"', '`']).to_owned())
        });
        if let Some(name) = name {
            self.0.insert((repo.to_owned(), folder.to_owned()), name);
        }
    }

    /// The import path of a folder. Without a `go.mod` it is the path of the folder.
    fn import_path(&self, repo: &str, folder: &str) -> String {
        for around in folders(folder) {
            if let Some(name) = self.0.get(&(repo.to_owned(), around.to_owned())) {
                let rest = inside(folder, around);
                // The standard library has a module of its own, which its import paths leave out.
                return match (name.as_str(), rest) {
                    (_, "") => name.clone(),
                    ("std", _) => rest.to_owned(),
                    _ => format!("{name}/{rest}"),
                };
            }
        }
        folder.to_owned()
    }
}

/// Go passes over `testdata` and names that start with `_` or `.`.
pub fn is_read(path: &str) -> bool {
    path.split('/')
        .all(|part| part != "testdata" && !part.starts_with(['_', '.']))
}

/// The text without what the parser does not know yet, with every place the same. Since 1.27 a method
/// may have type parameters, such as `[T any]` in `func (c *C) Get[T any]()`, which become spaces. Since
/// 1.26 `new` also takes a value, as any other function does, so it gets the name of one.
pub fn readable(text: &str) -> Cow<'_, str> {
    let mut bytes = Cow::Borrowed(text.as_bytes());
    for (line, _) in text.match_indices("func (") {
        if line > 0 && !text[..line].ends_with('\n') {
            continue;
        }
        let receiver = line + "func ".len();
        let Some(end) = closing(&text[receiver..]) else {
            continue;
        };
        let list = text[receiver + end..]
            .trim_start_matches(|c: char| c == ' ' || c == '_' || c.is_alphanumeric());
        if let (true, Some(end)) = (list.starts_with('['), closing(list)) {
            let start = text.len() - list.len();
            for byte in &mut bytes.to_mut()[start..start + end] {
                if *byte != b'\n' {
                    *byte = b' ';
                }
            }
        }
    }
    for (start, _) in text.match_indices("new(") {
        let given = closing(&text[start + 3..]).map_or("", |n| &text[start + 4..start + 2 + n]);
        let starts = |parts: &[&str]| parts.iter().any(|p| given.starts_with(p));
        // The real `new` is given a type, unless a value such as `[]int{1}` starts with one.
        let literal = starts(&["[", "map[", "func("])
            && given.ends_with('}')
            && given
                .match_indices('{')
                .find(|(i, _)| closing(&given[*i..]) == Some(given.len() - i))
                .is_some_and(|(i, _)| {
                    let before = given[..i].trim_end();
                    !before.ends_with("struct") && !before.ends_with("interface")
                });
        let typed = starts(&["[", "*", "map[", "func(", "chan ", "chan<", "<-"])
            || starts(&["struct{", "struct {", "interface{", "interface {"]);
        let longer = |c: char| c == '_' || c == '.' || c.is_alphanumeric();
        if (literal || !typed) && !text[..start].ends_with(longer) {
            bytes.to_mut()[start..start + 3].copy_from_slice(b"neu");
        }
    }
    match bytes {
        Cow::Borrowed(_) => Cow::Borrowed(text),
        Cow::Owned(bytes) => String::from_utf8(bytes).map_or(Cow::Borrowed(text), Cow::Owned),
    }
}

/// The place after the bracket that closes the one a text starts with.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(i + 1);
        }
    }
    None
}

struct Reader<'t> {
    text: &'t str,
    package: String,
    /// What each import is called in this file, and its path.
    imports: HashMap<String, String>,
    dot: bool,
    /// True when no other module can import the package.
    closed: bool,
    code: Code,
}

pub fn read(text: &str, root: Node, modules: &Modules, repo: &str, path: &str) -> Code {
    let short = children(root)
        .into_iter()
        .find(|n| n.kind() == "package_clause")
        .and_then(|n| children(n).into_iter().next())
        .map_or("", |n| &text[n.byte_range()]);
    let test = path.ends_with("_test.go");
    let mut package = modules.import_path(repo, folder(path));
    if package.is_empty() {
        short.clone_into(&mut package);
    } else if test && short.ends_with("_test") {
        package += "_test";
    }
    let closed = test
        || short == "main"
        || package
            .split('/')
            .any(|p| matches!(p, "internal" | "vendor"));
    let mut reader = Reader {
        text,
        imports: HashMap::new(),
        dot: false,
        closed,
        code: Code {
            language: Language::Go,
            module: vec![package.clone()],
            short: short.to_owned(),
            items: Vec::new(),
            links: Vec::new(),
            uses: Vec::new(),
            gaps: Vec::new(),
        },
        package,
    };
    reader.file(root);
    reader.code
}

/// What an import is called when the file gives it no name: the last part that is not a version.
fn default_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or_default();
    let version = |p: &str| {
        p.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    if version(last) {
        return parts.next().unwrap_or(last);
    }
    match last.rsplit_once('.') {
        Some((name, end)) if version(end) => name,
        _ => last,
    }
}

fn exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

impl<'t> Reader<'t> {
    fn words(&self, node: Node) -> &'t str {
        &self.text[node.byte_range()]
    }

    fn file(&mut self, root: Node) {
        let parts = children(root);
        for node in parts.iter().filter(|n| n.kind() == "import_declaration") {
            let mut specs = children(*node);
            if let Some(list) = specs.iter().find(|n| n.kind() == "import_spec_list") {
                specs = children(*list);
            }
            for spec in specs.into_iter().filter(|n| n.kind() == "import_spec") {
                self.import(spec);
            }
        }
        for node in parts {
            match node.kind() {
                "package_clause" => {
                    let links = self.comment_links(node);
                    self.code.links.extend(links);
                }
                "function_declaration" => {
                    let owner = Owner::Module(self.code.module.clone());
                    self.declare(node, node, "function", owner);
                }
                "method_declaration" => {
                    if let Some(name) = self.receiver(node) {
                        let path = self.local(name);
                        let owner = Owner::Type(Target::sure(path));
                        self.declare(node, node, "method", owner);
                    }
                }
                "type_declaration" | "const_declaration" | "var_declaration" => {
                    self.declaration(node);
                }
                _ => {}
            }
        }
    }

    fn import(&mut self, spec: Node) {
        let Some(path) = field(spec, "path") else {
            return;
        };
        let to = self.words(path).trim_matches(['"', '`']).to_owned();
        if to.is_empty() {
            return;
        }
        self.code.links.push(Link {
            kind: "imports",
            to: Target::sure(vec![to.clone()]),
            at: place(path),
        });
        let name = field(spec, "name").map_or(default_name(&to), |n| self.words(n));
        match name {
            "_" => return,
            "." => self.dot = true,
            _ => {
                self.imports.insert(name.to_owned(), to.clone());
            }
        }
        self.code.uses.push(Use {
            module: self.code.module.clone(),
            name: (name != ".").then(|| name.to_owned()),
            to: vec![to],
        });
    }

    fn local(&self, name: &str) -> Path {
        vec![self.package.clone(), name.to_owned()]
    }

    /// The type that a method belongs to, without its `*` and type parameters.
    fn receiver(&self, node: Node) -> Option<&'t str> {
        let list = children(field(node, "receiver")?);
        let mut of = field(*list.first()?, "type")?;
        loop {
            match of.kind() {
                "type_identifier" => return Some(self.words(of)),
                "generic_type" => of = field(of, "type")?,
                "pointer_type" | "parenthesized_type" => of = *children(of).first()?,
                _ => return None,
            }
        }
    }

    /// Adds an item for each name of a node. `whole` is the part of the file that belongs to it.
    fn declare(&mut self, node: Node, whole: Node, kind: &'static str, owner: Owner) {
        let Some(name) = field(node, "name") else {
            return;
        };
        self.add(name, whole, kind, owner);
    }

    fn add(&mut self, name: Node, whole: Node, kind: &'static str, owner: Owner) -> Option<usize> {
        let word = self.words(name);
        if word == "_" {
            return None;
        }
        let links = self.comment_links(whole);
        self.code.items.push(Item {
            name: word.to_owned(),
            kind,
            at: [self.comment(whole), whole.end_byte()],
            public: exported(word) && !self.closed,
            owner,
            links,
        });
        Some(self.code.items.len() - 1)
    }

    fn declaration(&mut self, node: Node) {
        let mut specs = children(node);
        if let Some(list) = specs.iter().find(|n| n.kind() == "var_spec_list") {
            specs = children(*list);
        }
        specs.retain(|n| n.kind() != "comment");
        // A group in brackets gives each of its parts a comment of its own.
        let group = self.words(node).trim_end().ends_with(')') && children(node).len() != 1
            || node.child(1).is_some_and(|n| n.kind() == "(")
            || children(node).iter().any(|n| n.kind() == "var_spec_list");
        for spec in specs {
            let whole = if group { spec } else { node };
            let owner = || Owner::Module(self.code.module.clone());
            match spec.kind() {
                "const_spec" | "var_spec" => {
                    let kind = if spec.kind() == "const_spec" {
                        "constant"
                    } else {
                        "variable"
                    };
                    let names: Vec<Node> = fields(spec, "name");
                    for name in &names {
                        let whole = if names.len() == 1 { whole } else { *name };
                        let owner = Owner::Module(self.code.module.clone());
                        self.add(*name, whole, kind, owner);
                    }
                }
                "type_spec" | "type_alias" => {
                    let (Some(name), Some(of)) = (field(spec, "name"), field(spec, "type")) else {
                        continue;
                    };
                    let kind = match of.kind() {
                        "struct_type" if spec.kind() == "type_spec" => "struct",
                        "interface_type" if spec.kind() == "type_spec" => "interface",
                        _ => "type",
                    };
                    let owner = owner();
                    if let Some(number) = self.add(name, whole, kind, owner) {
                        self.members(of, number);
                    }
                }
                _ => {}
            }
        }
    }

    fn members(&mut self, of: Node, number: usize) {
        let list = match of.kind() {
            "struct_type" => children(of)
                .into_iter()
                .find(|n| n.kind() == "field_declaration_list")
                .map(children),
            "interface_type" => Some(children(of)),
            _ => None,
        };
        for member in list.unwrap_or_default() {
            match member.kind() {
                "method_elem" => self.declare(member, member, "method", Owner::Item(number)),
                "field_declaration" => {
                    let names = fields(member, "name");
                    for name in &names {
                        let whole = if names.len() == 1 { member } else { *name };
                        self.add(*name, whole, "property", Owner::Item(number));
                    }
                    if let (true, Some(of)) = (names.is_empty(), field(member, "type")) {
                        self.embed(of, number);
                    }
                }
                // `A | B` allows some types and takes in the methods of none.
                "type_elem" => {
                    let parts = children(member);
                    if let [of] = parts.as_slice() {
                        self.embed(*of, number);
                    }
                }
                _ => {}
            }
        }
    }

    fn embed(&mut self, of: Node, number: usize) {
        let named = match of.kind() {
            "generic_type" => field(of, "type"),
            _ => Some(of),
        };
        let Some(named) = named else { return };
        let to = match named.kind() {
            "type_identifier" => {
                let name = self.words(named);
                let mut to = Target::sure(self.local(name));
                if self.dot {
                    to.otherwise = None;
                } else if BUILTIN.contains(&name) {
                    to.otherwise = Some(super::owned(&["builtin", name]));
                }
                to
            }
            "qualified_type" => {
                let (Some(package), Some(name)) = (field(named, "package"), field(named, "name"))
                else {
                    return;
                };
                match self.imports.get(self.words(package)) {
                    Some(path) => Target::sure(vec![path.clone(), self.words(name).to_owned()]),
                    None => return,
                }
            }
            _ => return,
        };
        self.code.items[number].links.push(Link {
            kind: "includes",
            to,
            at: place(named),
        });
    }

    /// Where the comment that belongs to a node starts: the lines directly above it.
    fn comment(&self, node: Node) -> usize {
        let mut start = node.start_byte();
        let mut before = node.prev_sibling();
        while let Some(node) = before {
            let between = &self.text[node.end_byte()..start];
            let line = self.text[..node.start_byte()]
                .rfind('\n')
                .map_or(0, |n| n + 1);
            if node.kind() == "comment" {
                let alone = self.text[line..node.start_byte()].trim().is_empty();
                if !alone || between.matches('\n').count() > 1 {
                    break;
                }
                start = node.start_byte();
            } else if !self.words(node).trim().is_empty() {
                break;
            }
            before = node.prev_sibling();
        }
        start
    }

    /// The names that a comment puts in brackets, such as `[http.Client.Do]`.
    fn comment_links(&self, node: Node) -> Vec<Link> {
        let start = self.comment(node);
        let comment = &self.text[start..node.start_byte()];
        let mut links = Vec::new();
        for (open, _) in comment.match_indices('[') {
            let rest = &comment[open + 1..];
            let Some(close) = rest.find([']', '\n', '[']) else {
                continue;
            };
            if !rest[close..].starts_with(']') {
                continue;
            }
            let name = rest[..close].trim_start_matches('*');
            let sign = close - name.len();
            let at: At = [start + open + 1 + sign, start + open + 1 + close];
            if let Some(path) = self.doc_path(name) {
                links.push(Link {
                    kind: "names",
                    to: Target::known(path),
                    at,
                });
            }
        }
        links
    }

    /// The full name of a name in a comment, by the rules of Go's own documentation.
    fn doc_path(&self, name: &str) -> Option<Path> {
        // An import path may hold dots, but only before its last `/`.
        let split = name.rfind('/').map_or(0, |n| n + 1);
        let mut parts = name[split..].split('.').map(str::to_owned);
        let first = parts.next().filter(|p| !p.is_empty())?;
        let rest: Path = parts.collect();
        let package = if split > 0 {
            Some(name[..split].to_owned() + &first)
        } else if exported(&first) {
            None
        } else {
            // Without an import, a comment may still name a package of the standard library.
            Some(self.imports.get(&first).cloned().unwrap_or(first.clone()))
        };
        let mut path = match package {
            Some(package) => vec![package],
            None => self.local(&first),
        };
        path.extend(rest);
        (path.len() > 1).then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{read, Code, Language, Layout};

    const FILE: &str = r#"// Package queue runs jobs. See [Job].
package queue

import (
	"context"
	web "example.com/app/http/v2"
	"gopkg.in/yaml.v3"
	_ "embed"
)

// Limit is the most.
const Limit = 3

const (
	A, B = 1, 2
	// C is third.
	C = 3
)

var total int

// not a comment of Job

// Job is work. It ends with [Job.Run] or [web.Client.Do].
type Job[T any] struct {
	// Name says which.
	Name string `json:"name"`
	x, Y int
	*web.Request
	Base[T]
	error
}

type Runner interface {
	// Run starts.
	Run(ctx context.Context) error
	yaml.Node
	~int | ~string
}

type ID = string

// Run does it.
func (j *Job[T]) Run() { func() {}() }

func New() *Job[int] { return nil }
func _() {}
"#;

    fn code(path: &str, text: &str) -> Code {
        let files = [("r", "go.mod", &b"// x\nmodule example.com/app // y\n"[..])];
        read(
            Language::Go,
            "r",
            path,
            text,
            &Layout::new(files.into_iter()),
        )
        .unwrap()
    }

    #[test]
    fn items_and_links_are_found_with_their_places() {
        let code = code("queue/job.go", FILE);
        assert!(code.gaps.is_empty(), "{:?}", code.gaps);
        assert_eq!(code.module, ["example.com/app/queue"]);
        let items: Vec<(&str, &str, bool)> = code
            .items
            .iter()
            .map(|i| (i.name.as_str(), i.kind, i.public))
            .collect();
        assert_eq!(
            items,
            [
                ("Limit", "constant", true),
                ("A", "constant", true),
                ("B", "constant", true),
                ("C", "constant", true),
                ("total", "variable", false),
                ("Job", "struct", true),
                ("Name", "property", true),
                ("x", "property", false),
                ("Y", "property", true),
                ("Runner", "interface", true),
                ("Run", "method", true),
                ("ID", "type", true),
                ("Run", "method", true),
                ("New", "function", true),
            ]
        );
        let cut = |n: usize| &FILE[code.items[n].at[0]..code.items[n].at[1]];
        assert_eq!(cut(0), "// Limit is the most.\nconst Limit = 3");
        assert_eq!(cut(1), "A");
        assert_eq!(cut(3), "// C is third.\n\tC = 3");
        assert!(cut(5).starts_with("// Job is work.") && cut(5).ends_with('}'));
        assert!(cut(6).starts_with("// Name says") && cut(12).starts_with("// Run does it."));
        let links = |n: usize| -> Vec<(&str, String, &str)> {
            code.items[n]
                .links
                .iter()
                .map(|l| (l.kind, l.to.tries[0].join("."), &FILE[l.at[0]..l.at[1]]))
                .collect()
        };
        let own = "example.com/app/queue";
        assert_eq!(
            links(5),
            [
                ("names", format!("{own}.Job.Run"), "Job.Run"),
                (
                    "names",
                    "example.com/app/http/v2.Client.Do".into(),
                    "web.Client.Do"
                ),
                (
                    "includes",
                    "example.com/app/http/v2.Request".into(),
                    "web.Request"
                ),
                ("includes", format!("{own}.Base"), "Base"),
                ("includes", format!("{own}.error"), "error"),
            ]
        );
        let error = code.items[5].links[4].to.otherwise.as_ref().unwrap();
        assert_eq!(error.join("."), "builtin.error");
        assert_eq!(
            links(9),
            [("includes", "gopkg.in/yaml.v3.Node".into(), "yaml.Node")]
        );
        assert_eq!(
            code.links.len(),
            5,
            "four imports and the name in the first comment"
        );
    }

    #[test]
    fn what_go_added_lately_is_read() {
        let values = code("b.go", "package a\n\nvar A, B = new(\"x\"), new(Job)\nvar C = []any{new(f(*x)), new(1), new([]int), new([]int{1}), new([1]struct{ A B }), new(structure{}), new(*Job)}\n");
        assert!(values.gaps.is_empty(), "{:?}", values.gaps);
        let text = "package a\n\nfunc (c *Cache[K]) Get[T any,\n\tU interface{ ~[]é }](key K) (T, error) { return x }\n\nfunc (c *Cache[K]) Set() {}\n";
        let code = code("a.go", text);
        assert!(code.gaps.is_empty(), "{:?}", code.gaps);
        let at = code.items[0].at;
        assert!(
            text[at[0]..at[1]].starts_with("func (c *Cache[K]) Get[T any,")
                && text[at[0]..at[1]].ends_with("return x }")
        );
        assert_eq!(code.items.len(), 2);
    }

    #[test]
    fn packages_that_nobody_can_import_are_not_public() {
        for (path, text, module) in [
            (
                "a_test.go",
                "package app_test\nfunc F() {}",
                "example.com/app_test",
            ),
            (
                "internal/a.go",
                "package a\nfunc F() {}",
                "example.com/app/internal",
            ),
            (
                "cmd/x/a.go",
                "package main\nfunc F() {}",
                "example.com/app/cmd/x",
            ),
        ] {
            let code = code(path, text);
            assert_eq!(code.module, [module]);
            assert!(!code.items[0].public, "{path}");
        }
        assert_eq!(Language::of_file("a/testdata/x.go"), None);
        assert_eq!(Language::of_file("a/_x.go"), None);
    }
}
