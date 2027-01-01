//! `leopold add`: asks what to add, finds what it can by itself, and then runs every step.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::code::Language;
use crate::commands;
use crate::git::{self, Refs};
use crate::issue;
use crate::model::{self, Paths};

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
const READMES: [&str; 2] = ["README.md", "README.rst"];
/// Packages of Laravel whose page in its documentation has another name. An empty one has no page:
/// `helpers.md` is about the helpers of the framework.
const PAGES: [(&str, &str); 9] = [
    ("cashier-stripe", "billing"),
    ("cashier", "billing"),
    ("ai", "ai-sdk"),
    ("tinker", "artisan"),
    ("pail", "logging"),
    ("slack-notification-channel", "notifications"),
    ("vonage-notification-channel", "notifications"),
    ("workos", "starter-kits"),
    ("helpers", ""),
];
const SITES: &str = "A documentation website is another choice. Press Ctrl+C to start again.";

/// What the answers add up to.
#[derive(Default)]
struct Plan {
    name: String,
    version: String,
    sources: String,
    /// The ISBN of a book and the file that holds the person's copy of it.
    copy: Option<(String, PathBuf)>,
}

/// A source that is not a repository: a book or a website.
struct Outside {
    address: String,
    /// True for a live website, and false for a file.
    site: bool,
    copy: Option<PathBuf>,
    /// Its entries for `license` and `credit`. Empty when the person does not know them.
    rights: String,
}

impl Outside {
    fn source(&self) -> String {
        let kind = if self.site { "site" } else { "file" };
        commands::outside_source(kind, &self.address) + &self.rights
    }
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
        &[
            "A GitHub repository",
            "A PDF or EPUB book",
            "A documentation website",
        ],
        0,
    )? {
        0 => repository(input)?,
        1 => {
            let book = ask_book(input)?;
            alone(input, book)?
        }
        _ => {
            let site = ask_site(input)?;
            alone(input, site)?
        }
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
        let kept = folder.display().to_string();
        move |why: String| {
            format!("{why}\n\nThe project is kept in {kept}. To go on from here, run:\n{steps}")
        }
    };
    let both = format!("  leopold {name} {version}\n  leopold publish {name}");
    if let Some((isbn, copy)) = &plan.copy {
        git::read_from(&folder, isbn, copy).map_err(later(&both))?;
    }
    println!("building  {version}, which takes a minute, or longer for a website with many pages");
    let results = commands::import(&folder, version).map_err(later(&both))?;

    let publish = format!("  leopold publish {name}");
    if let Err(why) = commands::ready(&folder) {
        println!("\n{why}\n{publish}");
        return Ok(());
    }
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
    let commit = &refs.tags[&model::expand(&tag, &version)];
    let (files, composer) = git::peek(&code, commit, "composer.json")?;
    if !files
        .iter()
        .any(|f| has_ending(f, &["php"]) || Language::of_file(f).is_some())
    {
        println!(
            "Leopold does not read the language of this code yet. The graph will hold its documentation, \
             and the code as plain text."
        );
    }
    let usual = code_paths(composer.as_deref(), &files);
    let mut read = ask_paths(input, "Folders and files of the code", &usual, &files)?;

    let within = docs_paths(&files);
    let folder = within.iter().any(|p| !READMES.contains(&p.as_str()));
    let beside = if folder { None } else { docs_beside(&code) };
    let found = |what: &str| format!(" (found {what})");
    let inside = if within.is_empty() {
        String::new()
    } else {
        found(&within.join(", "))
    };
    let apart = beside.as_ref().map_or_else(String::new, |(address, page)| {
        found(
            &page
                .as_ref()
                .map_or_else(|| address.clone(), |page| format!("{page} in {address}")),
        )
    });
    let options = [
        &*format!("In the same repository{inside}"),
        &*format!("In another GitHub repository{apart}"),
        "In a PDF or EPUB book",
        "On a documentation website",
        "There is none to add",
    ];
    let usual = match (&beside, within.is_empty()) {
        (Some(_), _) => 1,
        (None, false) => 0,
        (None, true) => 4,
    };
    let mut after = String::new();
    let mut copy = None;
    match choose(input, "Where is the documentation?", &options, usual)? {
        // The whole repository is read already.
        0 if read.iter().any(String::is_empty) => {}
        0 => read.extend(ask_docs(input, &within, &files)?),
        1 => {
            let usual = beside.as_ref().map(|(address, _)| &**address);
            let (address, refs) = reachable(input, "Address of the documentation", usual)?;
            if address.eq_ignore_ascii_case(&code) {
                // `outer` drops this again when the whole repository is read.
                read.extend(ask_docs(input, &within, &files)?);
            } else {
                after = apart_source(input, &code, &version, &address, &refs)?;
            }
        }
        kind @ (2 | 3) => {
            let outside = if kind == 2 {
                ask_book(input)?
            } else {
                ask_site(input)?
            };
            after = outside.source();
            copy = outside.copy.map(|file| (outside.address, file));
        }
        _ => {}
    }
    let mut sources = commands::repository_source(&code, &list(read), "tag", &tag);
    if !after.is_empty() {
        sources = format!("{sources}\n{after}");
    }
    Ok(Plan {
        name: ask_name(input, usual_name(&code))?,
        version,
        sources,
        copy,
    })
}

