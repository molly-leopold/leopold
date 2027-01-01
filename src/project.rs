//! Opens a project, records the exact commits of a release in it, and builds the graph of that release.

use std::fs;
use std::path::{Path, PathBuf};

use crate::book;
use crate::credits::{self, Terms};
use crate::git;
use crate::graph::{self, Content, File};
use crate::model::{self, Change, Release, Rule, Source};
use crate::site;

/// Opens a project by path, or copies it first when it is a web address.
///
/// # Errors
/// When the address is refused, a folder of that name exists, the copy fails or the folder is not a git repository.
pub fn open(place: &str) -> Result<PathBuf, String> {
    let folder = if place.contains("://") {
        let name = model::project_name(place)?;
        git::clone(place, name)?;
        PathBuf::from(name)
    } else {
        PathBuf::from(place)
    };
    if git::is_repository(&folder) {
        Ok(folder)
    } else {
        Err(format!(
            "{} is not a git repository. Run git init in it first.",
            folder.display()
        ))
    }
}

/// The sources that the project lists.
///
/// # Errors
/// When `sources.toml` cannot be read or a source is refused.
pub fn sources(project: &Path) -> Result<Vec<Source>, String> {
    let text = fs::read_to_string(project.join("sources.toml"))
        .map_err(|e| format!("sources.toml: {e}"))?;
    model::sources(&text)
}

/// What happened to one source's commit.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub release: Release,
    pub change: Change,
}

/// Finds the exact commit of a version in every source, and records the new ones together.
///
/// # Errors
/// When a file cannot be read, a source cannot be reached or the version has no release. Nothing is
/// recorded then.
pub fn record(project: &Path, version: &str) -> Result<Vec<Recorded>, String> {
    model::version(version)?;
    let sources = sources(project)?;
    let file = project.join("releases.toml");
    let text = if file.exists() {
        fs::read_to_string(&file).map_err(|e| format!("releases.toml: {e}"))?
    } else {
        String::new()
    };
    let recorded = model::releases(&text)?;
    let store = git::store(project)?;
    let results: Vec<Recorded> = find(project, &store, &sources, &recorded, version)?
        .into_iter()
        .map(|release| Recorded {
            change: model::compare(&recorded, &release),
            release,
        })
        .collect();
    let new: Vec<&Release> = results
        .iter()
        .filter(|r| r.change == Change::Record)
        .map(|r| &r.release)
        .collect();
    if !new.is_empty() {
        let partial = store.join("releases.toml");
        fs::write(&partial, model::append(&text, &new))
            .and_then(|()| fs::rename(&partial, &file))
            .map_err(|e| format!("releases.toml: {e}"))?;
    }
    Ok(results)
}

