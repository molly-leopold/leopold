//! Reads code in languages other than PHP, and finds the names in it.
//!
//! Each language has one file, which turns the text of a file into [`Code`]. To add a language, write
//! that file and add the language to each `match` on [`Language`] here. [`World`] then does the rest:
//! it names the items, follows imports from one file to the next and finds the names that the
//! documentation uses.

mod go;
mod javascript;
mod python;
mod rust;
mod world;

use std::borrow::Cow;

use tree_sitter::{Node, Parser, Tree};

use crate::text::At;

pub use world::{Named, Placed, World};

/// The parts of a full name, from the package down.
pub type Path = Vec<String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Language {
    Go,
    Rust,
    /// TypeScript too.
    JavaScript,
    Python,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::Go, Self::Rust, Self::JavaScript, Self::Python];

    /// The language of a file. Files that the tools of a language pass over have none.
    #[must_use]
    pub fn of_file(path: &str) -> Option<Self> {
        let (_, end) = path.rsplit_once('.')?;
        match end {
            "go" if go::is_read(path) => Some(Self::Go),
            "rs" => Some(Self::Rust),
            "py" | "pyi" => Some(Self::Python),
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" => {
                javascript::is_own(path).then_some(Self::JavaScript)
            }
            _ => None,
        }
    }

    /// The language that a block of code says it is in.
    #[must_use]
    pub fn of_label(label: &str) -> Option<Self> {
        match label.to_ascii_lowercase().as_str() {
            "go" | "golang" => Some(Self::Go),
            "rust" | "rs" => Some(Self::Rust),
            "python" | "python3" | "py" | "py3" => Some(Self::Python),
            "javascript" | "js" | "jsx" | "mjs" | "cjs" | "typescript" | "ts" | "tsx" => {
                Some(Self::JavaScript)
            }
            _ => None,
        }
    }

    /// What stands between the parts of a name.
    fn joint(self) -> &'static str {
        match self {
            Self::Go | Self::JavaScript | Self::Python => ".",
            Self::Rust => "::",
        }
    }

    /// What a name is written as in a full name. In Rust a field and a method may share their name, and
    /// so may a macro and a function.
    fn key(self, name: &str, kind: &str) -> String {
        match (self, kind) {
            (Self::Rust, "property") => format!(".{name}"),
            (Self::Rust, "macro") => format!("{name}!"),
            _ => name.to_owned(),
        }
    }

    fn write(self, path: &[String]) -> String {
        match (self, path) {
            // The module is a file, which has dots of its own.
            (Self::JavaScript, [module, rest @ ..]) if !rest.is_empty() => {
                format!("{module}:{}", rest.join("."))
            }
            _ => path.join(self.joint()),
        }
    }

    /// The full name of a member of an item.
    fn write_member(self, holder: &str, name: &str) -> String {
        // A sign in front is the joint.
        let joint = if name.starts_with('.') {
            ""
        } else {
            self.joint()
        };
        format!("{holder}{joint}{name}")
    }

    /// True when the text of a file is worth reading as code.
    #[must_use]
    pub fn reads(self, text: &str) -> bool {
        match self {
            Self::JavaScript => javascript::is_read(text),
            _ => true,
        }
    }

    /// The grammars that fit a file, the best first.
    fn grammars(self, path: &str) -> Vec<tree_sitter::Language> {
        let tsx = tree_sitter_typescript::LANGUAGE_TSX;
        if self != Self::JavaScript {
            return vec![self.grammar()];
        }
        match path.rsplit('.').next().unwrap_or_default() {
            "ts" | "mts" | "cts" => vec![tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()],
            // Some files hold types that only TypeScript should have.
            "js" | "jsx" | "mjs" | "cjs" => vec![self.grammar(), tsx.into()],
            _ => vec![tsx.into()],
        }
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
        }
    }

    /// True when a name without its package, in a block of code, is never one of another package.
    fn always_qualifies(self) -> bool {
        match self {
            Self::Go => true,
            Self::Rust | Self::JavaScript | Self::Python => false,
        }
    }

    /// True for a name that every file has, so that the word alone says nothing.
    fn always_knows(self, name: &str) -> bool {
        match self {
            Self::Go => false,
            Self::Rust => matches!(name, "None" | "Some" | "Ok" | "Err"),
            Self::JavaScript => matches!(name, "default" | "constructor"),
            Self::Python => python::is_special(name),
        }
    }

    /// True when a module is one file.
    fn has_file_modules(self) -> bool {
        match self {
            Self::Go => false,
            Self::Rust | Self::JavaScript | Self::Python => true,
        }
    }
}

