//! Reads the named types, members, functions and links of one PHP file.

use std::collections::{HashMap, HashSet};

use tree_sitter::{Node, Parser};

use crate::text::At;

/// A named type, with its full name.
#[derive(Debug)]
pub struct Type {
    pub name: String,
    pub kind: &'static str,
    pub at: At,
    pub members: Vec<Member>,
    /// The kind of link, the full name it points to, and its place.
    pub links: Vec<(&'static str, String, At)>,
}

#[derive(Debug)]
pub struct Member {
    /// As PHP writes it after `::`, so a property starts with `$`.
    pub name: String,
    pub kind: &'static str,
    pub at: At,
}

#[derive(Debug, Default)]
pub struct Php {
    pub types: Vec<Type>,
    /// Functions that stand outside every type and every other function, with their full names.
    pub functions: Vec<(String, At)>,
    pub imports: Vec<(String, At)>,
    /// Places that do not follow the rules of PHP.
    pub gaps: Vec<At>,
}

/// The part of a file under one namespace. An alias is kept in small letters, as PHP ignores case.
#[derive(Default)]
struct Scope {
    at: At,
    namespace: String,
    aliases: HashMap<String, String>,
}

impl Scope {
    fn inside(&self, name: &str) -> String {
        if self.namespace.is_empty() {
            name.to_owned()
        } else {
            format!("{}\\{name}", self.namespace)
        }
    }

    /// The full name of a type, by PHP's rules.
    fn resolve(&self, name: &str) -> String {
        if let Some(full) = name.strip_prefix('\\') {
            return full.to_owned();
        }
        let (first, rest) = name.split_once('\\').unwrap_or((name, ""));
        if first.eq_ignore_ascii_case("namespace") && !rest.is_empty() {
            return self.inside(rest);
        }
        match self.aliases.get(&first.to_ascii_lowercase()) {
            Some(full) if rest.is_empty() => full.clone(),
            Some(full) => format!("{full}\\{rest}"),
            None => self.inside(name),
        }
    }
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk()).collect()
}

fn place(node: Node) -> At {
    [node.start_byte(), node.end_byte()]
}

fn is_name(node: Node) -> bool {
    matches!(node.kind(), "name" | "qualified_name" | "relative_name")
}

/// Reads one file.
///
/// # Errors
/// When the parser cannot start, which means Leopold was built wrongly.
pub fn read(text: &str) -> Result<Php, String> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_php::LANGUAGE_PHP.into())
        .map_err(|e| format!("The PHP parser cannot start: {e}"))?;
    let tree = parser
        .parse(text, None)
        .ok_or("The PHP parser gave no answer.")?;
    let mut php = Php::default();
    let scopes = scopes(text, tree.root_node(), &mut php.imports);

    let mut waiting = vec![tree.root_node()];
    while let Some(node) = waiting.pop() {
        if node.is_error() || node.is_missing() {
            php.gaps.push(wide(place(node), text.len()));
        }
        if node.kind() == "function_definition" && !inside_other(node) {
            if let (Some(scope), Some(name)) = (scope_of(&scopes, node), named(node)) {
                let name = scope.inside(&text[name.byte_range()]);
                php.functions.push((name, with_comment(text, node)));
            }
        }
        let kind = match node.kind() {
            "class_declaration" => Some("class"),
            "interface_declaration" => Some("interface"),
            "trait_declaration" => Some("trait"),
            "enum_declaration" => Some("enum"),
            _ => None,
        };
        if let Some(kind) = kind {
            if let (Some(scope), Some(name)) =
                (scope_of(&scopes, node), node.child_by_field_name("name"))
            {
                if !name.is_missing() {
                    let name = scope.inside(&text[name.byte_range()]);
                    php.types.push(read_type(text, node, kind, name, scope));
                }
            }
        }
        waiting.extend(node.children(&mut node.walk()));
    }
    php.types.sort_by_key(|t| t.at);
    php.functions.sort_by_key(|f| f.1);
    php.gaps.sort_unstable();
    php.gaps.dedup();
    Ok(php)
}

fn scope_of<'s>(scopes: &'s [Scope], node: Node) -> Option<&'s Scope> {
    scopes
        .iter()
        .rev()
        .find(|s| s.at[0] <= node.start_byte() && node.start_byte() < s.at[1])
}

/// True for a function that exists only once the code around it has run.
fn inside_other(node: Node) -> bool {
    std::iter::successors(node.parent(), |n| n.parent()).any(|n| {
        matches!(
            n.kind(),
            "function_definition" | "method_declaration" | "anonymous_function" | "arrow_function"
        )
    })
}

