//! Reads JavaScript and TypeScript. A module is a file, so a full name is the package, the path of the
//! file in it, the name and perhaps the member, such as `@inertiajs/core/src/router.ts:Router.visit`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use tree_sitter::Node;

use super::{
    children, field, folder, folders, inside, place, Code, Item, Language, Link, Owner, Path,
    Target, Use,
};
use crate::markdown::join;
use crate::text::At;

const ENDS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// A way into a package, such as `form` in `@inertiajs/core/form`, and the files that it may lead to.
type Way = (String, Vec<String>);

/// The files and packages of each source.
#[derive(Debug, Default)]
pub struct Packages {
    files: HashSet<(String, String)>,
    /// By the folder that holds `package.json`: the name, and what each way in leads to.
    packages: BTreeMap<(String, String), (String, Vec<Way>)>,
}

/// True when a file is for people. Files that tools make have very long lines.
pub fn is_read(text: &str) -> bool {
    text.len() / (text.lines().count().max(1)) < 200
}

/// Packages that others wrote are not the code of the project.
pub fn is_own(path: &str) -> bool {
    !path.split('/').any(|part| part == "node_modules") && !path.contains(".min.")
}

/// Every file that a value in `package.json` names, in its order.
fn files_in(value: &serde_json::Value, found: &mut Vec<String>) {
    match value {
        serde_json::Value::String(file) => found.push(file.clone()),
        serde_json::Value::Object(values) => values.values().for_each(|v| files_in(v, found)),
        serde_json::Value::Array(values) => values.iter().for_each(|v| files_in(v, found)),
        _ => {}
    }
}

impl Packages {
    pub fn add_file(&mut self, repo: &str, path: &str) {
        if is_own(path) {
            self.files.insert((repo.to_owned(), path.to_owned()));
        }
    }

    pub fn add(&mut self, repo: &str, folder: &str, text: &str) {
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(text) else {
            return;
        };
        let Some(name) = manifest["name"].as_str().filter(|n| !n.is_empty()) else {
            return;
        };
        let mut ways: Vec<Way> = Vec::new();
        let mut main = Vec::new();
        for key in ["source", "module", "main", "types", "typings"] {
            files_in(&manifest[key], &mut main);
        }
        match manifest["exports"].as_object() {
            Some(exports) if exports.keys().any(|k| k.starts_with('.')) => {
                for (way, value) in exports.iter().filter(|(way, _)| !way.contains('*')) {
                    let mut files = Vec::new();
                    files_in(value, &mut files);
                    if way == "." {
                        main.extend(files);
                    } else {
                        ways.push((way.trim_start_matches("./").to_owned(), files));
                    }
                }
            }
            _ => files_in(&manifest["exports"], &mut main),
        }
        main.push("index".to_owned());
        ways.push((String::new(), main));
        let key = (repo.to_owned(), folder.to_owned());
        self.packages.insert(key, (name.to_owned(), ways));
    }

    /// The file that a path without its end may mean.
    fn file(&self, repo: &str, path: &str) -> Option<String> {
        let has = |path: String| {
            let key = (repo.to_owned(), path);
            self.files.contains(&key).then_some(key.1)
        };
        // TypeScript writes the end of the file that it will make.
        let made = [".js", ".jsx", ".mjs", ".cjs", ".d.ts"];
        let bare = made.iter().find_map(|end| path.strip_suffix(end));
        let plain = [Some(path), bare].into_iter().flatten();
        has(path.to_owned()).or_else(|| {
            plain.clone().find_map(|path| {
                let whole = ENDS.iter().map(|end| format!("{path}.{end}"));
                let index = ENDS
                    .iter()
                    .map(|end| join("", &format!("{path}/index.{end}")));
                whole
                    .chain([format!("{path}.d.ts")])
                    .chain(index)
                    .find_map(has)
            })
        })
    }

    /// The name of a file as a module: its package and its path there.
    fn module(&self, repo: &str, path: &str) -> String {
        for around in folders(folder(path)) {
            if let Some((name, _)) = self.packages.get(&(repo.to_owned(), around.to_owned())) {
                return format!("{name}/{}", inside(path, around));
            }
        }
        path.to_owned()
    }

