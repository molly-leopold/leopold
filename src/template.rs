//! Reads the templates of web pages, and finds the template that a name leads to.
//!
//! [`blade`] reads the templates of Laravel, and [`jinja`] those of Python and some other languages. A
//! template is its file, so only what it declares, such as
//! `@props`, is an item of its own.

pub mod blade;
pub mod jinja;

use std::collections::{BTreeMap, BTreeSet};

use crate::text::At;

/// A link to another template.
#[derive(Debug)]
pub struct Link {
    pub kind: &'static str,
    /// The names that it may have, the best first.
    pub names: Vec<String>,
    /// The full name of a class that may stand in its place.
    pub class: Option<String>,
    /// Its name as the code writes it.
    pub written: String,
    pub at: At,
}

#[derive(Debug, Default)]
pub struct Template {
    /// The name, kind and place of everything that it declares.
    pub items: Vec<(String, &'static str, At)>,
    pub links: Vec<Link>,
    /// The full name of each class that it imports.
    pub imports: Vec<(String, At)>,
}

/// Reads a file when it is a template.
#[must_use]
pub fn read(path: &str, text: &str) -> Option<Template> {
    if path.ends_with(".blade.php") {
        return Some(blade::read(text));
    }
    jinja::is_template(path, text).then(|| jinja::read(path, text))
}

/// Every template of a graph, by the names that other templates use for it.
#[derive(Debug, Default)]
pub struct Templates(BTreeMap<String, BTreeSet<String>>);

impl Templates {
    /// Takes the ID, source, path and text of every file.
    pub fn new<'f>(
        files: impl Iterator<Item = (&'f str, &'f str, &'f str, &'f str)> + Clone,
    ) -> Self {
        let mut spaces = blade::Spaces::default();
        for (_, repo, path, text) in files.clone() {
            spaces.add(repo, path, text);
        }
        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (id, repo, path, _) in files {
            for name in spaces
                .names(repo, path)
                .into_iter()
                .chain(jinja::names(path))
            {
                names.entry(name).or_default().insert(id.to_owned());
            }
        }
        Self(names)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The files that a link may lead to, by the first of its names that there is.
    pub fn find(&self, link: &Link) -> impl Iterator<Item = &str> {
        let found = link.names.iter().find_map(|name| self.0.get(name));
        found.into_iter().flatten().map(String::as_str)
    }
}