/// A missing part has no width, so it is given the byte after it, or the last byte of the file.
pub(crate) fn wide(at: At, length: usize) -> At {
    if at[0] < at[1] {
        at
    } else {
        let start = at[0].min(length.saturating_sub(1));
        [start, start + 1]
    }
}

fn scopes(text: &str, root: Node, imports: &mut Vec<(String, At)>) -> Vec<Scope> {
    let mut scopes = vec![Scope {
        at: [0, text.len()],
        ..Scope::default()
    }];
    for node in children(root) {
        match node.kind() {
            "namespace_definition" => {
                let body = node.child_by_field_name("body");
                let namespace = node
                    .child_by_field_name("name")
                    .map_or("", |n| &text[n.byte_range()]);
                let mut scope = Scope {
                    at: [node.start_byte(), text.len()],
                    namespace: namespace.to_owned(),
                    ..Scope::default()
                };
                if let Some(body) = body {
                    scope.at = place(node);
                    for inner in children(body) {
                        import(text, inner, &mut scope, imports);
                    }
                }
                scopes.push(scope);
            }
            _ => {
                if let Some(scope) = scopes.last_mut() {
                    import(text, node, scope, imports);
                }
            }
        }
    }
    scopes
}

fn import(text: &str, node: Node, scope: &mut Scope, imports: &mut Vec<(String, At)>) {
    if node.kind() != "namespace_use_declaration" {
        return;
    }
    // `use function` and `use const` say so once for the whole line, or for one name in a group.
    let special = |n: Node| n.child_by_field_name("type").map(|t| &text[t.byte_range()]);
    let mut prefix = String::new();
    let mut clauses = Vec::new();
    for child in children(node) {
        match child.kind() {
            "namespace_name" => {
                prefix = format!("{}\\", text[child.byte_range()].trim_matches('\\'));
            }
            "namespace_use_clause" => clauses.push(child),
            "namespace_use_group" => clauses.extend(children(child)),
            _ => {}
        }
    }
    for clause in clauses {
        let special = special(node).or_else(|| special(clause));
        let constant = special.is_some_and(|s| s.eq_ignore_ascii_case("const"));
        if clause.kind() != "namespace_use_clause" || constant {
            continue;
        }
        let alias = clause.child_by_field_name("alias");
        let Some(name) = children(clause).into_iter().find(|n| is_name(*n)) else {
            continue;
        };
        let full = format!(
            "{prefix}{}",
            text[name.byte_range()].trim_start_matches('\\')
        );
        let short = alias.map_or_else(
            || full.rsplit('\\').next().unwrap_or_default(),
            |a| &text[a.byte_range()],
        );
        // A function may share its name with a type, so it is not kept as one.
        if special.is_none() {
            scope
                .aliases
                .insert(short.to_ascii_lowercase(), full.clone());
        }
        imports.push((full, place(name)));
    }
}

fn read_type(text: &str, node: Node, kind: &'static str, name: String, scope: &Scope) -> Type {
    let mut found = Type {
        name,
        kind,
        at: with_comment(text, node),
        members: Vec::new(),
        links: Vec::new(),
    };
    for part in children(node) {
        let link = match (part.kind(), kind) {
            ("class_interface_clause", _) => "implements",
            ("base_clause", _) => "extends",
            ("declaration_list" | "enum_declaration_list", _) => {
                for member in children(part) {
                    read_member(text, member, scope, &mut found);
                }
                continue;
            }
            _ => continue,
        };
        links(text, part, link, scope, &mut found);
    }
    if found.at[0] < node.start_byte() {
        let declared: HashSet<String> = found.members.iter().map(|m| m.name.clone()).collect();
        read_comment(
            &text[found.at[0]..node.start_byte()],
            found.at[0],
            scope,
            &declared,
            &mut found,
        );
    }
    found
}

fn links(text: &str, node: Node, kind: &'static str, scope: &Scope, found: &mut Type) {
    for name in children(node).into_iter().filter(|n| is_name(*n)) {
        let full = scope.resolve(&text[name.byte_range()]);
        found.links.push((kind, full, place(name)));
    }
}

fn named(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("name").filter(|n| !n.is_missing())
}

