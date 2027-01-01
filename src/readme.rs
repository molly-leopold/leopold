//! `README.md` on the front page of a published project: what the graphs are and what they were made
//! from.

use std::cmp::Reverse;
use std::fmt::Write;
use std::fs;
use std::path::Path;

use crate::book::sha256;
use crate::issue;
use crate::model::{Paths, Source};
use crate::{credits, git};

pub const FILE: &str = "README.md";

/// Starts the last line, which ends in the SHA-256 of all that is above it. A file that no longer
/// matches was changed by a person, and is theirs.
const MARK: &str =
    "<!-- Leopold keeps this file up to date. Once you change it, Leopold leaves it alone. ";

/// What was done about the file.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    Saved,
    Same,
    /// A person wrote or changed it, so it was left as it is.
    Theirs,
}

/// Writes the file for what the project's history holds, and saves it there.
///
/// # Errors
/// When git has no name to save with, or the file cannot be read or written.
pub fn save(project: &Path, name: &str, sources: &[Source]) -> Result<Done, String> {
    let failed = |e: std::io::Error| format!("{FILE}: {e}");
    for entry in fs::read_dir(project).map_err(failed)? {
        let other = entry.map_err(failed)?.file_name();
        let lower = other.to_string_lossy().to_ascii_lowercase();
        if other != FILE && (lower == "readme" || lower.starts_with("readme.")) {
            return Ok(Done::Theirs);
        }
    }
    let file = project.join(FILE);
    if file.exists() && !ours(&String::from_utf8_lossy(&fs::read(&file).map_err(failed)?)) {
        return Ok(Done::Theirs);
    }
    let mut versions: Vec<(String, Vec<credits::Origin>)> = git::all_saved(project)?
        .iter()
        .filter_map(|f| f.strip_suffix("/nodes.jsonl"))
        .map(|version| {
            let text = git::saved(project, &format!("{version}/{}", credits::FILE));
            let origins = credits::origins(&text.unwrap_or_default());
            (version.to_owned(), origins)
        })
        .collect();
    versions.sort_by_cached_key(|(version, _)| Reverse(order(version)));
    let text = write(name, sources, &versions);

    let saved = [FILE.to_owned()];
    if git::saved(project, FILE).as_deref() == Some(text.trim_end())
        && !git::changed(project, &saved)?
    {
        return Ok(Done::Same);
    }
    git::identity(project)?;
    fs::write(&file, text).map_err(failed)?;
    if !git::changed(project, &saved)? {
        return Ok(Done::Same);
    }
    git::save(project, &format!("Update {FILE}"), &saved)?;
    Ok(Done::Saved)
}

/// True when the text is as Leopold wrote it.
fn ours(text: &str) -> bool {
    let text = text.replace("\r\n", "\n");
    text.rsplit_once(MARK)
        .is_some_and(|(above, sum)| sum.trim_end() == format!("{} -->", sha256(above.as_bytes())))
}

/// Puts versions in order by their numbers. A beta comes before the version it leads to.
fn order(version: &str) -> (Vec<u64>, bool, String) {
    let (numbers, rest) = version
        .find(|c: char| c != '.' && !c.is_ascii_digit())
        .map_or((version, ""), |at| version.split_at(at));
    let numbers = numbers.split('.').filter_map(|n| n.parse().ok()).collect();
    (numbers, rest.is_empty(), rest.to_owned())
}

