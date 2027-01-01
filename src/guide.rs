//! `leopold add`: asks what to add, finds what it can by itself, and then runs every step.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use crate::commands::{self, New};
use crate::git::{self, Refs};
use crate::{issue, model};

/// How projects usually tag their releases.
const TAGS: [&str; 2] = ["v{version}", "{version}"];
/// How projects usually name the documentation branch of a release.
const BRANCHES: [&str; 5] = [
    "{major}.x",
    "v{major}.x",
    "{major}",
    "v{major}",
    "{version}",
];
/// Names of repositories that say nothing about the project. Its owner does.
const GENERIC: [&str; 3] = ["framework", "core", "src"];
const NO_SITES: &str = "Leopold cannot read documentation websites yet.";

/// What the answers add up to.
#[derive(Default)]
struct Plan {
    name: String,
    version: String,
    sources: String,
    /// The ISBN of a book and the file that holds the person's copy of it.
    copy: Option<(String, PathBuf)>,
}

struct Book {
    address: String,
    copy: Option<PathBuf>,
}

/// Asks for a project, then makes it, builds its graph and publishes it when the person agrees.
///
/// # Errors
/// When the answers end early or a step fails. Nothing is made before the last question.
pub fn add(input: &mut impl BufRead) -> Result<(), String> {
    // Found out now, because the build would otherwise stop after every question is answered.
    let home = crate::tracker::home().unwrap_or_else(|| PathBuf::from("."));
    git::identity(&home)?;

    let plan = match choose(
        input,
        "What do you want to add?",
        &["A GitHub repository", "A PDF or EPUB book"],
        0,
    )? {
        0 => repository(input)?,
        _ => lone_book(input)?,
    };
    println!("\n{}", plan.sources.trim_end());
    if !yes(
        input,
        &format!("\nBuild {} {} from this?", plan.name, plan.version),
        true,
    )? {
        println!("Nothing was made.");
        return Ok(());
    }
    run(input, &plan)
}

fn run(input: &mut impl BufRead, plan: &Plan) -> Result<(), String> {
    let (name, version) = (&plan.name, &plan.version);
    let folder = commands::start(name, &plan.sources)?;
    let later = |steps: &str| {
        let steps = steps.to_owned();
        move |why: String| {
            format!("{why}\n\nThe project is kept. To go on from here, run:\n{steps}")
        }
    };
    let both = format!("  leopold {name} {version}\n  leopold publish {name}");
    if let Some((isbn, copy)) = &plan.copy {
        git::read_from(&folder, isbn, copy).map_err(later(&both))?;
    }
    println!("building  {version}, which can take a minute");
    let results = commands::import(&folder, version).map_err(later(&both))?;

    let publish = format!("  leopold publish {name}");
    let place = commands::usual(&folder).unwrap_or_else(|| name.clone());
    println!(
        "\nPublishing makes the public repository {place} on GitHub. Anyone can see the graph, and the \
         name and email you set in git."
    );
    if !yes(input, "Publish it now?", false)? {
        println!("Not published. To do it later, run:\n{publish}");
        return Ok(());
    }
    commands::publish(&folder, None).map_err(later(&publish))?;
    commands::answer(&folder, version, &results)
}