/// Asks what to read of a repository that holds only documentation, and gives its entry in
/// `sources.toml`.
fn apart_source(
    input: &mut impl BufRead,
    code: &str,
    version: &str,
    address: &str,
    refs: &Refs,
) -> Result<String, String> {
    let usual = docs_branch(refs, version, same_versions(code, address));
    let question =
        format!("Branch that goes with {version} ({{major}} stands for its first number)");
    let branch = ask(input, &question, usual.as_deref(), |text| {
        let branch = model::expand(text, version);
        if refs.branches.contains_key(&branch) {
            Ok(text.to_owned())
        } else {
            Err(format!("There is no branch named {branch}."))
        }
    })?;
    let commit = &refs.branches[&model::expand(&branch, version)];
    let (files, _) = git::peek(address, commit, "")?;
    let page = page(code, address, &files).unwrap_or_else(|| ".".to_owned());
    let read = ask_docs(input, &[page], &files)?;
    Ok(commands::repository_source(
        address,
        &list(read),
        "branch",
        &branch,
    ))
}

fn ask_docs(
    input: &mut impl BufRead,
    usual: &[String],
    files: &[String],
) -> Result<Vec<String>, String> {
    ask_paths(
        input,
        "Folders and files of the documentation",
        usual,
        files,
    )
}

/// Asks for one path or more in a repository that has these files.
fn ask_paths(
    input: &mut impl BufRead,
    question: &str,
    usual: &[String],
    files: &[String],
) -> Result<Vec<String>, String> {
    let question = format!("{question}, with commas between them (. for everything)");
    let usual = Some(usual.join(", ")).filter(|u| !u.is_empty());
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    ask(input, &question, usual.as_deref(), |text| {
        let paths = text
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(model::folder)
            .collect::<Result<Vec<_>, _>>()?;
        if paths.is_empty() {
            return Err("Give at least one folder or file.".to_owned());
        }
        Paths::Many(paths.clone()).pick(&files)?;
        Ok(paths)
    })
}

/// A list of paths as `sources.toml` holds it. It is a list even for one path, so that the names in the
/// graph stay the same when another is added. What is inside another path is left out.
fn list(paths: Vec<String>) -> toml::Value {
    let mut kept: Vec<String> = Vec::new();
    for path in outer(paths) {
        kept.push(if path.is_empty() {
            ".".to_owned()
        } else {
            path
        });
    }
    kept.into()
}