fn read_member(text: &str, node: Node, scope: &Scope, found: &mut Type) {
    let mut add = |name: &str, kind: &'static str, at: At| {
        found.members.push(Member {
            name: name.to_owned(),
            kind,
            at,
        });
    };

    match node.kind() {
        "use_declaration" => links(text, node, "includes", scope, found),
        "method_declaration" => {
            let Some(name) = named(node) else { return };
            add(&text[name.byte_range()], "method", with_comment(text, node));
            let parameters = node.child_by_field_name("parameters");
            for p in parameters.map(children).unwrap_or_default() {
                if p.kind() != "property_promotion_parameter" {
                    continue;
                }
                if let Some(name) = named(p) {
                    let name = text[name.byte_range()].trim_start_matches(['&', ' ']);
                    add(name, "property", place(p));
                }
            }
        }
        "enum_case" => {
            if let Some(name) = named(node) {
                add(&text[name.byte_range()], "case", with_comment(text, node));
            }
        }
        "property_declaration" | "const_declaration" => {
            let constant = node.kind() == "const_declaration";
            let wanted = if constant {
                "const_element"
            } else {
                "property_element"
            };
            let elements: Vec<Node> = children(node)
                .into_iter()
                .filter(|n| n.kind() == wanted)
                .collect();
            for element in &elements {
                let name = if constant {
                    children(*element).into_iter().find(|n| n.kind() == "name")
                } else {
                    named(*element)
                };
                // Members that share one declaration each have only their own part of it.
                let at = if elements.len() == 1 {
                    with_comment(text, node)
                } else {
                    place(*element)
                };
                if let Some(name) = name {
                    let kind = if constant { "constant" } else { "property" };
                    add(&text[name.byte_range()], kind, at);
                }
            }
        }
        _ => {}
    }
}

/// The place of a declaration, from the start of the comment directly before it.
fn with_comment(text: &str, node: Node) -> At {
    let start = node
        .prev_sibling()
        .filter(|n| n.kind() == "comment" && text[n.byte_range()].starts_with("/**"))
        .map_or(node.start_byte(), |n| n.start_byte());
    [start, node.end_byte()]
}

/// Members and types that a type names only in its comment.
fn read_comment(
    comment: &str,
    start: usize,
    scope: &Scope,
    declared: &HashSet<String>,
    found: &mut Type,
) {
    let mut seen = declared.clone();
    let mut from = start;
    for line in comment.split_inclusive('\n') {
        let line_start = from;
        from += line.len();
        let body = line.trim_start_matches(|c: char| c.is_whitespace() || c == '*' || c == '/');
        let at = line_start + (line.len() - body.len());
        let body = body.trim_end().trim_end_matches("*/").trim_end();
        let Some((tag, rest)) = body.split_once(char::is_whitespace) else {
            continue;
        };
        let member = match tag {
            "@method" => method_name(rest).map(|name| (name.to_owned(), "method")),
            "@property" | "@property-read" | "@property-write" => rest
                .split_whitespace()
                .find(|w| w.starts_with('$') && w.len() > 1)
                .map(|w| (w.to_owned(), "property")),
            "@see" => {
                let word = rest.split_whitespace().next().unwrap_or_default();
                let name = word.trim_end_matches("()");
                if !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || "_\\:$".contains(c))
                {
                    let (kind, member) = name.split_once("::").unwrap_or((name, ""));
                    let mut full = scope.resolve(kind);
                    if !member.is_empty() {
                        full = format!("{full}::{member}");
                    }
                    let begin = at + tag.len() + (body.len() - tag.len() - rest.trim_start().len());
                    found
                        .links
                        .push(("names", full, [begin, begin + name.len()]));
                }
                None
            }
            _ => None,
        };
        if let Some((name, kind)) = member {
            if seen.insert(name.clone()) {
                found.members.push(Member {
                    name,
                    kind,
                    at: [at, at + body.len()],
                });
            }
        }
    }
}

