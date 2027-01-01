//! Calls to the `git` program. Each takes text that [`crate::model`] has already checked.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::graph::Content;
use crate::model::Paths;

fn run(folder: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git could not be started: {e}"))?;
    if output.status.success() {
        String::from_utf8(output.stdout)
            .map_err(|_| "git answered with text that is not UTF-8.".to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// True when the folder is the top of a git repository.
#[must_use]
pub fn is_repository(folder: &Path) -> bool {
    run(folder, &["rev-parse", "--show-prefix"]).is_ok_and(|prefix| prefix.trim().is_empty())
}

/// Copies a project from a web address into a new folder.
///
/// # Errors
/// When git cannot copy it.
pub fn clone(address: &str, folder: &str) -> Result<(), String> {
    run(Path::new("."), &["clone", "--quiet", "--", address, folder]).map(drop)
}

/// Makes a git repository of a folder.
///
/// # Errors
/// When git cannot make it.
pub fn init(folder: &Path) -> Result<(), String> {
    run(folder, &["init", "--quiet"]).map(drop)
}

/// A setting of git, or nothing when it is not set.
#[must_use]
pub fn setting(folder: &Path, name: &str) -> Option<String> {
    let text = run(folder, &["config", "--get", name]).ok()?;
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

/// The address the project is published at, as its settings give it.
#[must_use]
pub fn origin(project: &Path) -> Option<String> {
    setting(project, "remote.origin.url")
}

/// Sets the address the project is published at.
///
/// # Errors
/// When git cannot save it.
pub fn set_origin(project: &Path, address: &str) -> Result<(), String> {
    run(project, &["remote", "add", "--", "origin", address]).map(drop)
}

/// A file as the last entry of the history holds it, or nothing when there is none.
#[must_use]
pub fn saved(project: &Path, file: &str) -> Option<String> {
    run(project, &["show", &format!("HEAD:{file}")]).ok()
}

/// The ID of the last entry in the project's history.
///
/// # Errors
/// When there is none.
pub fn head(project: &Path) -> Result<String, String> {
    run(project, &["rev-parse", "--verify", "HEAD"]).map(|text| text.trim().to_owned())
}

/// Sends the current branch to where the project is published, and never overwrites what is there.
/// On GitHub, the sign-in of `gh` is used when git has none of its own.
///
/// # Errors
/// When git is refused, or the published history holds entries that this one lacks.
pub fn push(project: &Path) -> Result<(), String> {
    run(
        project,
        &[
            "-c",
            "credential.https://github.com.helper=!gh auth git-credential",
            "push",
            "--quiet",
            "--set-upstream",
            "origin",
            "HEAD",
        ],
    )
    .map(drop)
    .map_err(|why| format!("The project cannot be published.\n{why}"))
}

/// A private store inside the project's `.git` folder, which is never committed or cloned.
///
/// # Errors
/// When git cannot make it.
pub fn store(project: &Path) -> Result<PathBuf, String> {
    let git = run(project, &["rev-parse", "--absolute-git-dir"])?;
    bare(project, Path::new(git.trim()).join("leopold"))
}

/// A second private store, for the contents of files. It is apart from the first because it holds
/// commits without their history, and the first needs the history to find a commit by date.
///
/// # Errors
/// When git cannot make it.
pub fn contents(project: &Path, store: &Path) -> Result<PathBuf, String> {
    bare(project, store.join("contents"))
}

fn bare(project: &Path, store: PathBuf) -> Result<PathBuf, String> {
    if !store.join("HEAD").is_file() {
        run(
            project,
            &["init", "--quiet", "--bare", "--", &store.to_string_lossy()],
        )?;
    }
    Ok(store)
}

/// Where the project's own git settings say to read an address from. It can be a private path.
///
/// # Errors
/// When git cannot read its settings.
pub fn location(project: &Path, address: &str) -> Result<String, String> {
    run(project, &["ls-remote", "--get-url", "--", address])
        .map(|text| text.trim_end_matches('\n').to_owned())
}

/// What a repository holds.
#[derive(Debug, Default)]
pub struct Refs {
    /// The commit of each tag.
    pub tags: BTreeMap<String, String>,
    /// The newest commit of each branch.
    pub branches: BTreeMap<String, String>,
    /// The branch that a copy starts on.
    pub main: Option<String>,
}

/// Lists the tags and branches of a repository.
///
/// # Errors
/// When the repository cannot be read.
pub fn refs(address: &str) -> Result<Refs, String> {
    let text = run(Path::new("."), &["ls-remote", "--symref", "--", address])?;
    let mut refs = Refs::default();
    for (id, name) in text.lines().filter_map(|l| l.split_once('\t')) {
        if let Some(branch) = id.strip_prefix("ref: refs/heads/") {
            if name == "HEAD" {
                refs.main = Some(branch.to_owned());
            }
        } else if let Some(branch) = name.strip_prefix("refs/heads/") {
            refs.branches.insert(branch.to_owned(), id.to_owned());
        } else if let Some(tag) = name.strip_prefix("refs/tags/") {
            // A signed or annotated tag is listed twice. The second line has the commit.
            let tag = tag.strip_suffix("^{}").unwrap_or(tag);
            refs.tags.insert(tag.to_owned(), id.to_owned());
        }
    }
    Ok(refs)
}

/// The path of every file in a commit, and the text of `file` when it is one of them. Uses a store that
/// is removed again.
///
/// # Errors
/// When the commit cannot be obtained.
pub fn peek(
    address: &str,
    commit: &str,
    file: &str,
) -> Result<(Vec<String>, Option<String>), String> {
    let store = std::env::temp_dir().join(format!("leopold-peek-{}", std::process::id()));
    let read = || {
        let store = bare(Path::new("."), store.clone())?;
        // Git gets a file that was left out when it is asked for, but only from a remote with a name.
        run(&store, &["remote", "add", "--", "origin", address])?;
        let fetch = ["fetch", "--quiet", "--no-tags", "--depth=1"];
        run(
            &store,
            &[&fetch[..], &["--filter=blob:none", "origin", commit]].concat(),
        )?;
        let list = run(&store, &["ls-tree", "-r", "-z", "--name-only", commit])?;
        let names: Vec<String> = list.split_terminator('\0').map(str::to_owned).collect();
        let text = names
            .iter()
            .any(|n| n == file)
            .then(|| run(&store, &["show", &format!("{commit}:{file}")]))
            .transpose()?;
        Ok((names, text))
    };
    let found = read();
    let _ = std::fs::remove_dir_all(&store);
    found
}

/// Makes git read an address from a file on this machine. The setting is never committed.
///
/// # Errors
/// When git cannot save it.
pub fn read_from(project: &Path, address: &str, file: &Path) -> Result<(), String> {
    let key = format!("url.{}.insteadOf", file.display());
    run(project, &["config", "--local", &key, address]).map(drop)
}

/// The commit a tag points to, or nothing when there is no such tag.
///
/// # Errors
/// When the repository cannot be read.
pub fn tag(store: &Path, location: &str, tag: &str) -> Result<Option<String>, String> {
    let name = format!("refs/tags/{tag}");
    let peeled = format!("{name}^{{}}");
    let text = run(store, &["ls-remote", "--", location, &name, &peeled])?;
    let find = |wanted: &str| {
        text.lines()
            .filter_map(|l| l.split_once('\t'))
            .find(|(_, n)| *n == wanted)
    };
    Ok(find(&peeled)
        .or_else(|| find(&name))
        .map(|(id, _)| id.to_owned()))
}

/// The committer date of a commit, in seconds.
///
/// # Errors
/// When the commit cannot be obtained.
pub fn date(store: &Path, location: &str, commit: &str) -> Result<i64, String> {
    run(
        store,
        &[
            "fetch",
            "--quiet",
            "--depth=1",
            "--filter=tree:0",
            "--",
            location,
            commit,
        ],
    )?;
    let text = run(store, &["show", "--no-patch", "--format=%ct", commit])?;
    text.trim()
        .parse()
        .map_err(|_| format!("git gave no date for {commit}."))
}

/// A branch's first parents, newest first, each with its committer date.
///
/// # Errors
/// When there is no such branch or it cannot be obtained.
pub fn history(store: &Path, location: &str, branch: &str) -> Result<Vec<(String, i64)>, String> {
    let name = format!("refs/heads/{branch}");
    let text = run(store, &["ls-remote", "--", location, &name])?;
    let tip = text.split('\t').next().unwrap_or_default();
    if tip.is_empty() {
        return Err(format!("There is no branch named {branch}."));
    }
    run(
        store,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--filter=tree:0",
            "--",
            location,
            tip,
        ],
    )?;
    let text = run(store, &["log", "--first-parent", "--format=%H %ct", tip])?;
    text.lines()
        .map(|line| {
            let (id, date) = line
                .split_once(' ')
                .ok_or("git gave an unexpected history.")?;
            Ok((
                id.to_owned(),
                date.parse().map_err(|_| "git gave an unexpected date.")?,
            ))
        })
        .collect()
}

/// The names of the files at the top of a commit that is in the store. Folders and links are left out.
///
/// # Errors
/// When git cannot read the commit.
pub fn top(contents: &Path, commit: &str) -> Result<Vec<String>, String> {
    let list = run(contents, &["ls-tree", "-z", "--full-tree", commit])?;
    Ok(list
        .split_terminator('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .filter(|(facts, _)| facts.starts_with("100"))
        .map(|(_, name)| name.to_owned())
        .collect())
}

/// The path of every file in the last entry of the history.
///
/// # Errors
/// When there is none.
pub fn all_saved(project: &Path) -> Result<Vec<String>, String> {
    let list = run(project, &["ls-tree", "-r", "-z", "--name-only", "HEAD"])?;
    Ok(list.split_terminator('\0').map(str::to_owned).collect())
}

/// The wanted files of a commit, each with the name it gets in the graph.
///
/// # Errors
/// When the commit cannot be obtained, or has none of the files of a wanted path.
pub fn files(
    contents: &Path,
    location: &str,
    commit: &str,
    paths: &Paths,
) -> Result<Vec<(String, Content)>, String> {
    if run(contents, &["cat-file", "-e", &format!("{commit}^{{tree}}")]).is_err() {
        run(
            contents,
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--depth=1",
                "--",
                location,
                commit,
            ],
        )?;
    }
    let list = run(contents, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let (facts, files): (Vec<&str>, Vec<&str>) = list
        .split_terminator('\0')
        .map(|entry| entry.split_once('\t'))
        .collect::<Option<_>>()
        .ok_or("git gave an unexpected list of files.")?;
    let mut found = Vec::new();
    let mut wanted = Vec::new();
    for (number, name) in paths.pick(&files)? {
        let facts: Vec<&str> = facts[number].split(' ').collect();
        let [mode, _, id] = facts[..] else {
            return Err("git gave an unexpected list of files.".to_owned());
        };
        let content = match mode {
            "120000" => Content::Other("link to another file"),
            "160000" => Content::Other("another repository"),
            _ => {
                wanted.push((found.len(), id));
                Content::Bytes(Vec::new())
            }
        };
        found.push((name.to_owned(), content));
    }
    let ids: String = wanted.iter().flat_map(|(_, id)| [id, "\n"]).collect();
    let bytes = objects(contents, ids)?;
    let mut rest = &bytes[..];
    for (number, _) in wanted {
        let (content, after) = object(rest).ok_or("git gave an unexpected file.")?;
        found[number].1 = Content::Bytes(content.to_vec());
        rest = after;
    }
    Ok(found)
}

/// Asks git for many objects at once.
fn objects(store: &Path, ids: String) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| format!("git could not read the files: {e}");
    let mut child = Command::new("git")
        .arg("-C")
        .arg(store)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut input = child.stdin.take().ok_or("git takes no input.")?;
    // Written apart from the reading, so that neither side waits for the other.
    let writer = std::thread::spawn(move || input.write_all(ids.as_bytes()));
    let output = child.wait_with_output().map_err(failed)?;
    writer
        .join()
        .map_err(|_| "git could not be asked for the files.")?
        .map_err(failed)?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err("git could not read the files.".to_owned())
    }
}

/// The first object in an answer, and what comes after it.
fn object(answer: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = answer.iter().position(|b| *b == b'\n')?;
    let size: usize = std::str::from_utf8(&answer[..end])
        .ok()?
        .rsplit(' ')
        .next()?
        .parse()
        .ok()?;
    let content = answer.get(end + 1..end + 1 + size)?;
    Some((content, answer.get(end + 2 + size..)?))
}

/// The committer date of each commit that is in the store already, in seconds. Uses no network.
///
/// # Errors
/// When git cannot read the store.
pub fn dates(store: &Path, commits: &[&str]) -> Result<HashMap<String, i64>, String> {
    if commits.is_empty() {
        return Ok(HashMap::new());
    }
    let mut args = vec![
        "log",
        "--no-walk",
        "--ignore-missing",
        "--no-patch",
        "--format=%H %ct",
    ];
    args.extend(commits);
    let text = run(store, &args)?;
    Ok(text
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter_map(|(id, date)| Some((id.to_owned(), date.parse().ok()?)))
        .collect())
}

/// Every entry in the project's history, newest first: a NUL, its date in seconds, a space and its
/// message, then the files it changed. Nothing when the project has no entry yet.
///
/// # Errors
/// When git cannot read the history.
pub fn entries(project: &Path) -> Result<String, String> {
    if run(project, &["rev-parse", "--quiet", "--verify", "HEAD"]).is_err() {
        return Ok(String::new());
    }
    run(
        project,
        &["log", "--format=%x00%ct %s", "--name-only", "--no-renames"],
    )
}

/// Checks that the person has set the name and email that git will save with an entry. Git must not
/// make them up from the names of the user and the machine.
///
/// # Errors
/// When either is not set.
pub fn identity(project: &Path) -> Result<(), String> {
    for who in ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"] {
        run(project, &["-c", "user.useConfigOnly=true", "var", who]).map_err(|_| {
            "git needs a name and email to save with each entry. Both are public if you publish the \
             project. Run:\n  git config --global user.name \"<name>\"\n  git config --global user.email \"<email>\""
        })?;
    }
    Ok(())
}

/// True when any of these files differs from the last entry.
///
/// # Errors
/// When git cannot compare them.
pub fn changed(project: &Path, files: &[String]) -> Result<bool, String> {
    let mut args = vec![
        "status",
        "--porcelain",
        "--ignored",
        "--untracked-files=all",
        "--",
    ];
    args.extend(files.iter().map(String::as_str));
    run(project, &args).map(|text| !text.is_empty())
}

/// Saves these files as one entry, and leaves every other changed file alone.
///
/// # Errors
/// When git cannot save them.
pub fn save(project: &Path, message: &str, files: &[String]) -> Result<(), String> {
    let files = files.iter().map(String::as_str);
    let mut add = vec!["add", "--"];
    add.extend(files.clone());
    run(project, &add)?;
    let mut commit = vec![
        "-c",
        "user.useConfigOnly=true",
        "commit",
        "--quiet",
        "-m",
        message,
        "--",
    ];
    commit.extend(files);
    run(project, &commit).map(drop)
}
