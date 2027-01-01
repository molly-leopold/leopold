//! Reads Rust. A full name is the crate, the modules, the name and perhaps the member, such as
//! `tokio::sync::Mutex::lock`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use tree_sitter::Node;

use super::{
    children, field, folder, folders, inside, owned, place, tidy, Code, Implementation, Item,
    Language, Link, Owner, Path, Target, Use,
};

/// The types and traits that every Rust file knows.
fn prelude(name: &str) -> Option<Path> {
    let module = match name {
        "Clone" => "clone",
        "Copy" | "Send" | "Sized" | "Sync" | "Unpin" => "marker",
        "AsMut" | "AsRef" | "From" | "Into" | "TryFrom" | "TryInto" => "convert",
        "Default" => "default",
        "Eq" | "Ord" | "PartialEq" | "PartialOrd" => "cmp",
        "Drop" | "Fn" | "FnMut" | "FnOnce" | "AsyncFn" | "AsyncFnMut" | "AsyncFnOnce" => "ops",
        "DoubleEndedIterator"
        | "ExactSizeIterator"
        | "Extend"
        | "FromIterator"
        | "IntoIterator"
        | "Iterator" => "iter",
        "Box" => "boxed",
        "Option" => "option",
        "Result" => "result",
        "String" | "ToString" => "string",
        "ToOwned" => "borrow",
        "Vec" => "vec",
        _ => return None,
    };
    Some(owned(&["std", module, name]))
}

#[derive(Debug)]
struct Crate {
    name: String,
    /// The file that the library starts at.
    start: String,
}

/// The crates of each source.
#[derive(Debug, Default)]
pub struct Crates {
    /// By the folder that holds `Cargo.toml`.
    folders: HashMap<(String, String), Crate>,
    /// What the code of a source calls a package, and the package.
    renamed: BTreeMap<(String, String), BTreeSet<String>>,
    /// The library of each package of a source.
    libraries: BTreeMap<(String, String), BTreeSet<String>>,
}

/// Where a file stands in its crate.
struct Home {
    module: Path,
    /// True when no other crate can use it, such as a test or a program.
    closed: bool,
}

impl Crates {
    pub fn add(&mut self, repo: &str, folder: &str, text: &str) {
        let Ok(manifest) = text.parse::<toml::Table>() else {
            return;
        };
        let workspace = manifest.get("workspace").and_then(toml::Value::as_table);
        let tables = ["dependencies", "dev-dependencies", "build-dependencies"];
        for table in [Some(&manifest), workspace].into_iter().flatten() {
            let found = tables.iter().filter_map(|t| table.get(*t)?.as_table());
            for (name, needed) in found.flatten() {
                if let Some(package) = needed.get("package").and_then(toml::Value::as_str) {
                    let key = (repo.to_owned(), name.replace('-', "_"));
                    let packages = self.renamed.entry(key).or_default();
                    packages.insert(package.replace('-', "_"));
                }
            }
        }
        let value = |table: &str, key: &str| {
            let value = manifest.get(table)?.get(key)?.as_str()?;
            Some(value.to_owned())
        };
        let Some(package) = value("package", "name") else {
            return;
        };
        let name = value("lib", "name").unwrap_or_else(|| package.clone());
        let key = (repo.to_owned(), package.replace('-', "_"));
        let libraries = self.libraries.entry(key).or_default();
        libraries.insert(name.replace('-', "_"));
        let found = Crate {
            name: name.replace('-', "_"),
            start: value("lib", "path").unwrap_or_else(|| "src/lib.rs".to_owned()),
        };
        self.folders
            .insert((repo.to_owned(), folder.to_owned()), found);
    }

    /// The library that the code of a source means by a name.
    fn library(&self, repo: &str, name: &str) -> String {
        // When the manifests do not agree, the name stays as it is.
        let only = |found: Option<&BTreeSet<String>>| {
            let found = found.filter(|f| f.len() == 1)?;
            found.first().cloned()
        };
        let key = |name: &str| (repo.to_owned(), name.to_owned());
        let package = only(self.renamed.get(&key(name))).unwrap_or_else(|| name.to_owned());
        only(self.libraries.get(&key(&package))).unwrap_or(package)
    }