fn repository(input: &mut impl BufRead) -> Result<Plan, String> {
    let (code, refs) = reachable(input, "Address of the repository", None)?;
    let tag = tag_pattern(input, &refs)?;
    let latest = newest(&refs, &tag).unwrap_or_default();
    let version = ask(input, "Version to build", Some(&latest), |text| {
        let text = text.strip_prefix('v').unwrap_or(text);
        model::version(text)?;
        let name = model::expand(&tag, text);
        if refs.tags.contains_key(&name) {
            Ok(text.to_owned())
        } else {
            Err(format!("There is no release tagged {name}."))
        }
    })?;
    println!("Looking at its files...");
    let files = git::names(&code, &refs.tags[&model::expand(&tag, &version)])?;
    if !files.iter().any(|f| has_ending(f, &["php"])) {
        println!(
            "Leopold reads only PHP code so far, and this repository has none. The graph will hold its \
             documentation and no code."
        );
    }

    let mut new = New {
        tag: &tag,
        ..New::of(&code)
    };
    let mut book = None;
    let mut docs = None;
    let within = docs_folder(&files);
    let beside = if within.is_some() {
        None
    } else {
        docs_repository(&code)
    };
    let inside = within.map_or_else(
        || "In the same repository".to_owned(),
        |folder| format!("In the same repository (found {folder}/)"),
    );
    let apart = beside.as_deref().map_or_else(
        || "In another GitHub repository".to_owned(),
        |found| format!("In another GitHub repository (found {found})"),
    );
    let usual = match (within, &beside) {
        (Some(_), _) => 0,
        (None, Some(_)) => 1,
        (None, None) => 3,
    };
    let options = [
        &*inside,
        &*apart,
        "In a PDF or EPUB book",
        "There is none to add",
    ];
    let mut all = false;
    match choose(input, "Where is the documentation?", &options, usual)? {
        0 => all = true,
        1 => {
            let (address, refs) =
                reachable(input, "Address of the documentation", beside.as_deref())?;
            if address.eq_ignore_ascii_case(&code) {
                all = true;
            } else {
                let usual = docs_branch(&refs, &version, same_versions(&code, &address));
                let question = format!(
                    "Branch that goes with {version} ({{major}} stands for its first number)"
                );
                let branch = ask(input, &question, usual.as_deref(), |text| {
                    let branch = model::expand(text, &version);
                    if refs.branches.contains(&branch) {
                        Ok(text.to_owned())
                    } else {
                        Err(format!("There is no branch named {branch}."))
                    }
                })?;
                docs = Some((address, branch));
            }
        }
        2 => book = Some(ask_book(input)?),
        _ => {}
    }
    let path;
    if all {
        println!(
            "Leopold will read the whole repository, which holds the code and the documentation."
        );
        new.path = ".";
    } else {
        let usual = ["src/", "app/"]
            .into_iter()
            .find(|folder| files.iter().any(|f| f.starts_with(folder)))
            .map_or(".", |folder| folder.trim_end_matches('/'));
        path = ask(
            input,
            "Folder that holds the code (. for all of it)",
            Some(usual),
            |text| {
                let folder = model::folder(text)?;
                if folder.is_empty() {
                    return Ok(".".to_owned());
                }
                let inside = format!("{folder}/");
                if files.iter().any(|f| f.starts_with(&inside)) {
                    Ok(folder)
                } else {
                    Err(format!("The repository has no folder {folder}."))
                }
            },
        )?;
        new.path = &path;
    }
    if let Some((address, branch)) = &docs {
        new.docs = Some(address);
        new.branch = branch;
    }
    let mut sources = new.sources();
    let mut copy = None;
    if let Some(book) = book {
        sources = format!("{sources}\n{}", commands::book_source(&book.address));
        copy = book.copy.map(|file| (book.address, file));
    }
    Ok(Plan {
        name: ask_name(input, usual_name(&code))?,
        version,
        sources,
        copy,
    })
}

fn lone_book(input: &mut impl BufRead) -> Result<Plan, String> {
    let book = ask_book(input)?;
    let name = ask_name(input, None)?;
    let version = ask(
        input,
        "Version, any number you choose",
        Some("1.0"),
        |text| model::version(text).map(|()| text.to_owned()),
    )?;
    Ok(Plan {
        name,
        version,
        sources: commands::book_source(&book.address),
        copy: book.copy.map(|file| (book.address, file)),
    })
}

