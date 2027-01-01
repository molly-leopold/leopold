//! All the code of a graph together. It names the items and finds what a name stands for.

use std::cell::RefCell;
use std::collections::HashMap;

use super::{quiet, read, Code, Implementation, Language, Layout, Owner, Path, Target};
use crate::text::{self, At, Token};

/// A module, or an item that has a name.
#[derive(Debug, Default)]
struct Spot {
    parent: Option<usize>,
    /// Its part of the full name.
    key: String,
    /// What code calls it.
    name: String,
    children: HashMap<String, usize>,
    id: Option<String>,
    kind: &'static str,
    public: bool,
    /// The files of a module. A module that two files share is neither of them.
    files: Vec<String>,
    /// The imports of a module that other files can use. One without a name brings in every name.
    uses: Vec<(Option<String>, Path)>,
    /// What a class of Python extends, so that what it inherits is found too.
    bases: Vec<Target>,
}

/// An item with its ID.
#[derive(Debug)]
pub struct Placed {
    pub id: String,
    pub kind: &'static str,
    pub at: At,
    /// The item of the same file that contains it. Without one, the file does.
    pub parent: Option<usize>,
}

/// A name in the code of a page.
#[derive(Debug, PartialEq, Eq)]
pub struct Named {
    /// True when the code settles which item it is.
    pub sure: bool,
    pub to: String,
    pub at: At,
}

#[derive(Debug, Default)]
pub struct World {
    spots: Vec<Spot>,
    roots: HashMap<Language, usize>,
    /// Every public item, by its own name.
    names: HashMap<(Language, String), Vec<usize>>,
    found: RefCell<HashMap<Key, Option<usize>>>,
}

/// A name in a module or type, and if it is the last part of a path.
type Key = (usize, String, bool);

type Words<'t> = Vec<(&'t str, At)>;

impl World {
    /// Names the items of every file, which come with the ID of each file. `unique` changes an ID that is taken.
    pub fn new(
        files: &[(&str, &Code)],
        layout: &Layout,
        unique: &mut impl FnMut(String) -> String,
    ) -> (Self, Vec<Vec<Placed>>) {
        let mut world = Self::default();
        for (id, code) in files {
            let module = world.module(code.language, &code.module);
            world.spots[module].name.clone_from(&code.short);
            // A Go package has many files, so it is none of them.
            if code.language.has_file_modules() {
                world.spots[module].files.push((*id).to_owned());
                for found in code.uses.iter().filter(|u| u.shared) {
                    let module = world.module(code.language, &found.module);
                    let found = (found.name.clone(), found.to.clone());
                    world.spots[module].uses.push(found);
                }
            }
        }
        for (language, way) in layout.ways() {
            if world.holds(language) {
                let module = world.module(language, &way.module);
                world.spots[module].uses.push((way.name, way.to));
            }
        }
        let mut placed: Vec<Vec<Option<(Placed, usize)>>> = files
            .iter()
            .map(|(_, code)| code.items.iter().map(|_| None).collect())
            .collect();
        // What belongs to a type of another file waits until every type has its name.
        for late in [false, true] {
            for ((_, code), placed) in files.iter().zip(&mut placed) {
                for (i, item) in code.items.iter().enumerate() {
                    if placed[i].is_some() {
                        continue;
                    }
                    // What waits for its own item waits with it.
                    let late_owner =
                        matches!(item.owner, Owner::Type(_) | Owner::Implementation(_));
                    if late_owner && !late {
                        continue;
                    }
                    let inside = |spot: usize| {
                        let same =
                            |p: &Option<(Placed, usize)>| p.as_ref().is_some_and(|p| p.1 == spot);
                        placed.iter().position(same)
                    };
                    let (holder, parent) = match &item.owner {
                        Owner::Module(path) => (world.module(code.language, path), None),
                        Owner::Item(number) => match &placed[*number] {
                            Some((_, spot)) => (*spot, Some(*number)),
                            None => continue,
                        },
                        Owner::Type(target) => {
                            let spot = world.spot_of(code.language, target);
                            (spot, inside(spot))
                        }
                        Owner::Implementation(found) => {
                            let of = world.find(code.language, &found.of.0);
                            let id = unique(world.implementation(code.language, found));
                            let row = Placed {
                                id: id.clone(),
                                kind: item.kind,
                                at: item.at,
                                parent: of.and_then(inside),
                            };
                            world.spots.push(Spot {
                                id: Some(id),
                                kind: item.kind,
                                ..Spot::default()
                            });
                            placed[i] = Some((row, world.spots.len() - 1));
                            continue;
                        }
                    };
                    let key = code.language.key(&item.name, item.kind);
                    let id = unique(world.full_name(code.language, holder, &key));
                    let spot = world.add(code.language, holder, item, &key, &id);
                    let row = Placed {
                        id,
                        kind: item.kind,
                        at: item.at,
                        parent,
                    };
                    placed[i] = Some((row, spot));
                }
            }
        }
        world.found.borrow_mut().clear();
        let placed = placed
            .into_iter()
            .map(|file| file.into_iter().flatten().map(|(row, _)| row).collect())
            .collect();
        (world, placed)
    }