/// The name in the text after `@method`. It is the first name that stands outside all brackets, has
/// a space before it and `(` after it. A callable type such as `callable(int): bool` is passed over.
fn method_name(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let (mut depth, mut i) = (0_i32, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'<' | b'[' | b'{' => depth += 1,
            b')' | b'>' | b']' | b'}' => depth -= 1,
            c if depth == 0 && (c.is_ascii_alphabetic() || c == b'_') => {
                let end = i + text[i..]
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(text.len() - i);
                let spaced = i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'&';
                if spaced && matches!(bytes.get(end), Some(b'(')) {
                    let typed = closing(&bytes[end..])
                        .is_some_and(|n| text[end + n + 1..].trim_start().starts_with(':'));
                    if !typed {
                        return Some(&text[i..end]);
                    }
                }
                i = end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn closing(bytes: &[u8]) -> Option<usize> {
    let mut depth = 0;
    bytes.iter().position(|b| {
        depth += i32::from(*b == b'(') - i32::from(*b == b')');
        depth == 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r"<?php

namespace App\Jobs;

use Lib\{Base, Contracts\Runs as Running};
use function Lib\helper;

/**
 * Work.
 *
 * @method static callable(int): bool|null later(string $a, callable(int) $b)
 * @method static void run()
 * @see \Lib\Real
 * @see https://example.com
 */
final class Job extends Base implements Running, namespace\Local, \Countable
{
    use Helps, \Lib\Other;

    const A = 1, B = 2;

    /** How many. */
    public int $count = 0;

    public function __construct(private string $name) {}

    /** Runs. */
    public function run(): void
    {
        $x = new class extends Hidden { public function secret() {} };
    }
}

enum Suit: string { case Hearts = 'h'; }
";

    fn cut(at: At) -> &'static str {
        &FILE[at[0]..at[1]]
    }

    #[test]
    fn types_members_and_links_are_found_with_their_places() {
        let php = read(FILE).unwrap();
        assert!(php.gaps.is_empty(), "{:?}", php.gaps);
        let imports: Vec<&str> = php.imports.iter().map(|i| i.0.as_str()).collect();
        assert_eq!(
            imports,
            ["Lib\\Base", "Lib\\Contracts\\Runs", "Lib\\helper"]
        );
        let [job, suit] = php.types.as_slice() else {
            panic!("{:?}", php.types)
        };
        assert_eq!((job.name.as_str(), job.kind), ("App\\Jobs\\Job", "class"));
        assert!(cut(job.at).starts_with("/**\n * Work.") && cut(job.at).ends_with('}'));
        let links: Vec<(&str, &str, &str)> = job
            .links
            .iter()
            .map(|(k, to, at)| (*k, to.as_str(), cut(*at)))
            .collect();
        assert_eq!(
            links,
            [
                ("extends", "Lib\\Base", "Base"),
                ("implements", "Lib\\Contracts\\Runs", "Running"),
                ("implements", "App\\Jobs\\Local", "namespace\\Local"),
                ("implements", "Countable", "\\Countable"),
                ("includes", "App\\Jobs\\Helps", "Helps"),
                ("includes", "Lib\\Other", "\\Lib\\Other"),
                ("names", "Lib\\Real", "\\Lib\\Real"),
            ]
        );
        let members: Vec<(&str, &str, &str)> = job
            .members
            .iter()
            .map(|m| (m.name.as_str(), m.kind, cut(m.at)))
            .collect();
        assert_eq!(members[0], ("A", "constant", "A = 1"));
        assert_eq!(members[1], ("B", "constant", "B = 2"));
        assert_eq!(
            members[2],
            (
                "$count",
                "property",
                "/** How many. */\n    public int $count = 0;"
            )
        );
        assert_eq!(members[3].0, "__construct");
        assert_eq!(members[4], ("$name", "property", "private string $name"));
        assert!(members[5].0 == "run" && members[5].2.starts_with("/** Runs. */"));
        assert_eq!((members[6].0, members[6].1), ("later", "method"));
        assert!(members[6].2.starts_with("@method static callable"));
        assert_eq!(members.len(), 7);
        assert_eq!(suit.members[0].kind, "case");
    }

    #[test]
    fn a_function_outside_a_type_is_found_also_inside_a_condition() {
        let text = "<?php\nnamespace A;\nif (! function_exists('one')) {\n    /** One. */\n    \
                    function one() { function inner() {} }\n}\nfunction &two() {}\n\
                    class B { function three() {} }\n$f = function () {};";
        let php = read(text).unwrap();
        let found: Vec<(&str, &str)> = php
            .functions
            .iter()
            .map(|(name, at)| (name.as_str(), &text[at[0]..at[1]]))
            .collect();
        assert_eq!(found[0].0, "A\\one");
        assert!(found[0].1.starts_with("/** One. */") && found[0].1.ends_with("{} }"));
        assert_eq!(found[1], ("A\\two", "function &two() {}"));
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn a_broken_part_is_a_gap_and_the_rest_is_read() {
        let php = read("<?php\nclass A { public function a() { $x = ; } }\nclass B {}\n").unwrap();
        assert_eq!(php.types.len(), 2);
        assert!(!php.gaps.is_empty() && php.gaps.iter().all(|g| g[0] < g[1]));
        let text = "<?php\nclass A { function a() {";
        let cut_short = read(text).unwrap();
        assert!(cut_short
            .gaps
            .iter()
            .all(|g| g[0] < g[1] && g[1] <= text.len()));
        assert!(!cut_short.gaps.is_empty());
    }

    #[test]
    fn each_namespace_has_its_own_imports() {
        let php = read(
            "<?php\nnamespace A;\nuse X\\Y;\nclass One extends Y {}\nnamespace B;\nclass Two extends Y {}",
        )
        .unwrap();
        assert_eq!(php.types[0].links[0].1, "X\\Y");
        assert_eq!(php.types[1].links[0].1, "B\\Y");
    }
}
