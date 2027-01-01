//! Reads code in languages other than PHP, and finds the names in it.
//!
//! Each language has one file, which turns the text of a file into [`Code`]. To add a language, write
//! that file and add the language to each `match` on [`Language`] here. [`World`] then does the rest:
//! it names the items, follows imports from one file to the next and finds the names that the
//! documentation uses.

mod go;
mod world;

use tree_sitter::{Node, Parser, Tree};

use crate::text::At;

pub use world::{Named, Placed, World};

/// The parts of a full name, from the package down.
pub type Path = Vec<String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Language {
    Go,
}

impl Language {
    pub const ALL: [Self; 1] = [Self::Go];

    /// The language of a file. Files that the tools of a language pass over have none.
    #[must_use]
    pub fn of_file(path: &str) -> Option<Self> {
        let (_, end) = path.rsplit_once('.')?;
        match end {
            "go" if go::is_read(path) => Some(Self::Go),
            _ => None,
        }
    }

    /// The language that a block of code says it is in.
    #[must_use]
    pub fn of_label(label: &str) -> Option<Self> {
        match label.to_ascii_lowercase().as_str() {
            "go" | "golang" => Some(Self::Go),
            _ => None,
        }
    }

    /// What stands between the parts of a name.
    fn joint(self) -> &'static str {
        match self {
            Self::Go => ".",
        }
    }

    fn write(self, path: &[String]) -> String {
        path.join(self.joint())
    }

    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }

    /// True when a name without its package, in a block of code, is never one of another package.
    fn always_qualifies(self) -> bool {
        match self {
            Self::Go => true,
        }
    }

    /// True when an import is also a name that other files can use.
    fn shares_imports(self) -> bool {
        match self {
            Self::Go => false,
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

/// The files that say what a package is called, such as `go.mod`.
#[derive(Debug, Default)]
pub struct Layout {
    go: go::Modules,
}

impl Layout {
    /// Reads the files of every source, each given as its source, its path and its bytes.
    pub fn new<'f>(files: impl Iterator<Item = (&'f str, &'f str, &'f [u8])>) -> Self {
        let mut layout = Self::default();
        for (repo, path, bytes) in files {
            let name = path.rsplit('/').next().unwrap_or_default();
            let Ok(text) = std::str::from_utf8(bytes) else {
                continue;
            };
            if name == "go.mod" {
                layout.go.add(repo, folder(path), text);
            }
        }
        layout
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
    let tree = parse(language, text)?;
    let root = tree.root_node();
    let mut code = match language {
        Language::Go => go::read(text, root, &layout.go, repo, path),
    };
    code.gaps = gaps(text, root);
    Ok(code)
}

fn parse(language: Language, text: &str) -> Result<Tree, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&language.grammar())
        .map_err(|e| format!("The {language:?} parser cannot start: {e}"))?;
    let text = match language {
        Language::Go => go::readable(text),
    };
    parser
        .parse(text.as_ref(), None)
        .ok_or_else(|| format!("The {language:?} parser gave no answer."))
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

/// The comments and strings of a text, where a word is rarely a name.
fn quiet(language: Language, text: &str) -> Result<Vec<At>, String> {
    let tree = parse(language, text)?;
    let mut found = Vec::new();
    let mut waiting = vec![tree.root_node()];
    while let Some(node) = waiting.pop() {
        if node.kind().contains("comment") || node.kind().contains("string") {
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

fn owned(parts: &[&str]) -> Path {
    parts.iter().map(|p| (*p).to_owned()).collect()
}