    fn holds(&self, language: Language) -> bool {
        self.roots.contains_key(&language)
    }

    fn root(&mut self, language: Language) -> usize {
        if let Some(root) = self.roots.get(&language) {
            return *root;
        }
        self.spots.push(Spot::default());
        self.roots.insert(language, self.spots.len() - 1);
        self.spots.len() - 1
    }

    fn module(&mut self, language: Language, path: &[String]) -> usize {
        let root = self.root(language);
        path.iter().fold(root, |spot, name| self.child(spot, name))
    }

    fn child(&mut self, parent: usize, name: &str) -> usize {
        if let Some(child) = self.spots[parent].children.get(name) {
            return *child;
        }
        let child = self.spots.len();
        self.spots.push(Spot {
            parent: Some(parent),
            key: name.to_owned(),
            name: name.to_owned(),
            ..Spot::default()
        });
        self.spots[parent].children.insert(name.to_owned(), child);
        child
    }

    /// The place of a type, which is made when no file declares it.
    fn spot_of(&mut self, language: Language, target: &Target) -> usize {
        self.find(language, target).unwrap_or_else(|| {
            let path = target.otherwise.as_ref().or(target.tries.last());
            let path = path.cloned().unwrap_or_default();
            self.module(language, &path)
        })
    }

    fn full_name(&self, language: Language, holder: usize, name: &str) -> String {
        if let Some(id) = &self.spots[holder].id {
            return language.write_member(id, name);
        }
        let mut path = vec![name.to_owned()];
        let mut spot = holder;
        while let Some(parent) = self.spots[spot].parent {
            path.push(self.spots[spot].key.clone());
            spot = parent;
        }
        path.reverse();
        language.write(&path)
    }

    /// Adds an item. When its name is taken, the first one keeps it.
    fn add(
        &mut self,
        language: Language,
        holder: usize,
        item: &super::Item,
        key: &str,
        id: &str,
    ) -> usize {
        let public = item.public && (self.spots[holder].id.is_none() || self.spots[holder].public);
        let spot = match self.spots[holder].children.get(key) {
            Some(taken) if self.spots[*taken].id.is_some() => {
                self.spots.push(Spot {
                    parent: Some(holder),
                    ..Spot::default()
                });
                self.spots.len() - 1
            }
            _ => {
                let spot = self.child(holder, key);
                if public && !language.always_knows(&item.name) {
                    let key = (language, item.name.clone());
                    self.names.entry(key).or_default().push(spot);
                }
                spot
            }
        };
        let new = &mut self.spots[spot];
        new.id = Some(id.to_owned());
        new.name.clone_from(&item.name);
        new.kind = item.kind;
        new.public = public;
        if language == Language::Python {
            let bases = item.links.iter().filter(|l| l.kind == "extends");
            new.bases = bases.map(|l| l.to.clone()).collect();
        }
        spot
    }

