//! `CREDITS.md`, which goes with the graph of each version: where its sources come from, whose they
//! are and under which licence.

use std::fmt::Write;
use std::path::Path;

use serde_json::Value;

use crate::git;
use crate::graph::Content;
use crate::model::{Paths, Source};

pub const FILE: &str = "CREDITS.md";

const INTRO: &str = "# Credits\n\n\
The graph in this folder was made from the sources below. [Leopold](https://github.com/molly-leopold/leopold) \
changed them into lists of names, headings, single words and short runs of words, with the place of each. \
Their full text is not here. Their authors did not make or approve this graph.\n";
/// Starts the line about a source that cannot be published yet.
const WANTING: &str = "**Not ready to publish.**";

/// Files that say nothing about a licence when they stand alone, and have to be kept with it.
const NOTICES: [&str; 2] = ["notice", "copyright"];

/// What a repository itself says about its licence.
#[derive(Debug, Default)]
pub struct Terms {
    /// The name and text of each licence file.
    files: Vec<(String, String)>,
    /// The licence that a package file names, and the name of that file.
    named: Option<(String, &'static str)>,
}

/// Reads the licence files at the top of a commit that is in the store already.
///
/// # Errors
/// When git cannot read the commit.
pub fn terms(contents: &Path, location: &str, commit: &str) -> Result<Terms, String> {
    let top = git::top(contents, commit)?;
    let read = |wanted: Vec<String>| -> Result<Vec<(String, String)>, String> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let found = git::files(contents, location, commit, &Paths::Many(wanted))?;
        Ok(found
            .into_iter()
            .filter_map(|(name, content)| match content {
                Content::Bytes(bytes) => Some((name, String::from_utf8_lossy(&bytes).into_owned())),
                _ => None,
            })
            .collect())
    };
    let files = read(top.iter().filter(|n| is_licence(n)).cloned().collect())?;
    let mut named = None;
    for package in ["composer.json", "package.json"] {
        if named.is_none() && top.iter().any(|n| n == package) {
            named = read(vec![package.to_owned()])?
                .first()
                .and_then(|(_, text)| package_licence(text))
                .map(|licence| (licence, package));
        }
    }
    Ok(Terms { files, named })
}

/// True for a name such as `LICENSE`, `license.md`, `LICENSE-MIT` or `COPYING.LESSER`.
fn is_licence(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let code = [".php", ".go", ".js", ".ts", ".py", ".rs", ".json", ".html"];
    let start = stem(&lower);
    (["license", "licence", "copying", "unlicense"].contains(&start) || NOTICES.contains(&start))
        && !code.iter().any(|end| lower.ends_with(end))
        // It would stand for other names in a list of paths.
        && !name.contains('*')
}

fn stem(name: &str) -> &str {
    name.split(['.', '-', '_']).next().unwrap_or_default()
}