    /// The module that an import in a file means. Nothing when only the settings of a tool say so.
    fn import(&self, repo: &str, from: &str, written: &str) -> Option<String> {
        if written.starts_with('.') {
            let path = join(folder(from), written);
            return Some(self.module(repo, &self.file(repo, &path).unwrap_or(path)));
        }
        let own = written.starts_with(['#', '/', '~']) || written.starts_with("@/");
        (!own && !written.is_empty()).then(|| written.to_owned())
    }

    /// The name of each package, and of each way into it, with the module that it leads to.
    pub fn ways(&self) -> Vec<Use> {
        let mut found = Vec::new();
        let mut taken = BTreeSet::new();
        for ((repo, folder), (name, ways)) in &self.packages {
            for (way, files) in ways {
                let called = if way.is_empty() {
                    name.clone()
                } else {
                    format!("{name}/{way}")
                };
                let to = files.iter().find_map(|file| {
                    let exact = self.file(repo, &join(folder, file));
                    exact.or_else(|| {
                        // The files that a package publishes are often made from those in `src`.
                        let file = file.trim_start_matches("./");
                        let (made, rest) = file.split_once('/').unwrap_or(("", file));
                        let made =
                            matches!(made, "" | "build" | "dist" | "es" | "esm" | "lib" | "types");
                        made.then(|| self.file(repo, &join(folder, &format!("src/{rest}"))))?
                    })
                });
                if let Some(to) = to.filter(|_| taken.insert(called.clone())) {
                    found.push(Use {
                        module: vec![called],
                        name: None,
                        to: vec![self.module(repo, &to)],
                        shared: true,
                    });
                }
            }
        }
        found
    }
}

struct Reader<'t> {
    text: &'t str,
    packages: &'t Packages,
    repo: &'t str,
    path: &'t str,
    module: String,
    /// What each import is called in this file.
    imports: HashMap<String, Path>,
    declared: HashSet<String>,
    exported: HashSet<String>,
    /// True when everything in the file can be used, as in a file that only holds types.
    open: bool,
    closed: bool,
    code: Code,
}

pub fn read<'t>(
    text: &'t str,
    root: Node,
    packages: &'t Packages,
    repo: &'t str,
    path: &'t str,
) -> Code {
    let module = packages.module(repo, path);
    let test = path.split('/').any(|part| {
        matches!(
            part,
            "test"
                | "tests"
                | "test-app"
                | "__tests__"
                | "e2e"
                | "spec"
                | "examples"
                | "playground"
                | "playgrounds"
        ) || part.contains(".test.")
            || part.contains(".spec.")
    });
    let mut reader = Reader {
        text,
        packages,
        repo,
        path,
        imports: HashMap::new(),
        declared: HashSet::new(),
        exported: HashSet::new(),
        open: path.ends_with(".d.ts"),
        closed: test,
        code: Code::new(Language::JavaScript, vec![module.clone()]),
        module,
    };
    for node in children(root) {
        reader.look(node);
    }
    for node in children(root) {
        reader.statement(node, node, &Path::new());
    }
    reader.code
}

/// The function or class that a value is, without the brackets and calls that add nothing to it.
fn made(node: Node) -> Option<&'static str> {
    match node.kind() {
        "arrow_function"
        | "function_expression"
        | "generator_function"
        | "function_declaration" => Some("function"),
        "class" | "class_declaration" => Some("class"),
        _ => None,
    }
}