/// The paths that are not the same as another or inside it. The whole repository is an empty path.
fn outer(paths: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let holds = |outer: &str, inner: &str| {
        outer.is_empty()
            || inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    for path in paths {
        if !kept.iter().any(|k| holds(k, &path)) {
            kept.retain(|k| !holds(&path, k));
            kept.push(path);
        }
    }
    kept
}

/// Writes folders that differ in one name as one path, such as `packages/*/src`, when there are three or
/// more. A repository of many packages would otherwise need a new path for each new package.
fn starred(paths: Vec<String>) -> Vec<String> {
    let star = |path: &str| {
        let parts: Vec<&str> = path.split('/').collect();
        match parts[..] {
            [top, _, last] => Some(format!("{top}/*/{last}")),
            _ => None,
        }
    };
    let stars: Vec<Option<String>> = paths.iter().map(|p| star(p)).collect();
    let mut kept = Vec::new();
    for (path, star) in paths.into_iter().zip(&stars) {
        let many = star.is_some() && stars.iter().filter(|s| *s == star).count() > 2;
        let path = star.clone().filter(|_| many).unwrap_or(path);
        if !kept.contains(&path) {
            kept.push(path);
        }
    }
    kept
}

/// The code of a PHP package, as its `composer.json` tells where classes and functions are. Without
/// one, the folder that usually holds the code.
fn code_paths(composer: Option<&str>, files: &[String]) -> Vec<String> {
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let there = |path: &String| Paths::Many(vec![path.clone()]).pick(&names).is_ok();
    let about: Value = composer
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    let mut paths = Vec::new();
    for kind in ["psr-4", "psr-0", "classmap", "files"] {
        texts(&about["autoload"][kind], &mut paths);
    }
    let paths = paths
        .iter()
        .filter_map(|p| match p.as_str() {
            "" => Some(String::new()),
            path => model::folder(path).ok(),
        })
        // Some projects also list what only their own tests use.
        .filter(|p| !matches!(p.split('/').next(), Some("tests" | "test")))
        .filter(there)
        .collect();
    let paths: Vec<String> = starred(outer(paths))
        .into_iter()
        .map(|p| if p.is_empty() { ".".to_owned() } else { p })
        .collect();
    if !paths.is_empty() {
        return paths;
    }
    // These files name a package of Go, Rust or JavaScript, so what is read has to hold them.
    let named = ["go.mod", "Cargo.toml", "package.json"];
    if named.iter().any(|name| names.contains(name)) {
        return vec![".".to_owned()];
    }
    let usual = ["src", "app"].map(str::to_owned);
    vec![usual
        .into_iter()
        .find(there)
        .unwrap_or_else(|| ".".to_owned())]
}

/// Every text in a value, however deep.
fn texts(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => found.push(text.clone()),
        Value::Array(all) => all.iter().for_each(|v| texts(v, found)),
        Value::Object(all) => all.values().for_each(|v| texts(v, found)),
        _ => {}
    }
}

/// A project of only a book or a website.
fn alone(input: &mut impl BufRead, outside: Outside) -> Result<Plan, String> {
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
        sources: outside.source(),
        copy: outside.copy.map(|file| (outside.address, file)),
    })
}

/// Asks for the licence of a book or a website and whom to credit. A graph can be built without them,
/// and not published.
fn ask_rights(input: &mut impl BufRead) -> Result<String, String> {
    let question = "Its licence, such as CC-BY-4.0. It is needed to publish the graph";
    let license = ask(input, question, Some("unknown"), |text| {
        model::words("license", text)
    })?;
    if license.eq_ignore_ascii_case("unknown") {
        return Ok(String::new());
    }
    let credit = ask(
        input,
        "Whom to credit, as its licence page says",
        None,
        |text| model::words("credit", text),
    )?;
    Ok(commands::rights(&license, &credit))
}

fn ask_site(input: &mut impl BufRead) -> Result<Outside, String> {
    println!(
        "If the website offers its documentation as a .zip or .tar.gz, give the address of that file. It \
         is faster to read.\nOtherwise give the address of the website. Leopold reads every page under \
         it, so check that its terms allow that."
    );
    let question = "Address, which may hold {version} or {major}";
    let (address, site) = ask(input, question, None, site_address)?;
    Ok(Outside {
        address,
        site,
        copy: None,
        rights: ask_rights(input)?,
    })
}

/// The address of a website, or of a download of one. Gives true for a live website.
fn site_address(text: &str) -> Result<(String, bool), String> {
    let lower = text.to_ascii_lowercase();
    if has_ending(&lower, &["pdf", "epub"]) {
        return Err(
            "This is a book, which is another choice. Press Ctrl+C to start again.".to_owned(),
        );
    }
    let download = [".zip", ".tar.gz", ".tgz"]
        .iter()
        .any(|e| lower.ends_with(e));
    if download {
        model::book_address(text)?;
    } else {
        if !text.starts_with("https://") {
            return Err("Give an address that starts with https://.".to_owned());
        }
        model::public_address("The address", text)?;
    }
    Ok((text.to_owned(), !download))
}