/// What a name in code stands for. The first of `tries` that the graph holds is the one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub tries: Vec<Path>,
    /// The full name when the graph holds none of them and the code still settles it.
    pub otherwise: Option<Path>,
}

impl Target {
    /// A name that the code settles.
    fn sure(path: Path) -> Self {
        Self {
            tries: vec![path.clone()],
            otherwise: Some(path),
        }
    }

    /// A name that counts only when the graph holds it.
    fn known(path: Path) -> Self {
        Self {
            tries: vec![path],
            otherwise: None,
        }
    }
}

#[derive(Debug)]
pub struct Link {
    pub kind: &'static str,
    pub to: Target,
    pub at: At,
}

/// What holds an item.
#[derive(Debug)]
pub enum Owner {
    /// The module, package or crate with this full name.
    Module(Path),
    /// An earlier item of the same file, by its number.
    Item(usize),
    /// A type that may stand in another file.
    Type(Target),
    /// What a type does for a trait. Its name comes from both.
    Implementation(Box<Implementation>),
}

/// A type and a trait, each with its name, the text that stands for it and its type arguments.
#[derive(Debug)]
pub struct Implementation {
    pub of: (Target, String, String),
    pub of_trait: (Target, String, String),
}

#[derive(Debug)]
pub struct Item {
    pub name: String,
    pub kind: &'static str,
    pub at: At,
    /// True when code outside the package can use it.
    pub public: bool,
    pub owner: Owner,
    pub links: Vec<Link>,
}

/// A name that an import gives to something else.
#[derive(Debug)]
pub struct Use {
    /// The module that holds the import.
    pub module: Path,
    /// The new name, or nothing when it brings in every name there is.
    pub name: Option<String>,
    pub to: Path,
    /// True when other files can use the name too.
    pub shared: bool,
}

/// What one file holds.
#[derive(Debug)]
pub struct Code {
    pub language: Language,
    pub module: Path,
    /// What other files call the module.
    pub short: String,
    pub items: Vec<Item>,
    /// Links that start at the file itself.
    pub links: Vec<Link>,
    pub uses: Vec<Use>,
    /// Places that do not follow the rules of the language.
    pub gaps: Vec<At>,
}

impl Code {
    fn new(language: Language, module: Path) -> Self {
        Self {
            language,
            short: module.last().cloned().unwrap_or_default(),
            module,
            items: Vec::new(),
            links: Vec::new(),
            uses: Vec::new(),
            gaps: Vec::new(),
        }
    }
}

/// The files that say what a package is called, such as `go.mod`.
#[derive(Debug, Default)]
pub struct Layout {
    go: go::Modules,
    rust: rust::Crates,
    javascript: javascript::Packages,
    python: python::Packages,
}

impl Layout {
    /// Reads the files of every source, each given as its source, its path and its bytes.
    pub fn new<'f>(files: impl Iterator<Item = (&'f str, &'f str, &'f [u8])>) -> Self {
        let mut layout = Self::default();
        for (repo, path, bytes) in files {
            let name = path.rsplit('/').next().unwrap_or_default();
            match Language::of_file(path) {
                Some(Language::JavaScript) => layout.javascript.add_file(repo, path),
                Some(Language::Python) => layout.python.add_file(repo, path),
                _ => {}
            }
            let Ok(text) = std::str::from_utf8(bytes) else {
                continue;
            };
            match name {
                "go.mod" => layout.go.add(repo, folder(path), text),
                "Cargo.toml" => layout.rust.add(repo, folder(path), text),
                "package.json" => layout.javascript.add(repo, folder(path), text),
                _ => {}
            }
        }
        layout
    }

    /// What the name of a package leads to, where that is a file.
    fn ways(&self) -> Vec<(Language, Use)> {
        let ways = self.javascript.ways().into_iter();
        ways.map(|way| (Language::JavaScript, way)).collect()
    }
}