/// The licence in a `composer.json` or `package.json`, when it is one that others may use.
fn package_licence(text: &str) -> Option<String> {
    let about: Value = serde_json::from_str(text).ok()?;
    let names: Vec<&str> = match &about["license"] {
        Value::String(name) => vec![name],
        Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let closed = ["proprietary", "unlicensed", "see "];
    let open = |name: &&str| {
        let lower = name.to_ascii_lowercase();
        !name.trim().is_empty()
            && !name.contains(char::is_control)
            && !closed.iter().any(|c| lower.starts_with(c))
    };
    (!names.is_empty() && names.iter().all(open)).then(|| names.join(" or "))
}

/// The usual short name of an open licence, from its text. Nothing when the text is another one, which
/// may not allow a graph to be published.
fn known(text: &str) -> Option<&'static str> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let text = words.join(" ").to_lowercase();
    let has = |part: &str| text.contains(part);
    // An addition to an open licence that takes rights away again.
    if has("commons clause") {
        return None;
    }
    // The licences of GNU name each other, so only the title counts.
    let title: String = text.chars().take(200).collect();
    if title.contains("gnu ") {
        let third = title.contains("version 3");
        return match () {
            () if title.contains("affero") => third.then_some("AGPL-3.0"),
            () if title.contains("lesser") && third => Some("LGPL-3.0"),
            () if title.contains("lesser") => title.contains("version 2.1").then_some("LGPL-2.1"),
            () if title.contains("general public license") && third => Some("GPL-3.0"),
            () if title.contains("general public license") => {
                title.contains("version 2").then_some("GPL-2.0")
            }
            () => None,
        };
    }
    if title.contains("creative commons") || title.contains("attribution") {
        return [
            ("attribution-sharealike 4.0", "CC-BY-SA-4.0"),
            ("attribution-sharealike 3.0", "CC-BY-SA-3.0"),
            ("attribution 4.0", "CC-BY-4.0"),
            ("attribution 3.0", "CC-BY-3.0"),
            ("cc0 1.0", "CC0-1.0"),
        ]
        .into_iter()
        .find(|(part, _)| title.contains(part))
        .map(|(_, name)| name);
    }
    if title.contains("apache license") && has("version 2.0") {
        Some("Apache-2.0")
    } else if title.contains("mozilla public license") && has("version 2.0") {
        Some("MPL-2.0")
    } else if has("permission is hereby granted, free of charge, to any person obtaining a copy")
        && has("substantial portions")
    {
        Some("MIT")
    } else if has("redistribution and use in source and binary forms, with or without") {
        Some(if has("endorse or promote") {
            "BSD-3-Clause"
        } else {
            "BSD-2-Clause"
        })
    } else if has("permission to use, copy, modify, and/or distribute this software")
        || has("permission to use, copy, modify, and distribute this software")
    {
        Some("ISC")
    } else if has("this is free and unencumbered software released into the public domain") {
        Some("Unlicense")
    } else {
        None
    }
}

impl Terms {
    /// The licences in the files, when every one of them is known.
    fn known(&self) -> Option<String> {
        let mut names: Vec<&str> = Vec::new();
        for (name, text) in &self.files {
            if NOTICES.contains(&stem(&name.to_ascii_lowercase())) {
                continue;
            }
            let licence = known(text)?;
            if !names.contains(&licence) {
                names.push(licence);
            }
        }
        Some(names.join(", ")).filter(|n| !n.is_empty())
    }

    /// The licence and where it is written. What the person wrote in `sources.toml` comes first.
    fn licence(&self, source: &Source) -> Option<String> {
        if let Some(licence) = &source.license {
            return Some(linked(licence));
        }
        if !self.files.is_empty() {
            return self.known().map(|names| {
                let names: Vec<String> = names.split(", ").map(linked).collect();
                names.join(", ")
            });
        }
        let (licence, file) = self.named.as_ref()?;
        Some(format!(
            "{}, as its `{file}` says. It has no licence file.",
            linked(licence)
        ))
    }
}

/// A short name of a licence with a link to its text. Any other words stay as they are.
fn linked(licence: &str) -> String {
    let lower = licence.to_ascii_lowercase();
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-+".contains(c);
    let address = if let Some((kind, number)) = lower
        .strip_prefix("cc-")
        .and_then(|rest| rest.rsplit_once('-'))
        .filter(|_| licence.chars().all(plain))
    {
        format!("https://creativecommons.org/licenses/{kind}/{number}/")
    } else if licence.chars().all(plain) && licence.contains(|c: char| c.is_ascii_uppercase()) {
        format!("https://spdx.org/licenses/{licence}.html")
    } else {
        return licence.to_owned();
    };
    format!("[{licence}]({address})")
}