fn ask_book(input: &mut impl BufRead) -> Result<Book, String> {
    let address = ask(
        input,
        "Web address of the PDF or EPUB, or its ISBN if the file is on this computer",
        None,
        book_address,
    )?;
    let copy = if address.starts_with("isbn:") {
        Some(ask(
            input,
            "Path of the file on this computer",
            None,
            |text| {
                let path = match (text.strip_prefix("~/"), crate::tracker::home()) {
                    (Some(rest), Some(home)) => home.join(rest),
                    _ => PathBuf::from(text),
                };
                let full = path.canonicalize().ok().filter(|p| p.is_file());
                full.ok_or_else(|| "There is no such file.".to_owned())
            },
        )?)
    } else {
        None
    };
    Ok(Book { address, copy })
}

fn book_address(text: &str) -> Result<String, String> {
    let digits: String = text
        .trim_start_matches("isbn:")
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .collect();
    let number = digits
        .trim_end_matches('X')
        .bytes()
        .all(|b| b.is_ascii_digit());
    if number && matches!(digits.len(), 10 | 13) {
        let isbn = format!("isbn:{digits}");
        return model::book_address(&isbn).map(|()| isbn);
    }
    if !text.starts_with("https://") {
        return Err("Give an address that starts with https://, or an ISBN.".to_owned());
    }
    model::book_address(text)?;
    let lower = text.to_ascii_lowercase();
    if lower.contains("pdf") || lower.contains("epub") {
        Ok(text.to_owned())
    } else {
        Err(format!(
            "This does not look like the address of a PDF or EPUB. {NO_SITES}"
        ))
    }
}

fn ask_name(input: &mut impl BufRead, usual: Option<String>) -> Result<String, String> {
    ask(input, "Name of the project", usual.as_deref(), |text| {
        // It also becomes the name of the repository on GitHub.
        issue::owner_and_name(&format!("x/{text}"))
            .map_err(|_| "A name has only letters, digits, dots, dashes and underscores.")?;
        commands::free(text).map(|_| text.to_owned())
    })
}

/// Asks for a repository on GitHub until one can be read, and gives its address and what it holds.
fn reachable(
    input: &mut impl BufRead,
    question: &str,
    usual: Option<&str>,
) -> Result<(String, Refs), String> {
    ask(input, question, usual, |text| {
        let address = github_address(text).ok_or_else(|| {
            format!(
                "Give the address of a GitHub repository, such as https://github.com/laravel/framework. \
                 {NO_SITES}"
            )
        })?;
        println!("Looking at {address}...");
        let refs = git::refs(&address).map_err(|why| {
            format!(
                "It cannot be read. Check the address, and that the repository is public.\n{why}"
            )
        })?;
        Ok((address, refs))
    })
}

/// The address of a repository on GitHub, from any way a person may write or copy it.
fn github_address(text: &str) -> Option<String> {
    let rest = ["git@github.com:", "https://", "http://"]
        .iter()
        .find_map(|start| text.strip_prefix(start))
        .unwrap_or(text);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let host = rest.strip_prefix("github.com/");
    if host.is_none() && text.contains("://") {
        return None;
    }
    let rest = host.unwrap_or(rest).split(['?', '#']).next()?;
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let (owner, name) = (parts.next()?, parts.next()?);
    // A site without https://, such as laravel.com/docs, is not an owner and a name.
    if host.is_none() && (owner.contains('.') || parts.next().is_some()) {
        return None;
    }
    let slug = format!("{owner}/{}", name.strip_suffix(".git").unwrap_or(name));
    issue::owner_and_name(&slug).ok()?;
    Some(format!("https://github.com/{slug}"))
}

fn tag_pattern(input: &mut impl BufRead, refs: &Refs) -> Result<String, String> {
    let order = |pattern: &&str| newest(refs, pattern).map(|v| numbers(&v));
    let best = TAGS.iter().rev().copied().max_by_key(order);
    if let Some(found) = best.filter(|p| newest(refs, p).is_some()) {
        return Ok(found.to_owned());
    }
    if refs.tags.is_empty() {
        return Err(
            "This repository has no release tags, and Leopold needs one to build.".to_owned(),
        );
    }
    let some: Vec<&str> = refs.tags.keys().rev().take(5).map(String::as_str).collect();
    println!(
        "Its releases are not tagged like v1.2.0. Some of its tags: {}",
        some.join(", ")
    );
    ask(
        input,
        "How are they tagged? Write {version} for the number, such as release-{version}",
        None,
        |text| match newest(refs, text) {
            Some(_) => Ok(text.to_owned()),
            None => Err("No finished release has a tag like that.".to_owned()),
        },
    )
}