/// Reads one file.
///
/// # Errors
/// When the parser cannot start, which means Leopold was built wrongly.
pub fn read(
    language: Language,
    repo: &str,
    path: &str,
    text: &str,
    layout: &Layout,
) -> Result<Code, String> {
    let tree = parse(language, path, text)?;
    let root = tree.root_node();
    let mut code = match language {
        Language::Go => go::read(text, root, &layout.go, repo, path),
        Language::Rust => rust::read(text, root, &layout.rust, repo, path),
        Language::JavaScript => javascript::read(text, root, &layout.javascript, repo, path),
        Language::Python => python::read(text, root, &layout.python, repo, path),
    };
    code.gaps = gaps(text, root);
    Ok(code)
}

fn parse(language: Language, path: &str, text: &str) -> Result<Tree, String> {
    let readable = match language {
        Language::Go => go::readable(text),
        Language::Python => python::readable(text),
        _ => Cow::Borrowed(text),
    };
    let mut best: Option<(usize, Tree)> = None;
    for grammar in language.grammars(path) {
        let mut parser = Parser::new();
        parser
            .set_language(&grammar)
            .map_err(|e| format!("The {language:?} parser cannot start: {e}"))?;
        let tree = parser
            .parse(readable.as_ref(), None)
            .ok_or_else(|| format!("The {language:?} parser gave no answer."))?;
        if !tree.root_node().has_error() {
            return Ok(tree);
        }
        let broken = gaps(text, tree.root_node())
            .iter()
            .map(|g| g[1] - g[0])
            .sum();
        if best.as_ref().is_none_or(|(least, _)| broken < *least) {
            best = Some((broken, tree));
        }
    }
    let (_, tree) = best.ok_or("No parser fits the file.")?;
    Ok(tree)
}

fn gaps(text: &str, root: Node) -> Vec<At> {
    let mut gaps = Vec::new();
    let mut waiting = vec![root];
    while let Some(node) = waiting.pop() {
        if !node.has_error() {
            continue;
        }
        if node.is_error() || node.is_missing() {
            gaps.push(crate::php::wide(place(node), text.len()));
        }
        waiting.extend(node.children(&mut node.walk()));
    }
    gaps.sort_unstable();
    gaps.dedup();
    gaps
}

/// The comments, strings and imports of a text, where a word is not the use of a name.
fn quiet(language: Language, text: &str) -> Result<Vec<At>, String> {
    let tree = parse(language, "", text)?;
    let mut found = Vec::new();
    let mut waiting = vec![tree.root_node()];
    while let Some(node) = waiting.pop() {
        let kind = node.kind();
        let quiet = ["comment", "string", "import", "jsx_text"]
            .iter()
            .any(|k| kind.contains(k));
        if quiet || kind == "use_declaration" {
            found.push(place(node));
        } else {
            waiting.extend(node.children(&mut node.walk()));
        }
    }
    found.sort_unstable();
    Ok(found)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// A folder and every folder around it, the nearest first.
fn folders(folder: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(folder), |f| {
        (!f.is_empty()).then(|| f.rsplit_once('/').map_or("", |(f, _)| f))
    })
}

/// The path of a file or folder from a folder around it.
fn inside<'p>(path: &'p str, folder: &str) -> &'p str {
    path[folder.len()..].trim_start_matches('/')
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk()).collect()
}

fn fields<'t>(node: Node<'t>, name: &str) -> Vec<Node<'t>> {
    node.children_by_field_name(name, &mut node.walk())
        .filter(|n| n.is_named() && !n.is_missing())
        .collect()
}

fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_by_field_name(name).filter(|n| !n.is_missing())
}

fn place(node: Node) -> At {
    [node.start_byte(), node.end_byte()]
}

/// Text with every run of spaces and line ends as one space.
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn owned(parts: &[&str]) -> Path {
    parts.iter().map(|p| (*p).to_owned()).collect()
}