/// The text of `CREDITS.md`, from each source with its address, its commit or SHA-256 and what its
/// repository says. A book or a website says nothing itself.
#[must_use]
pub fn write(sources: &[(&Source, String, &str, Terms)]) -> String {
    let mut text = INTRO.to_owned();
    for (source, address, id, terms) in sources {
        let what = if source.book { "SHA-256" } else { "commit" };
        let _ = write!(text, "\n## {address}\n\n- Read at {what} `{id}`\n");
        let licence = terms.licence(source);
        if let Some(licence) = &licence {
            let _ = writeln!(text, "- Licence: {licence}");
            if licence.to_ascii_uppercase().contains("CC-BY-SA") {
                text += "- What the graph holds of this source is shared under the same licence.\n";
            }
        }
        match &source.credit {
            Some(credit) if credit.contains(['\n', '<']) => {
                text += "- Credit:\n\n";
                fenced(&mut text, credit);
            }
            Some(credit) => {
                let _ = writeln!(text, "- Credit: {credit}");
            }
            None if !source.book && terms.files.is_empty() => {
                text += "- Credit: the contributors to this repository\n";
            }
            None => {}
        }
        let wanted = match (licence.is_none(), source.book && source.credit.is_none()) {
            (true, true) => "`license` and `credit`",
            (true, false) => "`license`",
            (false, true) => "`credit`",
            (false, false) => "",
        };
        if !wanted.is_empty() {
            let _ = write!(
                text,
                "\n{WANTING} Add {wanted} to this source in `sources.toml`.\n"
            );
        }
        for (name, licence) in &terms.files {
            let _ = write!(text, "\n`{name}`:\n\n");
            fenced(&mut text, licence);
        }
    }
    text
}

/// Adds text as it is, in a fence that is longer than any in the text.
fn fenced(to: &mut String, text: &str) {
    let mut fence = "```".to_owned();
    while text.contains(&fence) {
        fence.push('`');
    }
    let text = text.replace("\r\n", "\n");
    let _ = write!(to, "{fence}text\n{}\n{fence}\n", text.trim_matches('\n'));
}

/// A source that lacks something in `sources.toml` before its graph can be published.
#[derive(Debug, PartialEq, Eq)]
pub struct Wanting {
    pub address: String,
    pub license: bool,
    pub credit: bool,
}

impl Wanting {
    /// What to add to `sources.toml`, as an example.
    #[must_use]
    pub fn lines(&self) -> String {
        let mut text = String::new();
        if self.license {
            text += "    license = \"<its licence, such as CC-BY-4.0>\"\n";
        }
        if self.credit {
            text += "    credit = \"<who made it, as its licence page says>\"\n";
        }
        text
    }
}

/// The sources that a `CREDITS.md` says are not ready to publish.
#[must_use]
pub fn wanting(text: &str) -> Vec<Wanting> {
    let mut address = "";
    let mut found = Vec::new();
    for line in text.lines() {
        if let Some(name) = line
            .strip_prefix("## ")
            .filter(|n| n.starts_with("https://") || n.starts_with("isbn:"))
        {
            address = name;
        } else if let Some(wanted) = line.strip_prefix(WANTING) {
            found.push(Wanting {
                address: address.to_owned(),
                license: wanted.contains("`license`"),
                credit: wanted.contains("`credit`"),
            });
        }
    }
    found
}

/// A source that a version was made from, as its `CREDITS.md` names it.
#[derive(Debug, PartialEq, Eq)]
pub struct Origin {
    pub address: String,
    /// The full commit ID, or the SHA-256 of a book or website.
    pub id: String,
    pub book: bool,
}