/// Builds the graph of a recorded version and saves it in the project's history. Gives false when
/// nothing changed, and then saves nothing.
///
/// # Errors
/// When git has no name to save with, a commit cannot be obtained, or a book is locked or is not the
/// one recorded. The version's folder is left as it was then.
pub fn build(project: &Path, version: &str) -> Result<bool, String> {
    model::version(version)?;
    git::identity(project)?;
    let read =
        |name: &str| fs::read_to_string(project.join(name)).map_err(|e| format!("{name}: {e}"));
    let sources = sources(project)?;
    let releases = model::releases(&read("releases.toml")?)?;
    let store = git::store(project)?;
    let contents = git::contents(project, &store)?;

    let mut files = Vec::new();
    let mut credited = Vec::new();
    for source in &sources {
        let release = releases
            .iter()
            .find(|r| r.version == version && r.repo == source.repo)
            .ok_or_else(|| format!("{version} of {} is not recorded.", source.repo))?;
        if source.book {
            let address = model::expand(&source.repo, version);
            let bytes = match book::kept(project, &store, &address, &release.commit) {
                Some(bytes) => bytes,
                None => book::read(project, &store, &address, source.site)?,
            };
            let now = book::sha256(&bytes);
            if !now.eq_ignore_ascii_case(&release.commit) {
                let what = if source.site { "site" } else { "file" };
                return Err(format!(
                    "{address} is not the {what} recorded for {version}, so {version} is unchanged.\n  \
                     recorded {}\n  now      {now}\nTo use the new {what}, correct its sha256 in releases.toml.",
                    release.commit
                ));
            }
            credited.push((source, address.clone(), &*release.commit, Terms::default()));
            files.push(File {
                path: if source.site {
                    address.clone()
                } else {
                    model::book_name(&address).to_owned()
                },
                repo: address,
                content: if source.site {
                    Content::Site(bytes)
                } else {
                    Content::Book(bytes)
                },
            });
            continue;
        }
        let location = git::location(project, &source.repo)?;
        let found =
            git::files(&contents, &location, &release.commit, &source.path).map_err(|why| {
                format!(
                    "Commit {} of {} cannot be obtained, so {version} is unchanged.\n{why}",
                    release.commit, source.repo
                )
            })?;
        let terms = credits::terms(&contents, &location, &release.commit)?;
        credited.push((source, source.repo.clone(), &*release.commit, terms));
        files.extend(found.into_iter().map(|(path, content)| File {
            repo: source.repo.clone(),
            path,
            content,
        }));
    }
    let texts = graph::build(&files)?;
    let credits = credits::write(&credited);

    let failed = |e: std::io::Error| format!("The graph of {version} cannot be written: {e}");
    fs::create_dir_all(project.join(version)).map_err(failed)?;
    let written = graph::FILES.iter().zip(&texts);
    for (name, text) in written.chain([(&credits::FILE, &credits)]) {
        let partial = store.join(name);
        fs::write(&partial, text)
            .and_then(|()| fs::rename(&partial, project.join(version).join(name)))
            .map_err(failed)?;
    }
    let mut saved = vec!["releases.toml".to_owned()];
    let names = graph::FILES.iter().chain([&credits::FILE]);
    saved.extend(names.map(|name| format!("{version}/{name}")));
    if !git::changed(project, &saved)? {
        return Ok(false);
    }
    saved.push("sources.toml".to_owned());
    let message = format!("{version}, built by Leopold {}", env!("CARGO_PKG_VERSION"));
    git::save(project, &message, &saved)?;
    Ok(true)
}

fn find(
    project: &Path,
    store: &Path,
    sources: &[Source],
    recorded: &[Release],
    version: &str,
) -> Result<Vec<Release>, String> {
    let release = |source: &Source, commit: String| Release {
        version: version.to_owned(),
        repo: source.repo.clone(),
        commit,
        book: source.book,
        site: source.site,
    };
    let mut found = Vec::new();
    let mut released = None;
    for source in sources {
        if let Rule::Tag(pattern) = source.rule()? {
            let tag = model::expand(pattern, version);
            let location = git::location(project, &source.repo)?;
            let commit = git::tag(store, &location, &tag)?
                .ok_or_else(|| format!("{} has no release tagged {tag}.", source.repo))?;
            released = Some(git::date(store, &location, &commit)?);
            found.push(release(source, commit));
        }
    }
    for source in sources {
        if let Rule::Branch(pattern) = source.rule()? {
            let released = released.ok_or("No source has a release tag.")?;
            let branch = model::expand(pattern, version);
            let log = git::history(store, &git::location(project, &source.repo)?, &branch)?;
            let commit = model::at_date(&log, released).ok_or_else(|| {
                format!(
                    "The branch {branch} of {} began after {version} was released.",
                    source.repo
                )
            })?;
            found.push(release(source, commit.to_owned()));
        }
    }
    for source in sources.iter().filter(|s| s.book) {
        let address = model::expand(&source.repo, version);
        // A website and many downloads change often. What was recorded and kept is not asked for again.
        let before = recorded
            .iter()
            .find(|r| r.version == version && r.repo == source.repo)
            .filter(|r| book::kept(project, store, &address, &r.commit).is_some());
        if let Some(before) = before {
            found.push(before.clone());
            continue;
        }
        let bytes = book::read(project, store, &address, source.site)?;
        // Nothing that cannot be built later is recorded.
        if source.site {
            site::read(&bytes).map(drop)
        } else {
            graph::check_book(&bytes).map_err(str::to_owned)
        }
        .map_err(|why| format!("{address} cannot be used: {why}."))?;
        found.push(release(source, book::sha256(&bytes)));
    }
    Ok(found)
}