    fn home(&self, repo: &str, path: &str) -> Home {
        let (found, rest) = folders(folder(path))
            .find_map(|around| {
                let found = self.folders.get(&(repo.to_owned(), around.to_owned()))?;
                Some((Some(found), inside(path, around)))
            })
            .unwrap_or((None, path));
        let name = found.map_or("crate", |c| &c.name);
        let start = found.map_or("src/lib.rs", |c| &c.start);
        let parts = |rest: &str| -> Path {
            let rest = rest.strip_suffix(".rs").unwrap_or(rest);
            rest.split('/')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let under = |name: &str, rest: &str| {
            let mut module = vec![name.to_owned()];
            module.extend(parts(rest));
            if module.len() > 1 && module.last().is_some_and(|last| last == "mod") {
                module.pop();
            }
            module
        };
        if rest == start {
            return Home {
                module: under(name, ""),
                closed: false,
            };
        }
        let source = if found.is_some() {
            folder(start)
        } else {
            "src"
        };
        let within = match rest.strip_prefix(source) {
            Some(within) if source.is_empty() => Some(within),
            Some(within) => within.strip_prefix('/'),
            // Without a manifest, the folder may be `src` itself.
            None => found.is_none().then_some(rest),
        };
        let first = rest.split('/').next().unwrap_or_default();
        let apart = matches!(first, "tests" | "examples" | "benches" | "build.rs");
        match within.filter(|_| !apart) {
            Some("main.rs") => Home {
                module: under(name, ""),
                closed: true,
            },
            Some(within) if found.is_none() && within == "lib.rs" => Home {
                module: under(name, ""),
                closed: false,
            },
            // Each test, example and program is a crate of its own.
            Some(within) if !within.starts_with("bin/") => Home {
                module: under(name, within),
                closed: false,
            },
            _ => {
                let rest = within.unwrap_or(rest);
                let mut module = parts(rest.split_once('/').map_or(rest, |(_, rest)| rest));
                let last = module.last().map(String::as_str);
                if module.len() > 1 && matches!(last, Some("main" | "mod")) {
                    module.pop();
                }
                Home {
                    module,
                    closed: true,
                }
            }
        }
    }
}

/// What the names in one module stand for.
#[derive(Default)]
struct Scope {
    names: HashMap<String, Path>,
    /// The modules that it takes every name from.
    all: Vec<Path>,
}

struct Reader<'t> {
    text: &'t str,
    crates: &'t Crates,
    repo: &'t str,
    krate: String,
    closed: bool,
    scopes: HashMap<Path, Scope>,
    code: Code,
}

pub fn read<'t>(text: &'t str, root: Node, crates: &'t Crates, repo: &'t str, path: &str) -> Code {
    let home = crates.home(repo, path);
    let mut reader = Reader {
        text,
        crates,
        repo,
        krate: home.module.first().cloned().unwrap_or_default(),
        closed: home.closed,
        scopes: HashMap::new(),
        code: Code::new(Language::Rust, home.module.clone()),
    };
    reader.scope(root, &home.module);
    reader.module(root, &home.module, home.closed);
    reader.code
}

/// The parts of a path, without its type arguments. Nothing when it is not a plain path.
fn parts(written: &str) -> Option<Path> {
    let mut plain = String::new();
    let mut depth = 0;
    for c in written.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth == 0 && !c.is_whitespace() => plain.push(c),
            _ => {}
        }
    }
    let plain = plain.trim_end_matches("::").replace("::::", "::");
    let parts: Path = plain.split("::").map(str::to_owned).collect();
    let word = |p: &String| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_');
    // A path may start with `::`.
    parts.iter().skip(1).all(word).then_some(())?;
    (parts[0].is_empty() && parts.len() > 1 || word(&parts[0])).then_some(parts)
}

