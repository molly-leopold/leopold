//! Keeps track of imports: which projects there are, what each holds, and what went wrong.
//!
//! What Leopold saves for this stays on this machine. The list of project folders is in
//! `~/.leopold`, and the problems of a project are in its `.git/leopold`, which is never committed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git;
use crate::graph;
use crate::model::{self, Change, Release};
use crate::project::{self, Recorded};

/// What went wrong with one version the last time it was imported.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// Why the build failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    /// The sources that now give another commit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<Moved>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Moved {
    pub repo: String,
    pub now: String,
    /// True when a person has chosen to keep the recorded commit, until the source moves again.
    pub kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Failed,
    Moved,
    Recorded,
    Gaps,
    Built,
}

/// The problem to keep after an import. `found` is nothing when the sources could not be asked, and
/// then what was known of them stays.
#[must_use]
pub fn after(before: &Problem, found: Option<&[Recorded]>, failed: Option<&str>) -> Problem {
    let moved = found.map_or_else(
        || before.moved.clone(),
        |found| {
            let differs = |r: &&Recorded| matches!(r.change, Change::Differs(_));
            found
                .iter()
                .filter(differs)
                .map(|r| Moved {
                    repo: r.release.repo.clone(),
                    now: r.release.commit.clone(),
                    kept: before
                        .moved
                        .iter()
                        .any(|m| m.kept && m.repo == r.release.repo && m.now == r.release.commit),
                })
                .collect()
        },
    );
    Problem {
        failed: failed.map(str::to_owned),
        moved,
    }
}

#[must_use]
pub fn status(problem: &Problem, graph: bool, gaps: usize) -> Status {
    if problem.failed.is_some() {
        Status::Failed
    } else if problem.moved.iter().any(|m| !m.kept) {
        Status::Moved
    } else if !graph {
        Status::Recorded
    } else if gaps > 0 {
        Status::Gaps
    } else {
        Status::Built
    }
}

/// Records and builds a version, and keeps a private note of what went wrong. `recorded` is told
/// what happened to each commit before the build starts. Gives false when nothing changed.
///
/// # Errors
/// When the version cannot be recorded or built.
pub fn import(
    project: &Path,
    version: &str,
    recorded: impl FnOnce(&[Recorded]),
) -> Result<bool, String> {
    let found = project::record(project, version);
    let result = match &found {
        Ok(found) => {
            recorded(found);
            project::build(project, version)
        }
        Err(why) => Err(why.clone()),
    };
    // A version that is not recorded is not an import, so there is nothing to note.
    if releases(project).is_ok_and(|all| all.iter().any(|r| r.version == version)) {
        note(project, version, |before| {
            after(
                before,
                found.as_deref().ok(),
                result.as_ref().err().map(String::as_str),
            )
        })?;
    }
    result
}

/// Accepts that the sources of a version have moved, and keeps the recorded commits.
///
/// # Errors
/// When the note cannot be written.
pub fn keep(project: &Path, version: &str) -> Result<(), String> {
    note(project, version, |before| {
        let mut problem = before.clone();
        for moved in &mut problem.moved {
            moved.kept = true;
        }
        problem
    })
}

fn releases(project: &Path) -> Result<Vec<Release>, String> {
    let file = project.join("releases.toml");
    if !file.exists() {
        return Ok(Vec::new());
    }
    model::releases(&fs::read_to_string(file).map_err(|e| format!("releases.toml: {e}"))?)
}

/// The notes can always be made again by importing, so a file that cannot be read counts as empty.
fn problems(project: &Path) -> Result<(PathBuf, BTreeMap<String, Problem>), String> {
    let file = git::store(project)?.join("problems.json");
    let known = fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    Ok((file, known))
}

fn note(
    project: &Path,
    version: &str,
    change: impl FnOnce(&Problem) -> Problem,
) -> Result<(), String> {
    let (file, mut known) = problems(project)?;
    let before = known.remove(version).unwrap_or_default();
    let problem = change(&before);
    if problem == before {
        return Ok(());
    }
    if problem != Problem::default() {
        known.insert(version.to_owned(), problem);
    }
    write(&file, &known)
}