/// The text of the file. Each version comes with the sources that its `CREDITS.md` names.
fn write(name: &str, sources: &[Source], versions: &[(String, Vec<credits::Origin>)]) -> String {
    let what = if sources.iter().any(|s| !s.book) {
        "documentation and code"
    } else {
        "documentation"
    };
    // An ISBN stands for a book that the person has, which may not be public.
    let public = if sources.iter().any(|s| s.repo.starts_with("isbn:")) {
        ""
    } else {
        "publicly available "
    };
    let mut text = format!(
        "# {name}\n\n\
         This repository is the output of {public}{what} processed by \
         [Leopold](https://github.com/molly-leopold/leopold). Leopold turns the sources below into a graph: \
         lists of their names, headings and words, with the place of each and the links between them.\n\n\
         It is not the original, and the authors of the sources did not make or approve it. \
         For the full text, go to the sources.\n\n## Sources\n\n"
    );
    for source in sources {
        let _ = write!(text, "- {}", linked(&source.repo));
        let paths = match &source.path {
            Paths::One(path) => std::slice::from_ref(path),
            Paths::Many(paths) => paths,
        };
        let paths: Vec<String> = paths
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| format!("`{p}`"))
            .collect();
        if !paths.is_empty() {
            let _ = write!(text, ": {}", paths.join(", "));
        }
        text.push('\n');
    }
    text += "\n## Versions\n\n| Version | Made from exactly | Licences |\n| --- | --- | --- |\n";
    for (version, origins) in versions {
        let origins: Vec<String> = origins.iter().map(exact).collect();
        let _ = writeln!(
            text,
            "| [{version}]({version}) | {} | [{file}]({version}/{file}) |",
            origins.join("<br>"),
            file = credits::FILE
        );
    }
    text += "\n[What a graph holds](https://github.com/molly-leopold/leopold#what-a-graph-holds) \
             explains the files in each folder.\n\n";
    let sum = sha256(text.as_bytes());
    let _ = writeln!(text, "{MARK}{sum} -->");
    text
}

/// A source with a link to it. An ISBN has no address, and one with `{version}` leads nowhere.
fn linked(address: &str) -> String {
    if let Some(slug) = issue::slug(address) {
        format!("[{slug}](https://github.com/{slug})")
    } else if address.starts_with("https://") && !address.contains('{') {
        format!("<{address}>")
    } else {
        format!("`{address}`")
    }
}

/// A source with the commit or SHA-256 that a version was made from.
fn exact(origin: &credits::Origin) -> String {
    let id = &origin.id;
    let short = id.get(..7).unwrap_or(id);
    if origin.book {
        format!("{}, SHA-256 `{id}`", linked(&origin.address))
    } else if let Some(slug) = issue::slug(&origin.address) {
        format!("[{slug} at `{short}`](https://github.com/{slug}/tree/{id})")
    } else {
        format!("{} at `{id}`", linked(&origin.address))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;

    #[test]
    fn a_source_leads_to_its_exact_commit() {
        let sources = model::sources(
            "[[source]]\nrepo = \"https://github.com/you/code.git\"\npath = [\"src\", \"a/*\"]\ntag = \"v{version}\"\n\
             [[source]]\nfile = \"https://example.com/{version}.pdf\"\n",
        )
        .unwrap();
        let id = "8ea23ed9a48a0c08962314761dbd91cdd57fee7e";
        let origin = |address: &str, book| credits::Origin {
            address: address.to_owned(),
            id: id.to_owned(),
            book,
        };
        let origins = vec![
            origin("https://github.com/you/code.git", false),
            origin("https://example.com/1.0.pdf", true),
        ];
        let text = write("code", &sources, &[("1.0".to_owned(), origins)]);
        for part in [
            "output of publicly available documentation and code processed by [Leopold]",
            "- [you/code](https://github.com/you/code): `src`, `a/*`\n- `https://example.com/{version}.pdf`\n",
            &format!(
                "| [1.0](1.0) | [you/code at `8ea23ed`](https://github.com/you/code/tree/{id})<br>\
                 <https://example.com/1.0.pdf>, SHA-256 `{id}` | [CREDITS.md](1.0/CREDITS.md) |"
            ),
        ] {
            assert!(text.contains(part), "{part} is not in {text}");
        }
        assert!(ours(&text) && ours(&text.replace('\n', "\r\n")));
        assert!(!ours(&text.replace("original", "first")) && !ours("# code\n"));
    }

    #[test]
    fn a_book_known_by_its_isbn_is_not_called_public() {
        let sources = model::sources("[[source]]\nfile = \"isbn:9781484200773\"\n").unwrap();
        let text = write("book", &sources, &[]);
        assert!(
            text.contains("output of documentation processed by"),
            "{text}"
        );
        assert!(text.contains("- `isbn:9781484200773`\n"), "{text}");
    }

    #[test]
    fn the_newest_version_comes_first() {
        let mut versions = ["9.1.0", "10.0.0-beta1", "10.0.0", "9.10.0"];
        versions.sort_by_cached_key(|v| Reverse(order(v)));
        assert_eq!(versions, ["10.0.0", "10.0.0-beta1", "9.10.0", "9.1.0"]);
    }
}