    /// The full name of what a type does for a trait, as Rust writes it.
    fn implementation(&self, language: Language, found: &Implementation) -> String {
        let name = |(target, text, arguments): &(Target, String, String)| {
            let id = self.id(language, target);
            id.map_or_else(|| text.clone(), |id| id + arguments)
        };
        format!("<{} as {}>", name(&found.of), name(&found.of_trait))
    }

    fn find(&self, language: Language, target: &Target) -> Option<usize> {
        target.tries.iter().find_map(|p| self.reach(language, p))
    }

    /// What a full name leads to.
    fn reach(&self, language: Language, path: &[String]) -> Option<usize> {
        let (spot, used) = self.walk(language, path, &mut Vec::new());
        (used == path.len()).then_some(spot)
    }

    /// Follows a full name as far as it goes, and gives the number of its parts that it used.
    fn walk(&self, language: Language, path: &[String], open: &mut Vec<Key>) -> (usize, usize) {
        let Some(root) = self.roots.get(&language) else {
            return (0, 0);
        };
        let mut spot = *root;
        for (used, name) in path.iter().enumerate() {
            match self.step(language, spot, name, used + 1 == path.len(), open) {
                Some(next) => spot = next,
                None => return (spot, used),
            }
        }
        (spot, path.len())
    }

    /// What a module or type holds under a name.
    fn member(&self, language: Language, spot: usize, name: &str) -> Option<usize> {
        let children = &self.spots[spot].children;
        let keys = ["", "property", "macro"].map(|kind| language.key(name, kind));
        keys.iter().find_map(|key| children.get(key)).copied()
    }

    /// What a name is inside a module or type: an item, an import, a module, or a name from an import
    /// that brings in all of them.
    fn step(
        &self,
        language: Language,
        spot: usize,
        name: &str,
        last: bool,
        open: &mut Vec<Key>,
    ) -> Option<usize> {
        let child = self.member(language, spot, name);
        if child.is_none() && !self.spots[spot].bases.is_empty() {
            return self.inherited(language, spot, name, last, open);
        }
        if child.is_some_and(|c| self.spots[c].id.is_some()) || self.spots[spot].uses.is_empty() {
            return child;
        }
        let key = (spot, name.to_owned(), last);
        if let Some(found) = self.found.borrow().get(&key) {
            return *found;
        }
        // Two modules may import each other.
        if open.contains(&key) {
            return child;
        }
        open.push(key.clone());
        let uses = &self.spots[spot].uses;
        let mut follow = |to: &[String]| {
            let (found, used) = self.walk(language, to, open);
            (used == to.len()).then_some(found)
        };
        // A module and a function may share a name. The function ends a path, and only the module has
        // more under it.
        let named: Vec<usize> = uses
            .iter()
            .filter(|(new, _)| new.as_deref() == Some(name))
            .filter_map(|(_, to)| follow(to))
            .chain(child)
            .collect();
        let fits = |spot: &&usize| {
            if last {
                self.spots[**spot].id.is_some()
            } else {
                self.holds_more(**spot)
            }
        };
        let found = named
            .iter()
            .find(fits)
            .or(named.first())
            .copied()
            .or_else(|| {
                // `export *` leaves out the default. The name of a package, which is no file, does not.
                let kept = name != "default" || self.spots[spot].files.is_empty();
                let all = uses.iter().filter(|(new, _)| new.is_none() && kept);
                all.map(|(_, to)| [&to[..], &[name.to_owned()]].concat())
                    .find_map(|to| follow(&to))
            });
        open.pop();
        if open.is_empty() {
            self.found.borrow_mut().insert(key, found);
        }
        found
    }