impl<'t> Reader<'t> {
    fn words(&self, node: Node) -> &'t str {
        &self.text[node.byte_range()]
    }

    /// A name or the text of a string.
    fn plain(&self, node: Node) -> Option<&'t str> {
        let words = self.words(node).trim_matches(['\'', '"']);
        let fits = !matches!(node.kind(), "computed_property_name" | "number");
        (fits && !words.is_empty()).then_some(words)
    }

    fn own(&self, name: &str) -> Path {
        vec![self.module.clone(), name.to_owned()]
    }

    fn resolve_source(&self, source: Node) -> Option<String> {
        self.packages
            .import(self.repo, self.path, self.plain(source)?)
    }

    fn import(&mut self, name: Option<&str>, to: Path, at: At) {
        let target = Target::sure(to.clone());
        self.code.links.push(Link {
            kind: "imports",
            to: target,
            at,
        });
        if let Some(name) = name {
            self.imports.insert(name.to_owned(), to.clone());
            self.code.uses.push(Use {
                module: self.code.module.clone(),
                name: Some(name.to_owned()),
                to,
                shared: false,
            });
        }
    }

    fn export(&mut self, name: Option<&str>, to: Path) {
        // A name that leads to itself needs no help.
        if name.is_some_and(|name| to == self.own(name)) {
            return;
        }
        self.code.uses.push(Use {
            module: self.code.module.clone(),
            name: name.map(str::to_owned),
            to,
            shared: true,
        });
    }

    /// Notes what a statement imports, declares and exports.
    fn look(&mut self, node: Node) {
        match node.kind() {
            "import_statement" => self.import_statement(node),
            "export_statement" => {
                if let Some(inner) = field(node, "declaration") {
                    for name in self.names(inner) {
                        self.exported.insert(name);
                    }
                    self.look(inner);
                }
                if let Some(value) = field(node, "value") {
                    if value.kind() == "identifier" {
                        self.exported.insert(self.words(value).to_owned());
                    }
                }
                if field(node, "source").is_none() {
                    for name in self.specifiers(node) {
                        self.exported.insert(name.0.to_owned());
                    }
                }
            }
            "expression_statement" => {
                for (_, right) in self.assignments(node) {
                    if right.kind() == "identifier" {
                        self.exported.insert(self.words(right).to_owned());
                    }
                    for part in children(right) {
                        let value = match part.kind() {
                            "shorthand_property_identifier" => Some(part),
                            "pair" => field(part, "value").filter(|v| v.kind() == "identifier"),
                            _ => None,
                        };
                        if let Some(value) = value.filter(|_| right.kind() == "object") {
                            self.exported.insert(self.words(value).to_owned());
                        }
                    }
                }
            }
            "ambient_declaration" => children(node).into_iter().for_each(|n| self.look(n)),
            _ => {
                for part in children(node) {
                    if part.kind() == "variable_declarator" && self.require(part) {
                        continue;
                    }
                }
                let names = self.names(node);
                self.declared.extend(names);
            }
        }
    }

    /// The names that a declaration gives.
    fn names(&self, node: Node) -> Vec<String> {
        if matches!(node.kind(), "lexical_declaration" | "variable_declaration") {
            let parts = children(node).into_iter();
            let names = parts.filter_map(|n| field(n, "name"));
            let names = names.filter(|n| n.kind() == "identifier");
            return names.map(|n| self.words(n).to_owned()).collect();
        }
        let name = field(node, "name").map(|n| self.words(n).to_owned());
        name.into_iter().collect()
    }

    /// The names in `export { a as b }`: what it is here, what it is called outside, and its place.
    fn specifiers(&self, node: Node<'_>) -> Vec<(&'t str, &'t str, At)> {
        let mut found = Vec::new();
        for clause in children(node)
            .into_iter()
            .filter(|n| n.kind() == "export_clause")
        {
            for part in children(clause) {
                if let Some(name) = field(part, "name").and_then(|n| self.plain(n)) {
                    let new = field(part, "alias").and_then(|n| self.plain(n));
                    found.push((name, new.unwrap_or(name), place(part)));
                }
            }
        }
        found
    }

    fn import_statement(&mut self, node: Node) {
        let parts = children(node);
        let clause = parts.iter().find(|n| n.kind() == "import_clause").copied();
        let required = parts
            .iter()
            .find(|n| n.kind() == "import_require_clause")
            .copied();
        let source = field(node, "source").or_else(|| field(required?, "source"));
        let Some(source) = source else { return };
        let Some(to) = self.resolve_source(source) else {
            return;
        };
        if let Some(name) = required.and_then(|n| children(n).first().copied()) {
            self.import(Some(self.words(name)), vec![to], place(source));
            return;
        }
        let Some(clause) = clause else {
            self.import(None, vec![to], place(source));
            return;
        };
        for part in children(clause) {
            match part.kind() {
                "identifier" => {
                    let path = vec![to.clone(), "default".to_owned()];
                    self.import(Some(self.words(part)), path, place(part));
                }
                "namespace_import" => {
                    let name = children(part).first().map(|n| self.words(*n));
                    self.import(name, vec![to.clone()], place(part));
                }
                "named_imports" => {
                    for one in children(part) {
                        let Some(name) = field(one, "name").and_then(|n| self.plain(n)) else {
                            continue;
                        };
                        let new = field(one, "alias").map_or(name, |n| self.words(n));
                        self.import(Some(new), vec![to.clone(), name.to_owned()], place(one));
                    }
                }
                _ => {}
            }
        }
    }

    /// Notes what `const a = require('b')` imports. Gives false for anything else.
    fn require(&mut self, node: Node) -> bool {
        let (Some(name), Some(value)) = (field(node, "name"), field(node, "value")) else {
            return false;
        };
        let (value, member) = match value.kind() {
            "member_expression" => match (field(value, "object"), field(value, "property")) {
                (Some(object), Some(member)) => (object, Some(self.words(member))),
                _ => return false,
            },
            _ => (value, None),
        };
        let Some(source) = self.required(value) else {
            return false;
        };
        let Some(to) = self.resolve_source(source) else {
            return true;
        };
        let mut path = vec![to];
        path.extend(member.map(str::to_owned));
        if name.kind() == "identifier" {
            self.import(Some(self.words(name)), path, place(source));
            return true;
        }
        for part in children(name) {
            let (from, new) = match part.kind() {
                "shorthand_property_identifier_pattern" => (Some(part), Some(part)),
                "pair_pattern" => (field(part, "key"), field(part, "value")),
                _ => (None, None),
            };
            if let (Some(from), Some(new)) = (from, new.filter(|n| n.kind() != "object_pattern")) {
                let path = [&path[..], &[self.words(from).to_owned()]].concat();
                self.import(Some(self.words(new)), path, place(part));
            }
        }
        true
    }

    /// The module that a call of `require` names.
    fn required<'n>(&self, node: Node<'n>) -> Option<Node<'n>> {
        let called = field(node, "function").filter(|_| node.kind() == "call_expression")?;
        let given = children(field(node, "arguments")?);
        let source = *given.first()?;
        (self.words(called) == "require" && source.kind() == "string").then_some(source)
    }

    /// What `exports = module.exports = value` and `exports.name = value` export: the name, or `default`
    /// for the whole, and the value.
    fn assignments<'n>(&self, node: Node<'n>) -> Vec<(&'t str, Node<'n>)> {
        let mut found = Vec::new();
        let mut next = match node.kind() {
            "expression_statement" => children(node).first().copied(),
            _ => Some(node),
        };
        let mut names = Vec::new();
        while let Some(node) = next.filter(|n| n.kind() == "assignment_expression") {
            if let Some(left) = field(node, "left") {
                let left = self.words(left);
                let left = left.strip_prefix("module.").unwrap_or(left);
                match left.strip_prefix("exports") {
                    Some("") => names.push("default"),
                    Some(name) if name.starts_with('.') && !name[1..].contains(['.', '[']) => {
                        names.push(&name[1..]);
                    }
                    _ => {}
                }
            }
            next = field(node, "right");
        }
        names.dedup();
        if let Some(value) = next {
            found.extend(names.into_iter().map(|name| (name, value)));
        }
        found
    }

    /// What a name in this file stands for, with its members.
    fn resolve(&self, written: &str) -> Target {
        let mut parts = written.split('.').map(str::to_owned);
        let first = parts.next().unwrap_or_default();
        let word = |p: &String| {
            !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || "_$".contains(c))
        };
        let rest: Path = parts.collect();
        if !word(&first) || !rest.iter().all(word) {
            return Target::default();
        }
        if let Some(path) = self.imports.get(&first) {
            return Target::sure([&path[..], &rest].concat());
        }
        if self.declared.contains(&first) {
            return Target::sure([&self.own(&first)[..], &rest].concat());
        }
        // What no import gives is a name that the browser or Node knows, such as `HTMLElement`.
        Target {
            tries: Vec::new(),
            otherwise: Some(vec![written.to_owned()]),
        }
    }

    /// Reads a statement. `whole` is the part of the file that belongs to what it declares, and `space` the
    /// namespaces around it.
    fn statement(&mut self, node: Node, whole: Node, space: &Path) {
        match node.kind() {
            "export_statement" => self.export_statement(node, space),
            "ambient_declaration" => {
                for inner in children(node) {
                    self.statement(inner, whole, space);
                }
            }
            "expression_statement" => {
                let inner = children(node).first().copied();
                match inner.map(|n| (n.kind(), n)) {
                    // `namespace A {}` is one of these outside an export.
                    Some(("internal_module", inner)) => self.statement(inner, whole, space),
                    Some(("assignment_expression", inner)) => self.assignment(inner, whole),
                    _ => {}
                }
            }
            "internal_module" | "module" => {
                let Some(name) = field(node, "name").and_then(|n| self.plain(n)) else {
                    return;
                };
                // `declare module 'a'` adds to another package, and `declare global` to all code.
                let named = field(node, "name").is_some_and(|n| n.kind() != "string");
                let Some(body) = field(node, "body").filter(|_| named) else {
                    return;
                };
                let mut inner = space.clone();
                inner.extend(name.split('.').map(str::to_owned));
                for part in children(body) {
                    self.statement(part, part, &inner);
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                let parts: Vec<Node> = children(node)
                    .into_iter()
                    .filter(|n| n.kind() == "variable_declarator")
                    .collect();
                for part in &parts {
                    let whole = if parts.len() == 1 { whole } else { *part };
                    self.variable(*part, whole, self.words(node).starts_with("const"), space);
                }
            }
            kind => {
                let kind = match kind {
                    "class_declaration" | "abstract_class_declaration" => "class",
                    "interface_declaration" => "interface",
                    "enum_declaration" => "enum",
                    "type_alias_declaration" => "type",
                    "function_declaration"
                    | "function_signature"
                    | "generator_function_declaration" => "function",
                    _ => return,
                };
                if let Some(name) = field(node, "name") {
                    let name = self.words(name);
                    let number = self.add(name, kind, whole, self.is_public(name, space), space);
                    self.members(node, number);
                }
            }
        }
    }

    fn is_public(&self, name: &str, space: &Path) -> bool {
        !space.is_empty() || self.exported.contains(name)
    }

    fn variable(&mut self, node: Node, whole: Node, constant: bool, space: &Path) {
        let Some(name) = field(node, "name").filter(|n| n.kind() == "identifier") else {
            return;
        };
        let name = self.words(name);
        if self.imports.contains_key(name) {
            return;
        }
        let value = field(node, "value");
        let assigned = value.map(|v| self.assignments(v)).unwrap_or_default();
        let value = assigned.first().map(|(_, value)| *value).or(value);
        for (out, _) in &assigned {
            self.export(Some(out), self.own(name));
        }
        let kind = value
            .and_then(made)
            .unwrap_or(if constant { "constant" } else { "variable" });
        let public = self.is_public(name, space) || !assigned.is_empty();
        let number = self.add(name, kind, whole, public, space);
        if let Some(value) = value.filter(|_| kind == "class") {
            self.members(value, number);
        }
    }

    fn export_statement(&mut self, node: Node, space: &Path) {
        if let Some(inner) = field(node, "declaration") {
            self.statement(inner, node, space);
            if self.is_default(node) {
                if let Some(name) = self.names(inner).first() {
                    self.export(Some("default"), self.own(name));
                }
            }
            return;
        }
        if let Some(value) = field(node, "value") {
            let target = match value.kind() {
                "identifier" | "member_expression" => self.resolve(self.words(value)),
                _ => Target::default(),
            };
            match target.tries.into_iter().next() {
                Some(path) => self.export(Some("default"), path),
                None => self.whole("default", value, node),
            }
            return;
        }
        let Some(source) = field(node, "source") else {
            for (name, new, _) in self.specifiers(node) {
                if let Some(path) = self.resolve(name).tries.into_iter().next() {
                    self.export(Some(new), path);
                }
            }
            return;
        };
        let Some(to) = self.resolve_source(source) else {
            return;
        };
        let specifiers = self.specifiers(node);
        for (name, new, at) in &specifiers {
            let path = vec![to.clone(), (*name).to_owned()];
            self.import(None, path.clone(), *at);
            self.export(Some(new), path);
        }
        if specifiers.is_empty() {
            self.import(None, vec![to.clone()], place(source));
            let space = children(node)
                .into_iter()
                .find(|n| n.kind() == "namespace_export");
            let name = space.and_then(|n| children(n).first().copied());
            self.export(name.and_then(|n| self.plain(n)), vec![to]);
        }
    }

    fn is_default(&self, node: Node) -> bool {
        node.children(&mut node.walk())
            .any(|n| n.kind() == "default")
    }

    /// Adds a value that is exported without a name of its own.
    fn whole(&mut self, name: &str, value: Node, whole: Node) {
        let kind = made(value).unwrap_or("variable");
        let number = self.add(name, kind, whole, true, &Path::new());
        if kind == "class" {
            self.members(value, number);
        }
    }

    /// Reads `exports.a = ...`, `a.prototype.b = ...` and `a.b = ...`, as written before classes.
    fn assignment(&mut self, node: Node, whole: Node) {
        let exported = self.assignments(node);
        for (name, value) in &exported {
            if value.kind() == "object" && *name == "default" {
                for part in children(*value) {
                    self.exported_part(part);
                }
                continue;
            }
            let target = match value.kind() {
                "identifier" | "member_expression" => self.resolve(self.words(*value)),
                _ => Target::default(),
            };
            let required = self.required(*value).and_then(|s| self.resolve_source(s));
            let path = target
                .tries
                .into_iter()
                .next()
                .or(required.map(|to| vec![to]));
            match path {
                Some(path) => self.export(Some(name), path),
                // What the file does not say is not an item.
                None if value.kind() == "identifier" => {}
                None => self.whole(name, *value, whole),
            }
        }
        if !exported.is_empty() {
            return;
        }
        let (Some(left), Some(right)) = (field(node, "left"), field(node, "right")) else {
            return;
        };
        let Some((holder, name)) = self.words(left).rsplit_once('.') else {
            return;
        };
        let holder = holder.strip_suffix(".prototype").unwrap_or(holder);
        if self.declared.contains(holder) && made(right).is_some() && !name.contains('[') {
            let public = self.exported.contains(holder) || self.has_default(holder);
            let owner = Owner::Type(Target::sure(self.own(holder)));
            self.push(
                name,
                "method",
                whole,
                public && !name.starts_with(['_', '#']),
                owner,
            );
        }
    }

    fn has_default(&self, name: &str) -> bool {
        let own = self.own(name);
        self.code.uses.iter().any(|u| u.shared && u.to == own)
    }

    fn exported_part(&mut self, part: Node) {
        match part.kind() {
            "shorthand_property_identifier" => {
                let name = self.words(part);
                if let Some(path) = self.resolve(name).tries.into_iter().next() {
                    self.export(Some(name), path);
                }
            }
            "pair" => {
                let (Some(key), Some(value)) = (field(part, "key"), field(part, "value")) else {
                    return;
                };
                let Some(name) = self.plain(key) else { return };
                match self.resolve(self.words(value)).tries.into_iter().next() {
                    Some(path) => self.export(Some(name), path),
                    None => self.whole(name, value, part),
                }
            }
            "method_definition" => {
                if let Some(name) = field(part, "name").and_then(|n| self.plain(n)) {
                    self.add(name, "function", part, true, &Path::new());
                }
            }
            _ => {}
        }
    }

    fn add(
        &mut self,
        name: &str,
        kind: &'static str,
        whole: Node,
        public: bool,
        space: &Path,
    ) -> usize {
        let owner = Owner::Module([std::slice::from_ref(&self.module), space].concat());
        self.push(name, kind, whole, public, owner)
    }

    fn push(
        &mut self,
        name: &str,
        kind: &'static str,
        whole: Node,
        public: bool,
        owner: Owner,
    ) -> usize {
        let start = self.start(whole);
        let links = self.comment_links(start, whole.start_byte());
        self.code.items.push(Item {
            name: name.to_owned(),
            kind,
            at: [start, whole.end_byte()],
            public: (public || self.open) && !self.closed,
            owner,
            links,
        });
        self.code.items.len() - 1
    }

    fn members(&mut self, node: Node, number: usize) {
        for part in children(node) {
            match part.kind() {
                "class_heritage" => {
                    let clauses = children(part);
                    for clause in clauses {
                        match clause.kind() {
                            "extends_clause" => {
                                let value = field(clause, "value");
                                self.based(value, "extends", number);
                            }
                            "implements_clause" => {
                                for of in children(clause) {
                                    self.based(Some(of), "implements", number);
                                }
                            }
                            // JavaScript has the value here and no clause.
                            _ => self.based(Some(clause), "extends", number),
                        }
                    }
                }
                "extends_type_clause" => {
                    for of in children(part) {
                        self.based(Some(of), "extends", number);
                    }
                }
                _ => {}
            }
        }
        let mut seen = HashSet::new();
        for member in field(node, "body").map(children).unwrap_or_default() {
            let kind = match member.kind() {
                "method_definition" | "method_signature" | "abstract_method_signature" => "method",
                "public_field_definition" | "field_definition" | "property_signature" => "property",
                "enum_assignment" | "property_identifier" | "string" => "case",
                _ => continue,
            };
            let name = field(member, "name").or_else(|| field(member, "property"));
            let Some(name) = name.or(Some(member)).and_then(|n| self.plain(n)) else {
                continue;
            };
            let words = self.words(member);
            // A property that is read and written by two functions is one property.
            let accessor = words.starts_with("get ") || words.starts_with("set ");
            if accessor && !seen.insert(name) {
                continue;
            }
            let value = field(member, "value").and_then(made);
            let kind = match (kind, value) {
                ("method", _) if accessor => "property",
                ("property", Some("function")) => "method",
                _ => kind,
            };
            let hidden = children(member)
                .into_iter()
                .any(|n| n.kind() == "accessibility_modifier" && self.words(n) != "public");
            let public = self.code.items[number].public;
            let public = public && !hidden && !name.starts_with(['#', '_']);
            self.push(name, kind, member, public, Owner::Item(number));
        }
    }

    fn based(&mut self, of: Option<Node>, kind: &'static str, number: usize) {
        let Some(of) = of else { return };
        let of = if of.kind() == "generic_type" {
            field(of, "name").unwrap_or(of)
        } else {
            of
        };
        let to = self.resolve(self.words(of));
        if to != Target::default() {
            let at = place(of);
            self.code.items[number].links.push(Link { kind, to, at });
        }
    }

    fn start(&self, node: Node) -> usize {
        let before = node.prev_sibling().filter(|n| {
            let between = &self.text[n.end_byte()..node.start_byte()];
            n.kind() == "comment" && self.words(*n).starts_with("/**") && between.trim().is_empty()
        });
        before.unwrap_or(node).start_byte()
    }

    /// The names in `{@link Name}` and `@see Name`.
    fn comment_links(&self, start: usize, end: usize) -> Vec<Link> {
        let comment = &self.text[start..end];
        let mut links = Vec::new();
        for mark in ["{@link ", "{@linkcode ", "@see "] {
            for (at, _) in comment.match_indices(mark) {
                let from = at + mark.len();
                let end =
                    comment[from..].find(|c: char| !(c.is_alphanumeric() || "_$.#".contains(c)));
                let name = &comment[from..from + end.unwrap_or(comment.len() - from)];
                let name = name.trim_end_matches('.');
                let to = self.resolve(&name.replace('#', "."));
                if !to.tries.is_empty() {
                    links.push(Link {
                        kind: "names",
                        to: Target {
                            otherwise: None,
                            ..to
                        },
                        at: [start + from, start + from + name.len()],
                    });
                }
            }
        }
        links
    }
}