impl<'t> Reader<'t> {
    fn words(&self, node: Node) -> &'t str {
        &self.text[node.byte_range()]
    }

    /// Finds what a module declares and imports, and the same for the modules written inside it.
    fn scope(&mut self, holder: Node, module: &Path) {
        let mut scope = Scope::default();
        let mut uses = Vec::new();
        for node in children(holder) {
            match node.kind() {
                "use_declaration" => uses.extend(field(node, "argument")),
                "extern_crate_declaration" => {
                    if let Some(name) = field(node, "name") {
                        let new = field(node, "alias").unwrap_or(name);
                        let name = match self.words(name) {
                            "self" => self.krate.clone(),
                            name => name.to_owned(),
                        };
                        scope.names.insert(self.words(new).to_owned(), vec![name]);
                    }
                }
                _ => {
                    let Some(name) = field(node, "name").map(|n| self.words(n)) else {
                        continue;
                    };
                    let full = [&module[..], &[name.to_owned()]].concat();
                    if let (true, Some(body)) = (node.kind() == "mod_item", field(node, "body")) {
                        self.scope(body, &full);
                    }
                    scope.names.insert(name.to_owned(), full);
                }
            }
        }
        // An import may start at a name of the module, so those come first.
        self.scopes.insert(module.clone(), scope);
        let mut found = Vec::new();
        for node in uses {
            self.imports(node, &Vec::new(), &mut found);
        }
        let declared = self.scopes[module].names.clone();
        let mut full = Vec::new();
        // The order of two imports does not matter when one starts at the other, so they are read twice.
        for _ in 0..2 {
            full.clear();
            for (name, written, _) in &found {
                // `use config::config` starts at what was called `config` before it.
                if let Some(first) = written.first().filter(|f| Some(*f) == name.as_ref()) {
                    let names = &mut self.scopes.entry(module.clone()).or_default().names;
                    match declared.get(first) {
                        Some(path) => names.insert(first.clone(), path.clone()),
                        None => names.remove(first),
                    };
                }
                let to = self.absolute(written, module);
                let scope = self.scopes.entry(module.clone()).or_default();
                match name {
                    Some(name) => {
                        scope.names.insert(name.clone(), to.clone());
                    }
                    None if !scope.all.contains(&to) => scope.all.push(to.clone()),
                    None => {}
                }
                full.push(to);
            }
        }
        for ((name, _, node), to) in found.into_iter().zip(full) {
            // `a::{self}` is only the module, also when a function has the same name.
            let module_only = self.words(node) == "self";
            let tries = if module_only {
                Vec::new()
            } else {
                vec![to.clone()]
            };
            self.code.links.push(Link {
                kind: "imports",
                to: Target {
                    tries,
                    otherwise: Some(to.clone()),
                },
                at: place(node),
            });
            // `as _` brings in a trait without a name for it.
            if name.as_deref() != Some("_") {
                let module = module.clone();
                self.code.uses.push(Use {
                    module,
                    name,
                    to,
                    shared: true,
                });
            }
        }
    }

    /// The names that an import gives, each with the path as written and its place. An import of
    /// everything has no name.
    fn imports<'n>(
        &self,
        node: Node<'n>,
        before: &Path,
        found: &mut Vec<(Option<String>, Path, Node<'n>)>,
    ) {
        let join = |node: Option<Node>| -> Path {
            let written = node.and_then(|n| parts(self.words(n))).unwrap_or_default();
            [&before[..], &written[..]].concat()
        };
        match node.kind() {
            "use_list" => {
                for part in children(node) {
                    self.imports(part, before, found);
                }
            }
            "scoped_use_list" => {
                let before = join(field(node, "path"));
                if let Some(list) = field(node, "list") {
                    self.imports(list, &before, found);
                }
            }
            "use_wildcard" => found.push((None, join(children(node).first().copied()), node)),
            "use_as_clause" | "identifier" | "scoped_identifier" | "self" | "crate" | "super" => {
                let written = field(node, "path").filter(|_| node.kind() == "use_as_clause");
                let mut path = join(Some(written.unwrap_or(node)));
                // `a::{self}` is `a`.
                if path.len() > 1 && path.last().is_some_and(|p| p == "self") {
                    path.pop();
                }
                let name = match field(node, "alias") {
                    Some(alias) => Some(self.words(alias).to_owned()),
                    None => path.last().cloned(),
                };
                if let Some(name) = name {
                    found.push((Some(name), path, node));
                }
            }
            _ => {}
        }
    }

    /// The full path of an import.
    fn absolute(&self, written: &[String], module: &Path) -> Path {
        let target = self.resolve(written, module);
        let outside = || match written.split_first() {
            Some((first, rest)) => self.outside(first, rest),
            None => Path::new(),
        };
        target.otherwise.unwrap_or_else(outside)
    }

    /// A path that starts at the name of another crate.
    fn outside(&self, first: &str, rest: &[String]) -> Path {
        [&[self.crates.library(self.repo, first)], rest].concat()
    }

    /// What a path in a module stands for, by Rust's rules.
    fn resolve(&self, written: &[String], module: &Path) -> Target {
        let Some((first, rest)) = written.split_first() else {
            return Target::default();
        };
        let with = |start: &[String]| [start, rest].concat();
        match first.as_str() {
            "" => {
                let rest = rest
                    .split_first()
                    .map(|(first, rest)| self.outside(first, rest));
                return Target::sure(rest.unwrap_or_default());
            }
            "crate" => return Target::sure(with(std::slice::from_ref(&self.krate))),
            "self" => return Target::sure(with(module)),
            "super" => {
                let mut around = module.clone();
                around.pop();
                let mut rest = rest;
                while let Some(("super", later)) = rest.split_first().map(|(f, r)| (f.as_str(), r))
                {
                    around.pop();
                    rest = later;
                }
                return Target::sure([&around[..], rest].concat());
            }
            _ => {}
        }
        let Some(scope) = self.scopes.get(module) else {
            return Target::default();
        };
        if let Some(path) = scope.names.get(first) {
            return Target::sure(with(path));
        }
        let mut target = Target {
            tries: scope
                .all
                .iter()
                .map(|all| [&all[..], written].concat())
                .collect(),
            otherwise: None,
        };
        let known = if rest.is_empty() {
            prelude(first)
        } else {
            Some(self.outside(first, rest))
        };
        if let Some(path) = known {
            target.tries.push(path.clone());
            // Another crate may give the name when everything is taken from it.
            if scope.all.is_empty() || rest.is_empty() {
                target.otherwise = Some(path);
            }
        }
        target
    }

    fn target(&self, node: Node, module: &Path) -> Target {
        let path = parts(self.words(node));
        path.map_or_else(Target::default, |p| self.resolve(&p, module))
    }

    fn module(&mut self, holder: Node, module: &Path, closed: bool) {
        // Comments that start with `//!` are about the module around them.
        let about = children(holder)
            .into_iter()
            .filter(|n| n.kind().contains("comment") && n.child_by_field_name("inner").is_some());
        for node in about {
            let links = self.doc_links(node.start_byte(), node.end_byte(), module, None);
            self.code.links.extend(links);
        }
        for node in children(holder) {
            self.item(node, module, closed);
        }
    }

    fn item(&mut self, node: Node, module: &Path, closed: bool) {
        let kind = match node.kind() {
            "struct_item" => "struct",
            "union_item" => "union",
            "enum_item" => "enum",
            "trait_item" => "trait",
            "type_item" => "type",
            "const_item" => "constant",
            "static_item" => "variable",
            "function_item" | "function_signature_item" => "function",
            "macro_definition" => "macro",
            "mod_item" => {
                if let (Some(name), Some(body)) = (field(node, "name"), field(node, "body")) {
                    let inner = [&module[..], &[self.words(name).to_owned()]].concat();
                    let test = self.attributes(node).contains("cfg(test)");
                    self.module(body, &inner, closed || test);
                }
                return;
            }
            "foreign_mod_item" => {
                for inner in field(node, "body").map(children).unwrap_or_default() {
                    self.item(inner, module, closed);
                }
                return;
            }
            "impl_item" => return self.implementation(node, module, closed),
            _ => return,
        };
        let Some(name) = field(node, "name") else {
            return;
        };
        let (mut kind, mut name, mut owner) = (kind, self.words(name).to_owned(), module.clone());
        let mut public = self.is_public(node) && !closed;
        let attributes = self.attributes(node);
        if kind == "macro" {
            public = attributes.contains("macro_export") && !closed;
            if public {
                owner = vec![self.krate.clone()];
            }
        } else if let Some((_, derive)) = attributes.split_once("proc_macro_derive(") {
            let end = derive.find([',', ')']).unwrap_or(derive.len());
            (kind, name) = ("macro", derive[..end].trim().to_owned());
        } else if attributes.contains("proc_macro") {
            kind = "macro";
        }
        if name == "_" {
            return;
        }
        let own = [&module[..], &[name.clone()]].concat();
        let number = self.add(
            node,
            name,
            kind,
            public,
            Owner::Module(owner),
            module,
            Some(&own),
        );
        self.members(node, number, module, &own, public);
    }

    fn members(&mut self, node: Node, number: usize, module: &Path, own: &Path, public: bool) {
        if let Some(bounds) = field(node, "bounds").filter(|_| node.kind() == "trait_item") {
            for bound in children(bounds) {
                let to = self.target(bound, module);
                if !to.tries.is_empty() {
                    self.code.items[number].links.push(Link {
                        kind: "extends",
                        to,
                        at: place(bound),
                    });
                }
            }
        }
        for member in field(node, "body").map(children).unwrap_or_default() {
            let (kind, public) = match member.kind() {
                "field_declaration" => ("property", public && self.is_public(member)),
                "enum_variant" => ("case", public),
                "function_item" | "function_signature_item" => ("method", public),
                "const_item" => ("constant", public),
                "associated_type" => ("type", public),
                _ => continue,
            };
            if let Some(name) = field(member, "name") {
                let name = self.words(name).to_owned();
                self.add(
                    member,
                    name,
                    kind,
                    public,
                    Owner::Item(number),
                    module,
                    Some(own),
                );
            }
        }
    }

    fn implementation(&mut self, node: Node, module: &Path, closed: bool) {
        let Some(of) = field(node, "type") else {
            return;
        };
        let target = self.target(of, module);
        let own = target.otherwise.clone().or(target.tries.last().cloned());
        let holder = field(node, "trait").map(|of_trait| {
            let to = self.target(of_trait, module);
            let links = [("implements", &to, of_trait), ("names", &target, of)];
            let links = links
                .into_iter()
                .map(|(kind, to, node)| Link {
                    kind,
                    to: to.clone(),
                    at: place(node),
                })
                .collect();
            let written = |node: Node, target: &Target| {
                let text = tidy(self.words(node));
                let arguments = field(node, "type_arguments").map(|a| tidy(self.words(a)));
                (target.clone(), text, arguments.unwrap_or_default())
            };
            let found = Implementation {
                of: written(of, &target),
                of_trait: written(of_trait, &to),
            };
            self.code.items.push(Item {
                name: String::new(),
                kind: "implementation",
                at: [self.start(node), node.end_byte()],
                public: false,
                owner: Owner::Implementation(Box::new(found)),
                links,
            });
            self.code.items.len() - 1
        });
        for member in field(node, "body").map(children).unwrap_or_default() {
            let kind = match member.kind() {
                "function_item" => "method",
                "const_item" => "constant",
                _ => continue,
            };
            let Some(name) = field(member, "name") else {
                continue;
            };
            let owner = match holder {
                Some(number) => Owner::Item(number),
                // Only a type of the same crate has members without a trait.
                None if target.tries.is_empty() => continue,
                None => Owner::Type(target.clone()),
            };
            let public = self.is_public(member) && !closed;
            let name = self.words(name).to_owned();
            self.add(member, name, kind, public, owner, module, own.as_ref());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        node: Node,
        name: String,
        kind: &'static str,
        public: bool,
        owner: Owner,
        module: &Path,
        own: Option<&Path>,
    ) -> usize {
        let start = self.start(node);
        let links = self.doc_links(start, node.start_byte(), module, own);
        self.code.items.push(Item {
            name,
            kind,
            at: [start, node.end_byte()],
            public: public && !self.closed,
            owner,
            links,
        });
        self.code.items.len() - 1
    }

    fn is_public(&self, node: Node) -> bool {
        let mut parts = children(node).into_iter();
        parts.any(|n| n.kind() == "visibility_modifier" && self.words(n) == "pub")
    }

    /// The comments and attributes directly before an item.
    fn before<'n>(node: Node<'n>) -> impl Iterator<Item = Node<'n>> {
        std::iter::successors(node.prev_named_sibling(), |n| n.prev_named_sibling()).take_while(
            |n| {
                n.kind() == "attribute_item"
                    || (n.kind().contains("comment") && n.child_by_field_name("outer").is_some())
            },
        )
    }

    fn start(&self, node: Node) -> usize {
        let first = Self::before(node).last();
        first.unwrap_or(node).start_byte()
    }

    fn attributes(&self, node: Node) -> String {
        Self::before(node)
            .filter(|n| n.kind() == "attribute_item")
            .map(|n| self.words(n))
            .collect()
    }

    /// The names that a comment links to, such as ``[`Mutex::lock`]`` or `[this](Mutex::lock)`.
    fn doc_links(&self, start: usize, end: usize, module: &Path, own: Option<&Path>) -> Vec<Link> {
        let text = &self.text[start..end];
        let mut links = Vec::new();
        for (open, _) in text.match_indices('[') {
            let Some(close) = text[open..].find([']', '\n']).map(|n| open + n) else {
                continue;
            };
            if !text[close..].starts_with(']') {
                continue;
            }
            let (from, to) = match text[close + 1..].strip_prefix('(') {
                Some(rest) => {
                    let Some(length) = rest.find([')', '\n', ' ']) else {
                        continue;
                    };
                    (close + 2, close + 2 + length)
                }
                None => (open + 1, close),
            };
            let written = &text[from..to];
            let name = written.trim_matches('`');
            // `struct@Name` says which of several items with this name is meant.
            let name = name.split_once('@').map_or(name, |(_, name)| name);
            let name = name.trim_end_matches("()").trim_end_matches('!');
            let Some(path) = parts(name).filter(|_| !name.is_empty()) else {
                continue;
            };
            let to = match (path[0].as_str(), own) {
                ("Self", Some(own)) => Target::known([&own[..], &path[1..]].concat()),
                _ => Target {
                    otherwise: None,
                    ..self.resolve(&path, module)
                },
            };
            let from = start + from + written.find(name).unwrap_or_default();
            links.push(Link {
                kind: "names",
                to,
                at: [from, from + name.len()],
            });
        }
        links
    }
}