    /// What a class has from the classes that it extends.
    fn inherited(
        &self,
        language: Language,
        spot: usize,
        name: &str,
        last: bool,
        open: &mut Vec<Key>,
    ) -> Option<usize> {
        let key = (spot, name.to_owned(), last);
        // A class may seem to extend itself when another one has its name.
        if open.contains(&key) {
            return None;
        }
        open.push(key);
        let found = self.spots[spot].bases.iter().find_map(|base| {
            let (base, _) = base.tries.iter().find_map(|path| {
                let found = self.walk(language, path, open);
                (found.1 == path.len()).then_some(found)
            })?;
            self.step(language, base, name, last, open)
        });
        open.pop();
        found
    }

    /// The ID that a link in the code leads to.
    pub fn id(&self, language: Language, target: &Target) -> Option<String> {
        let known = target.tries.iter().find_map(|path| {
            let spot = &self.spots[self.reach(language, path)?];
            let file = match &spot.files[..] {
                [file] => Some(file),
                _ => None,
            };
            spot.id.as_ref().or(file).cloned()
        });
        known.or_else(|| target.otherwise.as_ref().map(|path| language.write(path)))
    }

    /// The ID of the first of these full names that there is.
    pub fn known(&self, language: Language, tries: &[Path]) -> Option<String> {
        let target = Target {
            tries: tries.to_vec(),
            otherwise: None,
        };
        self.id(language, &target)
    }

    /// The last item on a path, and how many parts lead to it.
    fn last_item(&self, language: Language, path: &[String]) -> Option<(usize, usize)> {
        let (spot, used) = self.walk(language, path, &mut Vec::new());
        self.spots[spot].id.is_some().then_some((spot, used))
    }

    /// The names in a block of code, or in code inside a sentence.
    ///
    /// # Errors
    /// When a parser cannot start.
    pub fn names(
        &self,
        page: &str,
        place: At,
        label: Option<Language>,
        inline: bool,
    ) -> Result<Vec<Named>, String> {
        let place = if inline { place } else { unfenced(page, place) };
        let code = &page[place[0]..place[1]];
        let mut found = Vec::new();
        for language in Language::ALL {
            if self.holds(language) && label.is_none_or(|l| l == language) {
                if inline {
                    self.inline(language, code, &mut found);
                } else {
                    self.block(language, code, &mut found)?;
                }
            }
        }
        for name in &mut found {
            name.at = name.at.map(|n| n + place[0]);
        }
        Ok(found)
    }

    /// The names in the text of a printed page, which does not say what is code. Only a name with its
    /// package or type counts.
    pub fn printed(&self, text: &str) -> Vec<Named> {
        let mut found = Vec::new();
        let tokens = text::tokens(text);
        for language in Language::ALL.into_iter().filter(|l| self.holds(*l)) {
            for words in chains(text, &tokens, language, &[]) {
                if words.len() > 1 {
                    self.candidates(language, &words, false, &mut found);
                }
            }
        }
        found
    }

    fn inline(&self, language: Language, code: &str, found: &mut Vec<Named>) {
        let name = code.trim_matches(|c: char| c == '`' || c.is_whitespace());
        let start = code.find(name).unwrap_or_default();
        let alone = name.find('(').filter(|_| name.ends_with(')'));
        let alone = [start, start + alone.unwrap_or(name.len())];
        for words in chains(code, &text::tokens(code), language, &[]) {
            if let [(name, at)] = words[..] {
                for spot in self.named(language, name) {
                    // Inside a longer piece of code, a word may also be a variable.
                    if at == alone || self.is_type(*spot) {
                        found.push(self.maybe(*spot, at));
                    }
                }
                continue;
            }
            let path = path(&words);
            match self.last_item(language, &path) {
                Some((spot, used)) if used > 1 => found.push(self.surely(spot, &words, used)),
                _ => self.candidates(language, &words, true, found),
            }
        }
    }