/// The highest finished version among the tags. Betas and release candidates do not count.
fn newest(refs: &Refs, pattern: &str) -> Option<String> {
    let (before, after) = pattern.split_once("{version}")?;
    refs.tags
        .keys()
        .filter_map(|tag| tag.strip_prefix(before)?.strip_suffix(after))
        .filter(|v| v.split('.').all(|n| n.parse::<u64>().is_ok()) && model::version(v).is_ok())
        .max_by_key(|v| numbers(v))
        .map(str::to_owned)
}

fn numbers(version: &str) -> Vec<u64> {
    version.split('.').filter_map(|n| n.parse().ok()).collect()
}

/// The folder at the top of a repository that holds its documentation.
fn docs_folder(files: &[String]) -> Option<&'static str> {
    ["docs", "doc", "documentation"].into_iter().find(|folder| {
        files.iter().any(|f| {
            f.strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
                && has_ending(f, &["md", "pdf", "epub"])
        })
    })
}

fn has_ending(file: &str, endings: &[&str]) -> bool {
    Path::new(file)
        .extension()
        .is_some_and(|e| endings.iter().any(|wanted| e.eq_ignore_ascii_case(wanted)))
}

/// A repository of the same owner that usually holds the documentation, when there is one.
fn docs_repository(code: &str) -> Option<String> {
    let (owner, _) = code.rsplit_once('/')?;
    [format!("{owner}/docs"), format!("{code}-docs")]
        .into_iter()
        .find(|address| address != code && git::refs(address).is_ok())
}

/// True when the branches of the documentation follow the versions of this code. The documentation of
/// an owner's main project also describes its packages, which have versions of their own: branch 5.x
/// of laravel/docs is not about Horizon 5.
fn same_versions(code: &str, docs: &str) -> bool {
    let parts = |address| issue::owner_and_name(issue::slug(address)?).ok();
    let (Some((owner, code)), Some((_, docs))) = (parts(code), parts(docs)) else {
        return false;
    };
    let [owner, code, docs] = [owner, code, docs].map(str::to_ascii_lowercase);
    docs.contains(&code) || code == owner || GENERIC.contains(&code.as_str())
}

/// The branch to read for a version. It is a pattern that also fits later versions when the branches
/// follow them, and otherwise the main branch.
fn docs_branch(refs: &Refs, version: &str, follows: bool) -> Option<String> {
    BRANCHES
        .iter()
        .filter(|_| follows)
        .find(|pattern| refs.branches.contains(&model::expand(pattern, version)))
        .map(|pattern| (*pattern).to_owned())
        .or_else(|| refs.main.clone())
}

fn usual_name(code: &str) -> Option<String> {
    let (owner, name) = issue::owner_and_name(issue::slug(code)?).ok()?;
    let name = if GENERIC.contains(&name.to_ascii_lowercase().as_str()) {
        owner
    } else {
        name
    };
    Some(name.to_ascii_lowercase()).filter(|name| commands::free(name).is_ok())
}

/// Asks until `check` accepts the answer. Enter alone gives `usual`.
fn ask<T>(
    input: &mut impl BufRead,
    question: &str,
    usual: Option<&str>,
    check: impl Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    loop {
        match usual {
            Some(usual) => print!("{question} [{usual}]: "),
            None => print!("{question}: "),
        }
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let read = input.read_line(&mut line).map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("\nStopped, because there was no answer.".to_owned());
        }
        let answer = match (line.trim(), usual) {
            ("", Some(usual)) => usual,
            ("", None) => continue,
            (answer, _) => answer,
        };
        match check(answer) {
            Ok(value) => return Ok(value),
            Err(why) => println!("{why}"),
        }
    }
}