fn write(file: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let partial = file.with_extension("partial");
    fs::write(&partial, text + "\n")
        .and_then(|()| fs::rename(&partial, file))
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// The private list of project folders.
pub struct List(PathBuf);

impl List {
    /// The list in `LEOPOLD_HOME`, or else in `.leopold` in the person's home folder.
    ///
    /// # Errors
    /// When there is no home folder.
    pub fn open() -> Result<Self, String> {
        let folder = std::env::var_os("LEOPOLD_HOME")
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".leopold")))
            .ok_or("There is no home folder to keep the list of projects in.")?;
        Ok(Self(folder))
    }

    #[must_use]
    pub fn at(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// # Errors
    /// When the list is there and cannot be read.
    pub fn projects(&self) -> Result<Vec<PathBuf>, String> {
        let file = self.0.join("projects.json");
        if !file.exists() {
            return Ok(Vec::new());
        }
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
        let text = fs::read_to_string(&file).map_err(|e| failed(&e))?;
        serde_json::from_str(&text).map_err(|e| failed(&e))
    }

    /// Adds a project, and gives its full path. One that is listed already stays where it is.
    ///
    /// # Errors
    /// When the folder cannot be found or the list cannot be written.
    pub fn add(&self, project: &Path) -> Result<PathBuf, String> {
        let project = project
            .canonicalize()
            .map_err(|e| format!("{}: {e}", project.display()))?;
        let mut all = self.projects()?;
        if !all.contains(&project) {
            all.push(project.clone());
            self.save(&all)?;
        }
        Ok(project)
    }

    /// The projects of this name: those on the list, the one in [`graphs`] and the one in `here`. Each
    /// is given once, by its full path.
    ///
    /// # Errors
    /// When the list cannot be read.
    pub fn named(&self, name: &str, here: &Path) -> Result<Vec<PathBuf>, String> {
        let mut places = self.projects()?;
        places.retain(|p| p.file_name().is_some_and(|n| n == name));
        places.extend(graphs().map(|g| g.join(name)));
        places.push(here.join(name));
        let mut found = Vec::new();
        for place in places {
            // Another repository may have the same name, such as the code that a project is about.
            if !place.join("sources.toml").is_file() || !git::is_repository(&place) {
                continue;
            }
            let full = place
                .canonicalize()
                .map_err(|e| format!("{}: {e}", place.display()))?;
            if !found.contains(&full) {
                found.push(full);
            }
        }
        Ok(found)
    }

    /// Takes a project off the list. Its folder is not touched.
    ///
    /// # Errors
    /// When the list cannot be read or written.
    pub fn remove(&self, project: &Path) -> Result<(), String> {
        let mut all = self.projects()?;
        all.retain(|p| p != project);
        self.save(&all)
    }

    fn save(&self, all: &[PathBuf]) -> Result<(), String> {
        fs::create_dir_all(&self.0).map_err(|e| format!("{}: {e}", self.0.display()))?;
        write(&self.0.join("projects.json"), &all)
    }
}

/// The person's home folder.
#[must_use]
pub fn home() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(std::env::var_os)
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Where a project goes when it is given only a name.
#[must_use]
pub fn graphs() -> Option<PathBuf> {
    home().map(|h| h.join("graphs"))
}

/// One project as a person sees it.
#[derive(Debug, Serialize)]
pub struct Project {
    pub path: String,
    pub name: String,
    /// Why the project cannot be read.
    pub error: Option<String>,
    pub sources: Vec<Source>,
    pub imports: Vec<Import>,
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub repo: String,
    pub tag: Option<String>,
    pub branch: Option<String>,
    pub site: bool,
}