    fn block(&self, language: Language, code: &str, found: &mut Vec<Named>) -> Result<(), String> {
        let own = read(language, "", "", code, &Layout::default())?;
        for link in own.links.iter().filter(|l| l.kind == "imports") {
            let spot = link.to.tries.iter().find_map(|p| self.reach(language, p));
            if let Some(id) = spot.and_then(|s| self.spots[s].id.clone()) {
                found.push(Named {
                    sure: true,
                    to: id,
                    at: link.at,
                });
            }
        }
        let quiet = quiet(language, code)?;
        for words in chains(code, &text::tokens(code), language, &quiet) {
            let first = words[0].0;
            let import = own.uses.iter().find(|u| u.name.as_deref() == Some(first));
            if let Some(import) = import {
                let full = [&import.to[..], &path(&words[1..])].concat();
                // A module may also be used as what it exports by default.
                let default = || {
                    if language != Language::JavaScript {
                        return None;
                    }
                    let whole = [&import.to[..], &["default".to_owned()]].concat();
                    let found = self.last_item(language, &whole)?;
                    (found.1 == whole.len()).then_some((found.0, import.to.len()))
                };
                if let Some((spot, used)) = self.last_item(language, &full).or_else(default) {
                    // The import alone may lead to an item, and the rest to one of its members.
                    let used = (used + 1).saturating_sub(import.to.len()).max(1);
                    found.push(self.surely(spot, &words, used));
                }
                continue;
            }
            if own.items.iter().any(|i| i.name == first) {
                continue;
            }
            let (_, at) = words[words.len() - 1];
            let called = code[at[1]..].starts_with(['(', '!']);
            let attribute = code[..words[0].1[0]].ends_with("#[");
            // A name without its type counts only where it is surely not a variable.
            let counts = |spot: usize| {
                words.len() > 1
                    || self.is_type(spot)
                    || match self.spots[spot].kind {
                        "function" => called && !attribute,
                        "macro" => called || attribute,
                        _ => false,
                    }
            };
            let all = own
                .uses
                .iter()
                .filter(|u| u.name.is_none())
                .find_map(|import| {
                    let full = [&import.to[..], &path(&words)].concat();
                    let (spot, used) = self.last_item(language, &full)?;
                    (used > import.to.len() && counts(spot)).then(|| (spot, used - import.to.len()))
                });
            if let Some((spot, used)) = all {
                found.push(self.surely(spot, &words, used));
            } else if words.len() == 1 && !language.always_qualifies() {
                let named = self.named(language, first).iter();
                found.extend(named.filter(|s| counts(**s)).map(|s| self.maybe(*s, at)));
            } else if words.len() > 1 {
                match self.last_item(language, &path(&words)) {
                    Some((spot, used)) if used > 1 => found.push(self.surely(spot, &words, used)),
                    _ => {
                        let bare = !language.always_qualifies();
                        self.candidates(language, &words, bare, found);
                    }
                }
            }
        }
        Ok(())
    }

    fn named(&self, language: Language, name: &str) -> &[usize] {
        let key = (language, name.to_owned());
        self.names.get(&key).map_or(&[], Vec::as_slice)
    }

    fn is_type(&self, spot: usize) -> bool {
        matches!(
            self.spots[spot].kind,
            "struct" | "interface" | "type" | "class" | "enum" | "trait" | "union"
        )
    }

    fn holds_more(&self, spot: usize) -> bool {
        self.spots[spot].id.is_none() || self.is_type(spot)
    }

    fn maybe(&self, spot: usize, at: At) -> Named {
        Named {
            sure: false,
            to: self.spots[spot].id.clone().unwrap_or_default(),
            at,
        }
    }

    fn surely(&self, spot: usize, words: &Words, used: usize) -> Named {
        Named {
            sure: true,
            to: self.spots[spot].id.clone().unwrap_or_default(),
            at: [words[0].1[0], words[used - 1].1[1]],
        }
    }