#[cfg(test)]
mod tests {
    use super::super::{read, Code, Language, Layout, Owner};

    const FILE: &str = r#"//! See [`Job`].
use std::fmt::{self, Display as Show};
use crate::base::*;
pub use self::inner::Deep;
extern crate self as app;

/// Work, as in [`Job::run`] or [this](inner::Deep), not [that](https://x.y).
#[derive(Clone)]
pub struct Job<T> {
    /// Its name.
    pub name: String,
    hidden: T,
}

pub(crate) enum Kind { One, Two(u8) }

pub trait Runs: Clone + Show + fmt::Debug {
    type Out;
    const N: u8;
    fn go(&self);
}

impl<T> Job<T> {
    /// Ends in [`Self::stop`].
    #[must_use]
    pub fn run(&self) { fn no() {} }
    fn stop() {}
}

impl<T> Runs for Job<T> { fn go(&self) {} }
impl From<Job<u8>> for Unknown { fn from(x: u8) {} }

mod inner {
    pub struct Deep;
    impl super::Job<u8> { pub const X: u8 = 1; }
}

#[cfg(test)]
mod tests { pub fn t() {} }

#[macro_export]
macro_rules! make { () => {} }

pub static S: u8 = 1;
"#;

    fn code(path: &str, text: &str) -> Code {
        let manifest: &[u8] =
            b"[package]\nname = \"my-app\"\n[dependencies]\ncore_x = { package = \"my-core\" }\n";
        let core: &[u8] = b"[package]\nname = \"my-core\"\n[lib]\nname = \"core_lib\"\n";
        let files = [
            ("r", "Cargo.toml", manifest),
            ("r", "core/Cargo.toml", core),
        ];
        let layout = Layout::new(files.into_iter());
        read(Language::Rust, "r", path, text, &layout).unwrap()
    }