#[derive(Debug, Serialize)]
pub struct Import {
    pub version: String,
    pub status: Status,
    pub failed: Option<String>,
    /// True when the version's folder holds a graph.
    pub graph: bool,
    pub gaps: usize,
    /// When the release was made, in seconds. Nothing when this machine has not looked it up.
    pub released: Option<i64>,
    pub commits: Vec<Commit>,
    /// The entries that changed this version's folder, newest first.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Serialize)]
pub struct Commit {
    pub repo: String,
    pub commit: String,
    pub date: Option<i64>,
    /// The commit the source now gives, when a person has not yet chosen to keep the recorded one.
    pub now: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub at: i64,
    pub message: String,
}

/// Reads a project without changing it or using the network.
#[must_use]
pub fn look(path: &Path) -> Project {
    let mut seen = Project {
        path: path.display().to_string(),
        name: path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        error: None,
        sources: Vec::new(),
        imports: Vec::new(),
    };
    if let Err(why) = fill(path, &mut seen) {
        seen.error = Some(why);
    }
    seen
}

fn fill(path: &Path, seen: &mut Project) -> Result<(), String> {
    if !git::is_repository(path) {
        return Err("This folder is missing, or is not a git repository.".to_owned());
    }
    let releases = releases(path)?;
    let (_, problems) = problems(path)?;
    let store = git::store(path)?;
    let commits: Vec<&str> = releases
        .iter()
        .filter(|r| !r.book)
        .map(|r| r.commit.as_str())
        .collect();
    let dates = git::dates(&store, &commits)?;
    let entries = entries(&git::entries(path)?);

    let text = fs::read_to_string(path.join("sources.toml"));
    let sources = text
        .map_err(|e| format!("sources.toml: {e}"))
        .and_then(|text| model::sources(&text));
    if let Ok(sources) = &sources {
        seen.sources = sources
            .iter()
            .map(|s| Source {
                repo: s.repo.clone(),
                tag: s.tag.clone(),
                branch: s.branch.clone(),
                site: s.site,
            })
            .collect();
    }
    let tagged = seen.sources.iter().find(|s| s.tag.is_some());

    let mut versions: Vec<&str> = Vec::new();
    for release in &releases {
        if model::version(&release.version).is_ok() && !versions.contains(&&*release.version) {
            versions.push(&release.version);
        }
    }
    let none = Problem::default();
    for version in versions {
        let problem = problems.get(version).unwrap_or(&none);
        let folder = path.join(version);
        let graph = graph::FILES.iter().all(|f| folder.join(f).is_file());
        let gaps = fs::read_to_string(folder.join("gaps.jsonl")).map_or(0, |t| t.lines().count());
        let commits: Vec<Commit> = releases
            .iter()
            .filter(|r| r.version == version)
            .map(|r| Commit {
                repo: r.repo.clone(),
                commit: r.commit.clone(),
                date: dates.get(&r.commit).copied(),
                now: problem
                    .moved
                    .iter()
                    .find(|m| !m.kept && m.repo == r.repo)
                    .map(|m| m.now.clone()),
            })
            .collect();
        seen.imports.push(Import {
            version: version.to_owned(),
            status: status(problem, graph, gaps),
            failed: problem.failed.clone(),
            graph,
            gaps,
            released: commits
                .iter()
                .find(|c| tagged.is_some_and(|s| s.repo == c.repo))
                .and_then(|c| c.date),
            commits,
            entries: entries.get(version).cloned().unwrap_or_default(),
        });
    }
    sources.map(drop)
}

/// The entries of each folder, from git's answer: a NUL, the date, a space and the message of each
/// entry, then the files it changed.
fn entries(log: &str) -> BTreeMap<String, Vec<Entry>> {
    let mut found: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for entry in log.split('\0').skip(1) {
        let mut lines = entry.lines();
        let Some((at, message)) = lines.next().and_then(|l| l.split_once(' ')) else {
            continue;
        };
        let Ok(at) = at.parse() else { continue };
        let mut folders: Vec<&str> = lines
            .filter_map(|l| l.split_once('/').map(|(f, _)| f))
            .collect();
        folders.sort_unstable();
        folders.dedup();
        for folder in folders {
            found.entry(folder.to_owned()).or_default().push(Entry {
                at,
                message: message.to_owned(),
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(now: &str, change: Change) -> Recorded {
        Recorded {
            release: Release {
                version: "1.0.0".into(),
                repo: "https://example.com/a".into(),
                commit: now.into(),
                book: false,
                site: false,
            },
            change,
        }
    }

    #[test]
    fn a_kept_commit_stays_kept_until_the_source_moves_again() {
        let none = Problem::default();
        let mut moved = after(
            &none,
            Some(&[found("b", Change::Differs("a".into()))]),
            None,
        );
        assert_eq!(status(&moved, true, 0), Status::Moved);
        moved.moved[0].kept = true;
        let same = after(
            &moved,
            Some(&[found("b", Change::Differs("a".into()))]),
            None,
        );
        assert_eq!(status(&same, true, 0), Status::Built);
        let again = after(
            &moved,
            Some(&[found("c", Change::Differs("a".into()))]),
            None,
        );
        assert_eq!(status(&again, true, 0), Status::Moved);
        assert_eq!(after(&moved, Some(&[found("a", Change::Same)]), None), none);
    }

    #[test]
    fn a_failure_is_noted_and_cleared_by_the_next_import() {
        let failed = after(&Problem::default(), None, Some("no network"));
        assert_eq!(status(&failed, true, 2), Status::Failed);
        let fixed = after(&failed, Some(&[found("a", Change::Same)]), None);
        assert_eq!(status(&fixed, true, 2), Status::Gaps);
        assert_eq!(status(&fixed, false, 0), Status::Recorded);
    }

    #[test]
    fn an_entry_belongs_to_each_folder_it_changed() {
        let log =
            "\x0020 second\n\n1.1.0/a\n1.1.0/b\nreleases.toml\n\x0010 first\n\n1.0.0/a\n1.1.0/a\n";
        let found = entries(log);
        assert_eq!(
            found["1.1.0"].iter().map(|e| e.at).collect::<Vec<_>>(),
            [20, 10]
        );
        assert_eq!(found["1.0.0"].len(), 1);
        assert_eq!(found.len(), 2);
    }
}