/// Gives the number of the option, counted from 0.
fn choose(
    input: &mut impl BufRead,
    question: &str,
    options: &[&str],
    usual: usize,
) -> Result<usize, String> {
    println!("\n{question}");
    for (i, option) in options.iter().enumerate() {
        println!("  {}. {option}", i + 1);
    }
    let usual = (usual + 1).to_string();
    ask(input, "Number", Some(&usual), |text| {
        text.parse::<usize>()
            .ok()
            .filter(|n| (1..=options.len()).contains(n))
            .map(|n| n - 1)
            .ok_or_else(|| format!("Enter a number from 1 to {}.", options.len()))
    })
}

fn yes(input: &mut impl BufRead, question: &str, usual: bool) -> Result<bool, String> {
    let usual = if usual { "yes" } else { "no" };
    ask(input, question, Some(usual), |text| {
        match text.to_ascii_lowercase().as_str() {
            "y" | "yes" => Ok(true),
            "n" | "no" => Ok(false),
            _ => Err("Enter yes or no.".to_owned()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(tags: &[&str], branches: &[&str]) -> Refs {
        Refs {
            tags: tags
                .iter()
                .map(|t| ((*t).to_owned(), String::new()))
                .collect(),
            branches: branches.iter().map(|b| (*b).to_owned()).collect(),
            main: Some("main".to_owned()),
        }
    }

    #[test]
    fn a_repository_is_read_however_it_is_written() {
        for text in [
            "https://github.com/a/b",
            "http://www.github.com/a/b/",
            "github.com/a/b.git",
            "git@github.com:a/b.git",
            "https://github.com/a/b/tree/main/docs?x#y",
            "a/b",
        ] {
            assert_eq!(
                github_address(text).as_deref(),
                Some("https://github.com/a/b"),
                "{text}"
            );
        }
        for text in [
            "https://laravel.com/docs",
            "laravel.com/docs",
            "laravel",
            "https://github.com/a",
            "a/b/c",
        ] {
            assert_eq!(github_address(text), None, "{text}");
        }
    }

    #[test]
    fn the_newest_release_is_the_highest_finished_one() {
        let refs = refs(&["v1.9.0", "v1.10.0", "v2.0.0-beta.1", "0.1", "v3"], &[]);
        assert_eq!(newest(&refs, "v{version}").as_deref(), Some("3"));
        assert_eq!(newest(&refs, "{version}").as_deref(), Some("0.1"));
        assert_eq!(newest(&refs, "release-{version}"), None);
        assert_eq!(
            tag_pattern(&mut &b""[..], &refs).as_deref(),
            Ok("v{version}")
        );
    }

    #[test]
    fn the_documentation_branch_fits_the_version() {
        let found = |branches: &[&str]| docs_branch(&refs(&[], branches), "12.1.0", true).unwrap();
        assert_eq!(found(&["12.x", "main"]), "{major}.x");
        assert_eq!(found(&["v12", "main"]), "v{major}");
        assert_eq!(found(&["11.x", "main"]), "main");

        let refs = refs(&[], &["5.x", "main"]);
        for (code, branch) in [("framework", "{major}.x"), ("horizon", "main")] {
            let code = format!("https://github.com/laravel/{code}");
            let follows = same_versions(&code, "https://github.com/laravel/docs");
            assert_eq!(
                docs_branch(&refs, "5.0.0", follows).as_deref(),
                Some(branch)
            );
        }
    }

    #[test]
    fn a_website_is_not_taken_for_a_book() {
        assert!(book_address("https://laravel.com/docs")
            .unwrap_err()
            .contains("websites"));
        assert_eq!(
            book_address("978-1-4842-0077-3").as_deref(),
            Ok("isbn:9781484200773")
        );
        assert!(book_address("https://example.com/a.epub").is_ok());
        assert!(book_address("~/a.pdf").is_err());
    }
}