/// The sources that a `CREDITS.md` names.
#[must_use]
pub fn origins(text: &str) -> Vec<Origin> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .windows(3)
        .filter_map(|lines| {
            let address = lines[0].strip_prefix("## ")?;
            let (what, id) = lines[2].strip_prefix("- Read at ")?.split_once(' ')?;
            Some(Origin {
                address: address.to_owned(),
                id: id.trim_matches('`').to_owned(),
                book: what == "SHA-256",
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;

    const MIT: &str = "Copyright (c) <A, B>\n\nPermission is hereby granted, free of charge, to any person\n\
                       obtaining a copy ... in all copies or substantial portions of the Software.\n";

    fn credits(entry: &str, terms: Terms) -> String {
        let sources = model::sources(&format!("[[source]]\n{entry}")).unwrap();
        let address = sources[0].repo.clone();
        write(&[(&sources[0], address, "abc", terms)])
    }

    fn files(files: &[(&str, &str)]) -> Terms {
        Terms {
            files: files
                .iter()
                .map(|(n, t)| ((*n).to_owned(), (*t).to_owned()))
                .collect(),
            named: None,
        }
    }

    const REPO: &str = "repo = \"https://github.com/a/b\"\npath = \"src\"\ntag = \"v{version}\"\n";

    #[test]
    fn a_licence_file_is_kept_whole() {
        let text = credits(REPO, files(&[("LICENSE.md", MIT)]));
        assert!(text.contains("- Licence: [MIT](https://spdx.org/licenses/MIT.html)"));
        assert!(text.contains(MIT.trim_end()), "{text}");
        assert_eq!(wanting(&text), []);
    }

    #[test]
    fn terms_that_are_not_known_need_a_person() {
        let closed = files(&[("LICENSE", "All rights reserved."), ("LICENSE-MIT", MIT)]);
        let text = credits(REPO, closed);
        let wanted = wanting(&text);
        assert_eq!(wanted[0].address, "https://github.com/a/b");
        assert!(wanted[0].license && !wanted[0].credit);
        let clause = format!("\"Commons Clause\" License Condition\n{MIT}");
        assert_eq!(known(&clause), None);
        assert_eq!(wanting(&credits(REPO, files(&[("NOTICE", "B")]))).len(), 1);
        assert_eq!(wanting(&credits(REPO, Terms::default())).len(), 1);
        let allowed = format!("{REPO}license = \"Used with permission of B\"\n");
        let text = credits(&allowed, files(&[("LICENSE", "All rights reserved.")]));
        assert!(text.contains("- Licence: Used with permission of B\n"));
        assert_eq!(wanting(&text), []);
    }

    #[test]
    fn a_package_file_names_the_licence_when_there_is_no_other() {
        assert_eq!(package_licence("{\"license\":\"MIT\"}").unwrap(), "MIT");
        assert_eq!(package_licence("{\"license\":\"proprietary\"}"), None);
        assert_eq!(package_licence("{\"license\":\"UNLICENSED\"}"), None);
        assert_eq!(package_licence("{}"), None);
        let named = Terms {
            files: Vec::new(),
            named: Some(("MIT".to_owned(), "composer.json")),
        };
        let text = credits(REPO, named);
        assert!(text.contains("as its `composer.json` says"), "{text}");
        assert_eq!(wanting(&text), []);
    }

    #[test]
    fn a_website_needs_a_licence_and_a_credit() {
        let site = "site = \"https://example.com/docs/\"\n";
        let wanted = &wanting(&credits(site, Terms::default()))[0];
        assert!(wanted.license && wanted.credit);
        assert_eq!(wanted.address, "https://example.com/docs/");
        let both = format!("{site}license = \"CC-BY-SA-2.5\"\ncredit = \"Some Contributors\"\n");
        let text = credits(&both, Terms::default());
        assert!(text.contains("https://creativecommons.org/licenses/by-sa/2.5/"));
        assert!(text.contains("under the same licence") && text.contains("- Credit: Some"));
        assert_eq!(wanting(&text), []);
        let isbn = credits("file = \"isbn:9781484200773\"\n", Terms::default());
        assert_eq!(wanting(&isbn)[0].address, "isbn:9781484200773");
    }

    #[test]
    fn licences_are_known_by_their_words() {
        for (text, name) in [
            (
                "GNU GENERAL PUBLIC LICENSE\n Version 3, 29 June 2007",
                "GPL-3.0",
            ),
            (
                "GNU LESSER GENERAL PUBLIC LICENSE\n Version 2.1",
                "LGPL-2.1",
            ),
            ("Apache License\n Version 2.0, January 2004", "Apache-2.0"),
            ("Attribution-ShareAlike 4.0 International", "CC-BY-SA-4.0"),
            (
                "Creative Commons Attribution 4.0 International",
                "CC-BY-4.0",
            ),
        ] {
            assert_eq!(known(text), Some(name));
        }
        assert_eq!(known("Attribution-NonCommercial 4.0 International"), None);
        for name in [
            "LICENSE",
            "license.md",
            "LICENCE.txt",
            "LICENSE-MIT",
            "COPYING.LESSER",
        ] {
            assert!(is_licence(name), "{name}");
        }
        for name in ["license.php", "licenses", "README.md"] {
            assert!(!is_licence(name), "{name}");
        }
    }
}