    /// Every item that `holder.name` may be, by the short name of its holder. With `types`, a type
    /// also counts when it has no such member.
    fn candidates(&self, language: Language, words: &Words, types: bool, found: &mut Vec<Named>) {
        let (holder, first) = words[0];
        let before = found.len();
        for spot in self.named(language, words[1].0) {
            let Some(parent) = self.spots[*spot].parent else {
                continue;
            };
            let parent = &self.spots[parent];
            if parent.name != holder || (parent.id.is_some() && !parent.public) {
                continue;
            }
            let (mut spot, mut used) = (*spot, 2);
            while let Some((name, _)) = words.get(used) {
                let child = self.member(language, spot, name);
                let Some(child) = child.filter(|c| self.spots[*c].public) else {
                    break;
                };
                (spot, used) = (child, used + 1);
            }
            found.push(self.maybe(spot, [first[0], words[used - 1].1[1]]));
        }
        if types && found.len() == before {
            let named = self.named(language, holder).iter();
            for spot in named.filter(|s| self.is_type(**s)) {
                found.push(self.maybe(*spot, first));
            }
        }
    }
}

/// The place of the code in a block, without the lines of Markdown that open and close it.
fn unfenced(page: &str, [mut start, mut end]: At) -> At {
    let block = &page[start..end];
    let Some(mark) = ["```", "~~~"].into_iter().find(|m| block.starts_with(m)) else {
        return [start, end];
    };
    start += block.find('\n').unwrap_or(block.len());
    let last = page[start..end].trim_end();
    if last.ends_with(mark) {
        end = start + last.rfind('\n').unwrap_or(0);
    }
    [start, end]
}

fn path(words: &[(&str, At)]) -> Path {
    words.iter().map(|(word, _)| (*word).to_owned()).collect()
}