fn ask_book(input: &mut impl BufRead) -> Result<Outside, String> {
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
    Ok(Outside {
        address,
        site: false,
        copy,
        rights: ask_rights(input)?,
    })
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
            "This does not look like the address of a PDF or EPUB. {SITES}"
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
                 {SITES}"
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

/// The documentation in the repository of the code: its folders, or else its README.
fn docs_paths(files: &[String]) -> Vec<String> {
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let has_pages = |path: &&str| {
        Paths::Many(vec![(*path).to_owned()])
            .pick(&names)
            .is_ok_and(|found| {
                found.iter().any(|(_, f)| {
                    has_ending(f, &["md", "rst", "pdf", "epub"]) || f.ends_with("/conf.py")
                })
            })
    };
    let top = ["docs", "doc", "Doc", "documentation"]
        .into_iter()
        .find(has_pages);
    let packages = Some("packages/*/docs").filter(has_pages);
    let found: Vec<String> = top.into_iter().chain(packages).map(str::to_owned).collect();
    let first = READMES.iter().find(|name| names.contains(name));
    match first {
        Some(first) if found.is_empty() => vec![(*first).to_owned()],
        _ => found,
    }
}

fn has_ending(file: &str, endings: &[&str]) -> bool {
    Path::new(file)
        .extension()
        .is_some_and(|e| endings.iter().any(|wanted| e.eq_ignore_ascii_case(wanted)))
}

/// A repository of the same owner that holds the documentation, when there is one, and the page in it
/// that is about this code when only that page is.
fn docs_beside(code: &str) -> Option<(String, Option<String>)> {
    let (owner, _) = code.rsplit_once('/')?;
    let (address, refs) = [format!("{owner}/docs"), format!("{code}-docs")]
        .into_iter()
        .filter(|address| address != code)
        .find_map(|address| git::refs(&address).ok().map(|refs| (address, refs)))?;
    if same_versions(code, &address) {
        return Some((address, None));
    }
    let (files, _) = git::peek(&address, refs.branches.get(refs.main.as_ref()?)?, "").ok()?;
    let page = page(code, &address, &files)?;
    Some((address, Some(page)))
}

/// The page about a package in the documentation of its owner's main project.
fn page(code: &str, docs: &str, files: &[String]) -> Option<String> {
    if same_versions(code, docs) {
        return None;
    }
    let (_, name) = issue::owner_and_name(issue::slug(code)?).ok()?;
    let name = name.to_ascii_lowercase();
    let odd = PAGES.iter().find(|(package, _)| {
        docs.eq_ignore_ascii_case("https://github.com/laravel/docs") && *package == name
    });
    let page = match odd {
        Some((_, page)) => format!("{page}.md"),
        None => format!("{name}.md"),
    };
    files.contains(&page).then_some(page)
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
        .find(|pattern| refs.branches.contains_key(&model::expand(pattern, version)))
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
            branches: branches
                .iter()
                .map(|b| ((*b).to_owned(), String::new()))
                .collect(),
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
            .contains("website"));
        assert_eq!(
            book_address("978-1-4842-0077-3").as_deref(),
            Ok("isbn:9781484200773")
        );
        assert!(book_address("https://example.com/a.epub").is_ok());
        assert!(book_address("~/a.pdf").is_err());

        let site = |text: &str| site_address(text).map(|(_, live)| live);
        assert_eq!(site("https://nodejs.org/api/"), Ok(true));
        assert_eq!(
            site("https://example.com/{version}/manual.tar.gz"),
            Ok(false)
        );
        assert!(site("https://example.com/a.pdf").is_err() && site("/home/me/site").is_err());
    }

    #[test]
    fn the_code_is_where_composer_says() {
        let files =
            ["src/a.php", "src/helpers.php", "functions.php", "README.md"].map(str::to_owned);
        let composer = r#"{"autoload": {"psr-4": {"A\\": "src/", "B\\": ["src/b/", "gone/"]},
                           "files": ["src/helpers.php", "functions.php"]},
                           "autoload-dev": {"psr-4": {"T\\": "tests/"}}}"#;
        assert_eq!(code_paths(Some(composer), &files), ["src", "functions.php"]);
        assert_eq!(code_paths(None, &files), ["src"]);
        assert_eq!(code_paths(Some("[]"), &files[2..]), ["."]);
        assert_eq!(
            code_paths(None, &["go.mod", "src/a.go"].map(str::to_owned)),
            ["."]
        );
        assert_eq!(docs_paths(&files), [READMES[0]]);

        let paths = [
            "a/x/src", "b/x/src", "a/y/src", "b/y/src", "a/z/src", "c.php",
        ];
        let found = starred(paths.map(str::to_owned).to_vec());
        assert_eq!(found, ["a/*/src", "b/x/src", "b/y/src", "c.php"]);
    }

    #[test]
    fn a_package_has_one_page_in_the_documentation_of_its_owner() {
        let files = ["horizon.md", "billing.md", "helpers.md"].map(str::to_owned);
        let found = |name| {
            let code = format!("https://github.com/laravel/{name}");
            page(&code, "https://github.com/laravel/docs", &files)
        };
        assert_eq!(found("horizon").as_deref(), Some("horizon.md"));
        assert_eq!(found("cashier-stripe").as_deref(), Some("billing.md"));
        for none in ["framework", "helpers", "pint"] {
            assert_eq!(found(none), None, "{none}");
        }
    }
}