#[cfg(test)]
mod tests {
    use super::super::{read, Code, Language, Layout};

    fn layout() -> Layout {
        let core = br#"{"name":"@a/core","main":"dist/index.js","exports":{".":"./dist/index.js","./form":"./dist/form.js"}}"#;
        let files: [(&str, &str, &[u8]); 5] = [
            ("r", "core/package.json", core),
            ("r", "core/src/index.ts", b""),
            ("r", "core/src/form.ts", b""),
            ("r", "core/src/http/index.ts", b""),
            ("r", "core/lib/app.js", b""),
        ];
        Layout::new(files.into_iter())
    }

    fn code(path: &str, text: &str) -> Code {
        read(Language::JavaScript, "r", path, text, &layout()).unwrap()
    }

    fn items(code: &Code) -> Vec<(&str, &str, bool)> {
        let all = code.items.iter();
        all.map(|i| (i.name.as_str(), i.kind, i.public)).collect()
    }

    fn uses(code: &Code) -> Vec<(Option<&str>, String)> {
        let all = code.uses.iter();
        all.map(|u| (u.name.as_deref(), u.to.join(":"))).collect()
    }

    #[test]
    fn reads_modules() {
        let text = r#"import axios, { get as fetch } from 'axios'
import { send } from './http'
import * as form from './form.js'
export { send as post } from './http'
export * from './form'

/** Visits pages. */
export class Router extends Base implements Runner {
  private url = ''
  #key = 1
  visit(to: string): void {}
}
class Base {}
export interface Options<T> { once?: boolean; run(): void }
export type Id = string
export const limit = 3, make = () => 1
let hidden = 2
export default Router
"#;
        let code = code("core/src/router.ts", text);
        assert_eq!(code.module, ["@a/core/src/router.ts"]);
        assert_eq!(
            items(&code),
            [
                ("Router", "class", true),
                ("url", "property", false),
                ("#key", "property", false),
                ("visit", "method", true),
                ("Base", "class", false),
                ("Options", "interface", true),
                ("once", "property", true),
                ("run", "method", true),
                ("Id", "type", true),
                ("limit", "constant", true),
                ("make", "function", true),
                ("hidden", "variable", false),
            ]
        );
        let uses = uses(&code);
        for (name, to) in [
            (Some("fetch"), "axios:get"),
            (Some("send"), "@a/core/src/http/index.ts:send"),
            (Some("form"), "@a/core/src/form.ts"),
            (Some("post"), "@a/core/src/http/index.ts:send"),
            (None, "@a/core/src/form.ts"),
            (Some("default"), "@a/core/src/router.ts:Router"),
        ] {
            assert!(
                uses.contains(&(name, to.to_owned())),
                "{name:?} {to} {uses:?}"
            );
        }
    }