/// The names in a piece of code, each with its parts. A name after another value, such as `c` in
/// `a().c`, is not one.
fn chains<'t>(code: &'t str, tokens: &[Token], language: Language, quiet: &[At]) -> Vec<Words<'t>> {
    let joint = language.joint();
    let mut found: Vec<Words> = Vec::new();
    for token in tokens.iter().filter(|t| t.word) {
        let word = &code[token.at[0]..token.at[1]];
        let before = &code[..token.at[0]];
        let hidden = quiet.partition_point(|q| q[0] <= token.at[0]);
        if hidden > 0 && token.at[0] < quiet[hidden - 1][1] {
            continue;
        }
        if before.ends_with(joint) || before.ends_with('.') {
            if let Some(words) = found.last_mut() {
                let end = words.last().map_or(0, |(_, at)| at[1]);
                if end + joint.len() == token.at[0] && before.ends_with(joint) {
                    words.push((word, token.at));
                }
            }
            continue;
        }
        if before.ends_with('$') || word.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        // `name:` is the key of a value. In Python it may also end the first line of a block.
        let keyed = language != Language::Python;
        if keyed && code[token.at[1]..].starts_with(':') && !code[token.at[1]..].starts_with("::") {
            continue;
        }
        found.push(vec![(word, token.at)]);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEUE: &str = "package queue\n\ntype Job struct{ Name string }\n\nfunc Push(j Job) {}\n";
    const MORE: &str = "package queue\n\nfunc (j Job) Run() {}\n\ntype hidden struct{}\n\nfunc (hidden) Stop() {}\n";

    fn world() -> (World, Vec<Vec<Placed>>) {
        let layout = Layout::new([("r", "go.mod", &b"module example.com/app"[..])].into_iter());
        let files = [("queue/a.go", MORE), ("queue/b.go", QUEUE)];
        let codes =
            files.map(|(path, text)| (path, read(Language::Go, "r", path, text, &layout).unwrap()));
        let codes: Vec<(&str, &Code)> = codes.iter().map(|(id, code)| (*id, code)).collect();
        World::new(&codes, &layout, &mut |id| id)
    }

    fn named(code: &str, inline: bool) -> Vec<(bool, String, String)> {
        let names = world()
            .0
            .names(code, [0, code.len()], None, inline)
            .unwrap();
        let cut = |n: Named| (n.sure, n.to, code[n.at[0]..n.at[1]].to_owned());
        names.into_iter().map(cut).collect()
    }

    #[test]
    fn a_method_belongs_to_a_type_of_another_file() {
        let (_, placed) = world();
        let run = &placed[0][0];
        assert_eq!(
            (run.id.as_str(), run.parent),
            ("example.com/app/queue.Job.Run", None)
        );
        assert_eq!(placed[1][1].parent, Some(0));
    }

    #[test]
    fn an_import_settles_a_name_and_nothing_else_does() {
        let text = "```go\nimport q \"example.com/app/queue\"\n\n// q.Push\nq.Push(q.Job{Name: \"q.Job\"})\nqueue.Push(1)\n```\n";
        let full = |name: &str| format!("example.com/app/queue.{name}");
        assert_eq!(
            named(text, false),
            [
                (true, full("Push"), "q.Push".into()),
                (true, full("Job"), "q.Job".into()),
                (false, full("Push"), "queue.Push".into()),
            ]
        );
        assert!(named(
            "import \"example.com/other/queue\"\nqueue.Push(1)\nPush(2)",
            false
        )
        .is_empty());
    }

    #[test]
    fn a_name_in_a_sentence_may_be_every_item_called_that() {
        let one = |code: &str, to: &str, at: &str| {
            let to = format!("example.com/app/queue.{to}");
            assert_eq!(named(code, true), [(false, to, at.to_owned())], "{code}");
        };
        one("`Run()`", "Job.Run", "Run");
        one("`Job.Run`", "Job.Run", "Job.Run");
        one("`queue.Job.Run`", "Job.Run", "queue.Job.Run");
        one("`Job.Other`", "Job", "Job");
        for none in ["`Stop`", "`other.Push`", "`x.Run`", "`run`"] {
            assert!(named(none, true).is_empty(), "{none}");
        }
    }

    #[test]
    fn a_name_is_followed_to_where_rust_declares_it() {
        let files = [
            ("src/lib.rs", "pub use a::job::*;\npub use a::{config, config::config};\npub mod a;\npub use crate as me;"),
            ("src/a/mod.rs", "pub mod job;\npub mod config;"),
            ("src/a/config.rs", "pub fn config() {}\npub struct App;\nimpl App { pub fn new() {} }"),
            ("src/a/job.rs", "use crate::me::config::App;\npub struct Job { pub run: u8 }\nimpl Job { pub fn run() {} }\nimpl App { pub fn old() {} }\nimpl From<Job> for App { fn from() {} }"),
        ];
        let layout =
            Layout::new([("r", "Cargo.toml", &b"[package]\nname = \"app\""[..])].into_iter());
        let codes = files.map(|(path, text)| {
            (
                path,
                read(Language::Rust, "r", path, text, &layout).unwrap(),
            )
        });
        let codes: Vec<(&str, &Code)> = codes.iter().map(|(id, code)| (*id, code)).collect();
        let (world, placed) = World::new(&codes, &layout, &mut |id| id);
        let ids: Vec<&str> = placed[3].iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "app::a::job::Job",
                "app::a::job::Job.run",
                "app::a::job::Job::run",
                "app::a::config::App::old",
                "<app::a::config::App as std::convert::From<Job>>",
                "<app::a::config::App as std::convert::From<Job>>::from",
            ]
        );
        let code = "```rust\nuse app::{config, Job};\nuse app::a::config::*;\nconfig::App::new();\nlet x: Job = y; App::old(); Job::run();\n```";
        let names = world.names(code, [0, code.len()], None, false).unwrap();
        let names: Vec<(bool, &str, &str)> = names
            .iter()
            .map(|n| (n.sure, n.to.as_str(), &code[n.at[0]..n.at[1]]))
            .collect();
        assert_eq!(
            names,
            [
                (true, "app::a::config::config", "config"),
                (true, "app::a::job::Job", "Job"),
                (true, "app::a::config::App::new", "config::App::new"),
                (true, "app::a::job::Job", "Job"),
                (true, "app::a::config::App::old", "App::old"),
                (true, "app::a::job::Job::run", "Job::run"),
            ]
        );
    }
}