    #[test]
    fn items_and_links_are_found_with_their_places() {
        let code = code("src/jobs/mod.rs", FILE);
        assert!(code.gaps.is_empty(), "{:?}", code.gaps);
        assert_eq!(code.module.join("::"), "my_app::jobs");
        let items: Vec<(&str, &str, bool)> = code
            .items
            .iter()
            .map(|i| (i.name.as_str(), i.kind, i.public))
            .collect();
        assert_eq!(
            items,
            [
                ("Job", "struct", true),
                ("name", "property", true),
                ("hidden", "property", false),
                ("Kind", "enum", false),
                ("One", "case", false),
                ("Two", "case", false),
                ("Runs", "trait", true),
                ("Out", "type", true),
                ("N", "constant", true),
                ("go", "method", true),
                ("run", "method", true),
                ("stop", "method", false),
                ("", "implementation", false),
                ("go", "method", false),
                ("", "implementation", false),
                ("from", "method", false),
                ("Deep", "struct", true),
                ("X", "constant", true),
                ("t", "function", false),
                ("make", "macro", true),
                ("S", "variable", true),
            ]
        );
        let cut = |n: usize| &FILE[code.items[n].at[0]..code.items[n].at[1]];
        assert!(cut(0).starts_with("/// Work") && cut(0).ends_with('}'));
        assert!(cut(10).starts_with("/// Ends") && cut(1).ends_with("name: String"));
        let links = |n: usize| -> Vec<(&str, String, &str)> {
            code.items[n]
                .links
                .iter()
                .map(|l| {
                    (
                        l.kind,
                        l.to.tries.last().unwrap().join("::"),
                        &FILE[l.at[0]..l.at[1]],
                    )
                })
                .collect()
        };
        assert_eq!(
            links(0),
            [
                ("names", "my_app::jobs::Job::run".into(), "Job::run"),
                ("names", "my_app::jobs::inner::Deep".into(), "inner::Deep"),
            ]
        );
        assert_eq!(
            links(6),
            [
                ("extends", "std::clone::Clone".into(), "Clone"),
                ("extends", "std::fmt::Display".into(), "Show"),
                ("extends", "std::fmt::Debug".into(), "fmt::Debug"),
            ]
        );
        assert_eq!(links(10)[0].1, "my_app::jobs::Job::stop");
        assert!(
            matches!(&code.items[17].owner, Owner::Type(t) if t.tries[0].join("::") == "my_app::jobs::Job")
        );
        assert!(matches!(&code.items[19].owner, Owner::Module(m) if m.join("::") == "my_app"));
        let uses: Vec<(Option<&str>, String)> = code
            .uses
            .iter()
            .map(|u| (u.name.as_deref(), u.to.join("::")))
            .collect();
        assert_eq!(
            uses,
            [
                (Some("fmt"), "std::fmt".into()),
                (Some("Show"), "std::fmt::Display".into()),
                (None, "my_app::base".into()),
                (Some("Deep"), "my_app::jobs::inner::Deep".into()),
            ]
        );
    }

    #[test]
    fn a_file_knows_its_module_and_the_crates_around_it() {
        for (path, module, public) in [
            ("src/lib.rs", "my_app", true),
            ("src/a/b.rs", "my_app::a::b", true),
            ("src/main.rs", "my_app", false),
            ("src/bin/tool/main.rs", "tool", false),
            ("tests/all.rs", "all", false),
            ("tests/all/more.rs", "all::more", false),
            ("build.rs", "build", false),
            ("core/src/x.rs", "core_lib::x", true),
        ] {
            let code = code(path, "use core_x::y::Z;\npub fn f() {}");
            assert_eq!(
                (code.module.join("::").as_str(), code.items[0].public),
                (module, public),
                "{path}"
            );
            assert_eq!(code.uses[0].to.join("::"), "core_lib::y::Z");
        }
        let alone = read(Language::Rust, "r", "a/b.rs", "", &Layout::default()).unwrap();
        assert_eq!(alone.module.join("::"), "crate::a::b");
    }
}