    #[test]
    fn reads_modules_from_before_import() {
        let text = r#"var http = require('node:http');
var app = exports = module.exports = {};
app.listen = function listen() {};
function View(name) {}
View.prototype.render = function () {};
exports.View = View;
exports.json = function () {};
"#;
        let code = code("core/lib/app.js", text);
        let items = items(&code);
        for item in [
            ("listen", "method", true),
            ("View", "function", true),
            ("render", "method", true),
            ("json", "function", true),
        ] {
            assert!(items.contains(&item), "{item:?} {items:?}");
        }
        assert!(uses(&code).contains(&(Some("http"), "node:http".to_owned())));
    }

    #[test]
    fn finds_the_source_behind_a_package() {
        let ways: Vec<_> = layout().ways();
        let ways = ways.iter().filter(|w| w.1.module[0].starts_with("@a"));
        let found: Vec<_> = ways
            .map(|w| (w.1.module[0].as_str(), w.1.to[0].as_str()))
            .collect();
        assert!(
            found.contains(&("@a/core", "@a/core/src/index.ts")),
            "{found:?}"
        );
        assert!(
            found.contains(&("@a/core/form", "@a/core/src/form.ts")),
            "{found:?}"
        );
    }

    #[test]
    fn leaves_out_what_tools_made() {
        assert!(!super::is_own("a/node_modules/b/c.js"));
        assert!(!super::is_own("a/b.min.js"));
        assert!(!super::is_read(&"x;".repeat(500)));
        assert!(super::is_read("const a = 1\nconst b = 2\n"));
    }
}
