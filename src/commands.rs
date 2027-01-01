//! What each command does, and what it prints.

use std::fs;
use std::path::{is_separator, Path, PathBuf};

use crate::issue::{self, Ask};
use crate::model::{self, Change};
use crate::project::{self, Recorded};
use crate::tracker::{self, List};
use crate::{credits, git, github, readme};

/// The repository that watches the sources and holds the issues, unless the git setting
/// `leopold.issues` names another.
const ISSUES: &str = "molly-leopold/leopold";
/// Who owns the graph repositories, unless the git setting `leopold.owner` names another.
const OWNER: &str = "molly-leopold";
/// Where that repository keeps a copy of `sources.toml` and `releases.toml` of each watched project.
const TRACKED: &str = "watch/tracked";

/// What `leopold new` takes after the folder.
#[derive(Debug, PartialEq, Eq)]
pub struct New<'a> {
    pub code: &'a str,
    pub path: &'a str,
    pub tag: &'a str,
    pub docs: Option<&'a str>,
    pub docs_path: &'a str,
    pub branch: &'a str,
}

impl<'a> New<'a> {
    /// Reads the code's address, the documentation's address when there is one, and the options.
    ///
    /// # Errors
    /// When an option is unknown or has no value, or the addresses are not one or two.
    pub fn read(args: &[&'a str]) -> Result<Self, String> {
        let mut new = New {
            code: "",
            path: "src",
            tag: "v{version}",
            docs: None,
            docs_path: ".",
            branch: "{major}.x",
        };
        let mut addresses = Vec::new();
        let mut rest = args.iter();
        while let Some(&arg) = rest.next() {
            let option = match arg {
                "--path" => &mut new.path,
                "--tag" => &mut new.tag,
                "--docs-path" => &mut new.docs_path,
                "--branch" => &mut new.branch,
                _ if arg.starts_with('-') => {
                    return Err(format!("{arg} is not an option of leopold new."))
                }
                _ => {
                    addresses.push(arg);
                    continue;
                }
            };
            *option = rest.next().ok_or_else(|| format!("{arg} needs a value."))?;
        }
        match addresses[..] {
            [code] => new.code = code,
            [code, docs] => (new.code, new.docs) = (code, Some(docs)),
            _ => return Err("leopold new needs the address of the code, and may take one for the documentation.".to_owned()),
        }
        Ok(new)
    }

    /// The `sources.toml` of the new project.
    fn sources(&self) -> String {
        let code = repository_source(self.code, &self.path.into(), "tag", self.tag);
        match self.docs {
            Some(docs) => {
                let docs = repository_source(docs, &self.docs_path.into(), "branch", self.branch);
                format!("{code}\n{docs}")
            }
            None => code,
        }
    }
}

fn quoted(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// True for a name such as `laravel`, and false for a path or a web address.
fn is_name(place: &str) -> bool {
    !place.is_empty() && !place.starts_with('.') && !place.contains(is_separator)
}

/// Opens a project by its name from any folder, or by a path or a web address.
///
/// # Errors
/// When no project or more than one has the name, or the path or address cannot be opened.
pub fn open(place: &str) -> Result<PathBuf, String> {
    if !is_name(place) {
        return project::open(place);
    }
    let mut found = List::open()?.named(place, Path::new("."))?;
    match found.len() {
        0 => Err(format!(
            "There is no project named {place} on this computer. To start it, run:\n  \
             leopold add\nIf you have it in a folder with another name, give \
             the path of that folder instead of the name."
        )),
        1 => Ok(found.remove(0)),
        _ => Err(format!(
            "More than one project is named {place}. Give the path of the one you mean:{}",
            lines(&found)
        )),
    }
}

fn lines(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("\n  {}", p.display()))
        .collect()
}

/// The entry of a repository in `sources.toml`. `path` is one path or a list, and `rule` is `tag` or
/// `branch`.
#[must_use]
pub fn repository_source(repo: &str, path: &toml::Value, rule: &str, pattern: &str) -> String {
    format!(
        "[[source]]\nrepo = {}\npath = {path}\n{rule} = {}\n",
        quoted(repo),
        quoted(pattern)
    )
}

/// The entry of a book or a website in `sources.toml`. `kind` is `file` or `site`.
#[must_use]
pub fn outside_source(kind: &str, address: &str) -> String {
    format!("[[source]]\n{kind} = {}\n", quoted(address))
}

/// The licence and the credit of a source, as `sources.toml` holds them.
#[must_use]
pub fn rights(license: &str, credit: &str) -> String {
    format!(
        "license = {}\ncredit = {}\n",
        quoted(license),
        quoted(credit)
    )
}

/// Starts a project, and says what to do next.
///
/// # Errors
/// When [`start`] refuses.
pub fn new(place: &str, new: &New) -> Result<(), String> {
    start(place, &new.sources())?;
    println!("Next: leopold {place} <version>");
    Ok(())
}

/// The folder for a new project. A name goes in [`tracker::graphs`], whatever the current folder is.
///
/// # Errors
/// When the project or its folder exists.
pub fn free(place: &str) -> Result<PathBuf, String> {
    let folder = if is_name(place) {
        let found = List::open()?.named(place, Path::new("."))?;
        if !found.is_empty() {
            return Err(format!("{place} exists already:{}", lines(&found)));
        }
        tracker::graphs()
            .ok_or(
                "There is no home folder to make the project in. Give a path instead of a name.",
            )?
            .join(place)
    } else {
        PathBuf::from(place)
    };
    if folder.exists() {
        return Err(format!("{} exists already.", folder.display()));
    }
    Ok(folder)
}

/// Makes a folder for a new project, as a git repository with a `sources.toml`, and adds it to the
/// import tracker. Gives the folder.
///
/// # Errors
/// When the project or its folder exists, or a source is refused. Nothing is made then.
pub fn start(place: &str, sources: &str) -> Result<PathBuf, String> {
    model::sources(sources)?;
    let folder = free(place)?;
    let shown = folder.display();
    let failed = |e: std::io::Error| format!("{shown} cannot be made: {e}");
    fs::create_dir_all(&folder).map_err(failed)?;
    git::init(&folder)?;
    fs::write(folder.join("sources.toml"), sources).map_err(failed)?;
    track(&folder);
    println!("made      {shown}");
    Ok(folder)
}

/// Adds a project to the import tracker. The list is a convenience, so it never stops a command.
fn track(folder: &Path) {
    if let Err(why) = List::open().and_then(|list| list.add(folder)) {
        eprintln!("The import tracker will not show this project. {why}");
    }
}

/// Records a version and builds its graph, and adds the project to the import tracker.
///
/// # Errors
/// When either fails.
pub fn import(folder: &Path, version: &str) -> Result<Vec<Recorded>, String> {
    track(folder);
    let mut results = Vec::new();
    let saved = tracker::import(folder, version, |found| {
        for result in found {
            let release = &result.release;
            match &result.change {
                Change::Record => println!("recorded  {}  {}", release.commit, release.repo),
                Change::Same => println!("unchanged {}  {}", release.commit, release.repo),
                Change::Differs(kept) => {
                    println!(
                        "kept      {kept}  {}\n  now gives {}",
                        release.repo, release.commit
                    );
                }
            }
        }
        results = found.to_vec();
    })?;
    if saved {
        println!("saved     {version}");
    } else {
        println!("unchanged {version}");
    }
    let text = fs::read_to_string(folder.join(version).join(credits::FILE)).unwrap_or_default();
    for source in credits::wanting(&text) {
        println!(
            "note      {} has no licence or credit on record. Before you publish, add to it in sources.toml:\n{}",
            source.address,
            source.lines().trim_end()
        );
    }
    Ok(results)
}

/// Checks that every version of a project says whose work it holds and under which licence, because
/// publishing makes all of them public.
///
/// # Errors
/// When one does not. The message says what to add and run.
pub fn ready(folder: &Path) -> Result<(), String> {
    let files = git::all_saved(folder)?;
    let mut sources: Vec<credits::Wanting> = Vec::new();
    let mut versions = Vec::new();
    for version in files.iter().filter_map(|f| f.strip_suffix("/nodes.jsonl")) {
        let text = git::saved(folder, &format!("{version}/{}", credits::FILE));
        let found = text.as_deref().map(credits::wanting);
        if found.as_ref().is_none_or(|f| !f.is_empty()) {
            versions.push(version);
        }
        for source in found.unwrap_or_default() {
            if !sources.iter().any(|s| s.address == source.address) {
                sources.push(source);
            }
        }
    }
    if versions.is_empty() {
        return Ok(());
    }
    let mut why = "Not published, because a public graph has to credit its sources.\n".to_owned();
    for source in &sources {
        why += &format!(
            "\nIn sources.toml, add to {}:\n{}",
            source.address,
            source.lines()
        );
    }
    if !sources.is_empty() {
        why += "\nIf its terms do not allow this use, leave it out instead.\n";
    }
    why += &format!(
        "\nThen run this, which adds {} to the graph:",
        credits::FILE
    );
    for version in versions {
        why += &format!("\n  leopold {} {version}", folder.display());
    }
    Err(why)
}

/// Sends the project's history to its public repository, and adds the project to the watched ones.
/// Makes the public repository on GitHub first when the project has none. Its name is `slug`, or else
/// the name of the folder under the usual owner. The `README.md` is brought up to date before that.
///
/// # Errors
/// When nothing is built yet, a source has no licence on record, the project has another repository, or GitHub or git refuses.
pub fn publish(folder: &Path, slug: Option<&str>) -> Result<(), String> {
    let (Some(sources), Some(releases)) = (
        git::saved(folder, "sources.toml"),
        git::saved(folder, "releases.toml"),
    ) else {
        return Err("There is nothing to publish yet. Build a version first.".to_owned());
    };
    ready(folder)?;
    let listed = model::sources(&sources)?;
    let origin = if let Some(origin) = git::origin(folder) {
        let other = |wanted: &&str| {
            !issue::slug(&origin).is_some_and(|slug| slug.eq_ignore_ascii_case(wanted))
        };
        if let Some(wanted) = slug.filter(other) {
            return Err(format!(
                "This project is already published somewhere other than {wanted}."
            ));
        }
        introduce(folder, issue::slug(&origin), &listed)?;
        origin
    } else {
        let slug = slug.map(str::to_owned).or_else(|| usual(folder)).ok_or(
            "This project has no public repository yet. To make one on GitHub, run:\n  \
             leopold publish <project> <owner>/<name>",
        )?;
        let address = format!("https://github.com/{slug}");
        introduce(folder, Some(&slug), &listed)?;
        github::create(&slug)?;
        git::set_origin(folder, &address)?;
        println!("made      {address}");
        address
    };
    git::push(folder)?;
    println!("published {}", git::head(folder)?);
    if listed.iter().all(|s| s.book) {
        println!("not watched, because books and websites have no releases to follow");
        return Ok(());
    }
    let Some((_, name)) = issue::slug(&origin).and_then(|slug| slug.split_once('/')) else {
        println!("not watched, because it is not on GitHub");
        return Ok(());
    };
    let home = home(folder);
    let name = &watched(&home, name, &sources)?;
    let files = [("sources.toml", sources), ("releases.toml", releases)]
        .map(|(file, text)| (format!("{TRACKED}/{name}/{file}"), text));
    if github::set_files(&home, &format!("Watch {name}"), &files)? {
        println!("watched   {name}");
    }
    Ok(())
}

/// Brings the `README.md` of a project up to date, and says when it is left to the person.
fn introduce(folder: &Path, slug: Option<&str>, sources: &[model::Source]) -> Result<(), String> {
    let usual = usual(folder);
    let name = slug.or(usual.as_deref()).unwrap_or("graph");
    let name = name.rsplit('/').next().unwrap_or(name);
    match readme::save(folder, name, sources)? {
        readme::Done::Saved => println!("saved     {}", readme::FILE),
        readme::Done::Same => {}
        readme::Done::Theirs => println!("kept      your own README as it is"),
    }
    Ok(())
}

/// The folder that holds the watched copy of a project. It is the one that already watches the same
/// tagged source, whatever its name, so that no release is reported twice. Otherwise it is `name`.
fn watched(home: &str, name: &str, sources: &str) -> Result<String, String> {
    let code = |text: &str| {
        let sources = model::sources(text).ok()?;
        sources
            .into_iter()
            .find(|s| s.tag.is_some())
            .map(|s| s.repo)
    };
    let wanted = code(sources);
    let folders = github::files(home, TRACKED, "sources.toml")?;
    if let Some((folder, _)) = folders.iter().find(|(_, text)| code(text) == wanted) {
        return Ok(folder.clone());
    }
    if folders.iter().any(|(folder, _)| folder == name) {
        return Err(format!(
            "The project is published, but not watched: {home} already watches another project named {name}."
        ));
    }
    Ok(name.to_owned())
}

/// The usual name of a project's public repository: its folder's, under the owner in the
/// settings, or else [`OWNER`].
#[must_use]
pub fn usual(folder: &Path) -> Option<String> {
    let owner = git::setting(folder, "leopold.owner").unwrap_or_else(|| OWNER.to_owned());
    let full = folder.canonicalize().ok()?;
    Some(format!("{owner}/{}", full.file_name()?.to_str()?))
}

/// Lists the open issues that ask for an update, for one project or for all.
///
/// # Errors
/// When the project or the issues cannot be read.
pub fn issues(folder: Option<&Path>) -> Result<(), String> {
    let home = home(folder.unwrap_or(Path::new(".")));
    let asks = match folder {
        Some(folder) => wanted(folder, &home, None)?,
        None => github::asks(&home)?,
    };
    if asks.is_empty() {
        println!("No open issue asks for an update.");
    }
    for ask in asks {
        let change = match ask.change {
            issue::Change::New => "new",
            issue::Change::Moved => "moved",
            issue::Change::Removed => "removed",
        };
        println!(
            "#{:<5} {change:<7}  {}  {}",
            ask.number, ask.version, ask.repo
        );
    }
    Ok(())
}

/// Builds and publishes one version, or every version that an open issue asks for, and closes those
/// issues. An issue stays open when its source no longer gives the recorded commit, because a person
/// has to decide which one is right.
///
/// # Errors
/// When the project is not published or the issues cannot be read. When a version fails, the others
/// are still done, and the failures are given together at the end.
pub fn update(folder: &Path, version: Option<&str>) -> Result<(), String> {
    if let Some(version) = version {
        model::version(version)?;
    }
    if git::origin(folder).is_none() {
        return Err(
            "This project has no public repository yet. Run leopold publish first.".to_owned(),
        );
    }
    let home = home(folder);
    let (gone, asks): (Vec<Ask>, Vec<Ask>) = wanted(folder, &home, version)?
        .into_iter()
        .partition(|ask| ask.change == issue::Change::Removed);
    for ask in gone {
        println!(
            "left open #{}\n  The tag of {} is gone, so there is nothing to build. Close the issue once \
             you have seen it.",
            ask.number, ask.version
        );
    }
    let mut versions: Vec<&str> = version.into_iter().collect();
    for ask in &asks {
        if !versions.contains(&ask.version.as_str()) {
            versions.push(&ask.version);
        }
    }
    if versions.is_empty() {
        println!("No open issue asks for an update.");
    }
    let mut failures = Vec::new();
    for version in versions {
        let asks: Vec<&Ask> = asks.iter().filter(|a| a.version == version).collect();
        if let Err(why) = settle(folder, &home, version, &asks) {
            failures.push(format!("{version}: {why}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn settle(folder: &Path, home: &str, version: &str, asks: &[&Ask]) -> Result<(), String> {
    let results = import(folder, version)?;
    publish(folder, None)?;
    close(folder, home, version, asks, &results)
}

/// Closes the open issues that asked for a version that is now published. A project of only books has
/// none.
///
/// # Errors
/// When the issues cannot be read or closed.
pub fn answer(folder: &Path, version: &str, results: &[Recorded]) -> Result<(), String> {
    if results.iter().all(|r| r.release.book) {
        return Ok(());
    }
    let home = home(folder);
    let asks = wanted(folder, &home, Some(version))?;
    let asks: Vec<&Ask> = asks
        .iter()
        .filter(|a| a.change != issue::Change::Removed)
        .collect();
    close(folder, &home, version, &asks, results)
}

fn close(
    folder: &Path,
    home: &str,
    version: &str,
    asks: &[&Ask],
    results: &[Recorded],
) -> Result<(), String> {
    let place = git::origin(folder)
        .as_deref()
        .and_then(issue::slug)
        .map(|slug| {
            git::head(folder).map(|head| format!("https://github.com/{slug}/tree/{head}/{version}"))
        })
        .transpose()?;
    let comment = match place {
        Some(place) => format!("The graph of {version} is up to date: {place}"),
        None => format!("The graph of {version} is up to date."),
    };
    for ask in asks {
        let moved = results
            .iter()
            .any(|r| r.release.repo == ask.repo && matches!(r.change, Change::Differs(_)));
        if moved {
            println!(
                "left open #{}\n  {version} now points to another commit. To build that one, delete the {version} \
                 entries from {} and run this again. To keep your graph, close the issue.",
                ask.number,
                folder.join("releases.toml").display()
            );
        } else {
            github::close(home, ask.number, &comment)?;
            println!("closed    #{}", ask.number);
        }
    }
    Ok(())
}

/// The repository whose issues to read.
fn home(folder: &Path) -> String {
    git::setting(folder, "leopold.issues").unwrap_or_else(|| ISSUES.to_owned())
}

/// The open issues about this project's sources.
fn wanted(folder: &Path, home: &str, version: Option<&str>) -> Result<Vec<Ask>, String> {
    let sources = project::sources(folder)?;
    let mut asks = github::asks(home)?;
    asks.retain(|ask| {
        version.is_none_or(|v| v == ask.version) && sources.iter().any(|s| s.repo == ask.repo)
    });
    Ok(asks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_project_takes_its_rules_from_the_options() {
        let args = [
            "https://example.com/code",
            "--tag",
            "{version}",
            "https://example.com/docs",
        ];
        let new = New::read(&args).unwrap();
        let sources = model::sources(&new.sources()).unwrap();
        assert_eq!(sources[0].rule(), Ok(model::Rule::Tag("{version}")));
        assert_eq!(sources[0].path, model::Paths::One("src".to_owned()));
        assert_eq!(sources[1].rule(), Ok(model::Rule::Branch("{major}.x")));
    }

    #[test]
    fn a_wrong_option_is_refused() {
        for bad in [
            &["https://example.com/code", "--tags", "x"][..],
            &["https://example.com/code", "--tag"],
            &[],
        ] {
            assert!(New::read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_option_cannot_add_lines_to_the_sources() {
        let args = ["https://example.com/code", "--path", "src\"\nbranch = \"x"];
        let text = New::read(&args).unwrap().sources();
        assert_eq!(model::sources(&text).unwrap()[0].branch, None);
    }
}
