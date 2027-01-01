//! What a project records, and the rules that turn a version number into exact commits.

use std::collections::BTreeMap;

use serde::Deserialize;

/// One source of a project: a folder of a repository, a book or a documentation website.
#[derive(Debug)]
pub struct Source {
    /// Its public address. A book can have an ISBN instead, such as `isbn:9781484200773`.
    pub repo: String,
    /// What to read of the repository. Nothing for a book.
    pub path: Paths,
    pub tag: Option<String>,
    pub branch: Option<String>,
    /// True for everything that is not a repository, and so is known by a SHA-256.
    pub book: bool,
    /// True for a website.
    pub site: bool,
    /// Its licence, when a person has written it down.
    pub license: Option<String>,
    /// Who made it, in the words its licence asks for. May have several lines.
    pub credit: Option<String>,
}

/// The part of a repository to read, as [`folder`] gives each name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Paths {
    /// One folder or file. The files in a folder are named from that folder.
    One(String),
    /// Several folders and files. Every file is named from the top of the repository. A `*` stands for
    /// any one folder or file name.
    Many(Vec<String>),
}

impl Paths {
    /// The files to read and the names they get, from the paths of every file in the repository.
    ///
    /// # Errors
    /// When nothing has one of the paths.
    pub fn pick<'a>(&self, files: &[&'a str]) -> Result<Vec<(usize, &'a str)>, String> {
        let (wanted, whole) = match self {
            Self::One(path) => (std::slice::from_ref(path), false),
            Self::Many(paths) => (&paths[..], true),
        };
        let mut found = BTreeMap::new();
        for path in wanted {
            let mut any = false;
            for (number, file) in files.iter().enumerate() {
                if let Some(rest) = inside(path, file) {
                    any = true;
                    // A file that is asked for by its own path has nothing left, so it keeps its path.
                    let name = if whole || rest.is_empty() { file } else { rest };
                    found.insert(number, name);
                }
            }
            if !any && !path.is_empty() {
                return Err(format!("It has no {path}."));
            }
        }
        Ok(found.into_iter().collect())
    }
}

/// What is left of a file's path after the folder it is asked for by, or nothing when it is not in it.
fn inside<'a>(folder: &str, file: &'a str) -> Option<&'a str> {
    let mut rest = file;
    for part in folder.split('/').filter(|p| !p.is_empty()) {
        let (first, after) = rest.split_once('/').unwrap_or((rest, ""));
        if first.is_empty() || (part != "*" && part != first) {
            return None;
        }
        rest = after;
    }
    Some(rest)
}

/// The exact content of one source in a version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// The address of the source, as `sources.toml` writes it.
    pub repo: String,
    /// The full commit ID, or the SHA-256 of a book or of the copy of a website.
    pub commit: String,
    pub book: bool,
    pub site: bool,
}

/// `sources.toml`, which a person writes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sources {
    #[serde(rename = "source", default)]
    sources: Vec<SourceRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceRow {
    repo: Option<String>,
    path: Option<PathRow>,
    tag: Option<String>,
    branch: Option<String>,
    file: Option<String>,
    site: Option<String>,
    license: Option<String>,
    credit: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged, expecting = "path must be text or a list of texts")]
enum PathRow {
    One(String),
    Many(Vec<String>),
}

impl PathRow {
    fn check(&self) -> Result<Paths, String> {
        match self {
            Self::One(path) if path.split('/').any(|part| part == "*") => {
                Ok(Paths::Many(vec![folder(path)?]))
            }
            Self::One(path) => folder(path).map(Paths::One),
            Self::Many(paths) if paths.is_empty() => {
                Err("path is an empty list. Write . for all of the repository.".to_owned())
            }
            Self::Many(paths) => paths
                .iter()
                .map(|path| folder(path))
                .collect::<Result<_, _>>()
                .map(Paths::Many),
        }
    }
}

/// `releases.toml`, which Leopold adds to and a person may correct.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Releases {
    #[serde(rename = "release", default)]
    releases: Vec<ReleaseRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseRow {
    version: String,
    repo: Option<String>,
    commit: Option<String>,
    file: Option<String>,
    site: Option<String>,
    sha256: Option<String>,
}

/// How a source maps a version number to its content.
#[derive(Debug, PartialEq, Eq)]
pub enum Rule<'a> {
    Tag(&'a str),
    Branch(&'a str),
    /// A book or a website, whose address may hold the version.
    File,
}

impl Source {
    /// # Errors
    /// When a repository has both a tag and a branch, or neither.
    pub fn rule(&self) -> Result<Rule<'_>, String> {
        match (&self.tag, &self.branch) {
            (None, None) if self.book => Ok(Rule::File),
            (Some(tag), None) => Ok(Rule::Tag(tag)),
            (None, Some(branch)) => Ok(Rule::Branch(branch)),
            _ => Err(format!("{} needs either a tag or a branch.", self.repo)),
        }
    }
}

impl SourceRow {
    /// Checks one source. No refusal repeats an address or a path that was not checked, because it may
    /// be private.
    fn check(self) -> Result<Source, String> {
        let license = self.license.map(|t| words("license", &t)).transpose()?;
        let credit = self.credit.map(|t| words("credit", &t)).transpose()?;
        if license.as_ref().is_some_and(|l| l.contains('\n')) {
            return Err("license must be one line.".to_owned());
        }
        let source = match (self.repo, self.path, self.file, self.site) {
            (Some(repo), Some(path), None, None) => {
                public_address("repo", &repo)?;
                let path = path.check()?;
                Source {
                    repo,
                    path,
                    tag: self.tag,
                    branch: self.branch,
                    book: false,
                    site: false,
                    license,
                    credit,
                }
            }
            (None, None, file, site)
                if file.is_some() != site.is_some()
                    && self.tag.is_none()
                    && self.branch.is_none() =>
            {
                if let Some(file) = &file {
                    book_address(file)?;
                }
                if let Some(site) = &site {
                    public_address("site", site)?;
                }
                Source {
                    site: site.is_some(),
                    repo: file.or(site).unwrap_or_default(),
                    path: Paths::Many(Vec::new()),
                    tag: None,
                    branch: None,
                    book: true,
                    license,
                    credit,
                }
            }
            _ => return Err(
                "a repository needs repo, path and either tag or branch. A book needs only file, and a website only site."
                    .to_owned(),
            ),
        };
        source.rule()?;
        Ok(source)
    }
}

/// Words that a person wrote for others to read.
///
/// # Errors
/// When there are none, or they hold a character that cannot be shown.
pub fn words(field: &str, text: &str) -> Result<String, String> {
    let text = text.replace("\r\n", "\n").trim().to_owned();
    if text.is_empty() || text.contains(|c: char| c.is_control() && c != '\n') {
        return Err(format!("{field} must be plain words."));
    }
    Ok(text)
}

/// Reads and checks `sources.toml`.
///
/// # Errors
/// When the text is not valid, an address is not public, or a branch has no release tag to follow.
pub fn sources(text: &str) -> Result<Vec<Source>, String> {
    let rows = toml::from_str::<Sources>(text)
        .map_err(|e| format!("sources.toml cannot be read: {}", e.message()))?
        .sources;
    let mut sources: Vec<Source> = Vec::new();
    for (i, row) in rows.into_iter().enumerate() {
        let source = row
            .check()
            .map_err(|why| format!("Source {} in sources.toml: {why}", i + 1))?;
        if sources.iter().any(|earlier| earlier.repo == source.repo) {
            return Err(format!("{} is listed twice in sources.toml.", source.repo));
        }
        sources.push(source);
    }
    let tagged = sources.iter().filter(|s| s.tag.is_some()).count();
    let books = sources.iter().all(|s| s.book);
    if sources.is_empty() || (tagged != 1 && !(tagged == 0 && books)) {
        return Err(format!(
            "sources.toml needs exactly one source with a tag, unless it lists only books and websites. It has {tagged}."
        ));
    }
    Ok(sources)
}

/// Reads and checks `releases.toml`.
///
/// # Errors
/// When the text is not valid, or a commit or a SHA-256 is not a full one.
pub fn releases(text: &str) -> Result<Vec<Release>, String> {
    let rows = toml::from_str::<Releases>(text)
        .map_err(|e| format!("releases.toml cannot be read: {}", e.message()))?
        .releases;
    rows.into_iter()
        .map(|row| {
            let version = row.version;
            let site = row.site.is_some();
            let (repo, commit, book) = match (row.repo, row.commit, row.file, row.site, row.sha256) {
                (Some(repo), Some(commit), None, None, None) => (repo, commit, false),
                (None, None, Some(address), None, Some(sha256))
                | (None, None, None, Some(address), Some(sha256)) => (address, sha256, true),
                _ => {
                    return Err(format!(
                        "An entry of {version} in releases.toml needs repo and commit, or file or site and sha256."
                    ))
                }
            };
            if book && !(commit.len() == 64 && commit.bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err(format!(
                    "The sha256 of {version} for {repo} in releases.toml is not a full one."
                ));
            }
            if !book && !full_id(&commit) {
                return Err(format!(
                    "The commit of {version} for {repo} in releases.toml is not a full ID."
                ));
            }
            Ok(Release {
                version,
                repo,
                commit,
                book,
                site,
            })
        })
        .collect()
}

/// Accepts a public `https://` address with no credentials. The refusal never repeats the address,
/// because it may hold a private path or a password.
///
/// # Errors
/// When the address is a path, uses another scheme or holds a user name.
pub fn public_address(field: &str, address: &str) -> Result<(), String> {
    let Some(rest) = address.strip_prefix("https://") else {
        return Err(format!(
            "{field} must be a public https:// address. To read from a copy on your machine, keep the public \
             address and run this inside the project:\n  git config --local url.\"<your path>\".insteadOf \
             \"<public address>\""
        ));
    };
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || host.contains('@') {
        return Err(format!(
            "{field} must name a host and hold no user name or password."
        ));
    }
    if address.contains(|c: char| c.is_whitespace() || c.is_control() || "\"\\?#".contains(c)) {
        return Err(format!(
            "{field} holds a character that an address here may not have."
        ));
    }
    Ok(())
}

/// Accepts the address of a book: a public `https://` address of a file, or an ISBN.
///
/// # Errors
/// When it is neither. The refusal never repeats the address.
pub fn book_address(address: &str) -> Result<(), String> {
    let Some(number) = address.strip_prefix("isbn:") else {
        public_address("file", address)
            .map_err(|why| format!("{why}\nA book with no web address is named by its ISBN, such as isbn:9781484200773."))?;
        let path = address["https://".len()..].split_once('/');
        return match path {
            Some((_, path)) if !path.is_empty() && !path.ends_with('/') => Ok(()),
            _ => Err("file must be the address of the book's file.".to_owned()),
        };
    };
    if is_isbn(number) {
        Ok(())
    } else {
        Err("file holds an ISBN that is not valid. Write its 10 or 13 digits with no spaces or hyphens."
            .to_owned())
    }
}

/// Checks the length and the check digit of an ISBN.
fn is_isbn(number: &str) -> bool {
    let digits: Option<Vec<u32>> = number
        .char_indices()
        .map(|(i, c)| {
            if i == 9 && c == 'X' {
                Some(10)
            } else {
                c.to_digit(10)
            }
        })
        .collect();
    match digits.as_deref() {
        Some(d) if d.len() == 10 => {
            (1..=10).rev().zip(d).map(|(w, d)| w * d).sum::<u32>() % 11 == 0
        }
        Some(d) if d.len() == 13 => {
            !d.contains(&10)
                && [1, 3]
                    .iter()
                    .cycle()
                    .zip(d)
                    .map(|(w, d)| w * d)
                    .sum::<u32>()
                    % 10
                    == 0
        }
        _ => false,
    }
}

/// The name of a book's file, which its pages have in the graph. An ISBN stands for itself, because
/// the name of a private copy is private.
#[must_use]
pub fn book_name(address: &str) -> &str {
    address.rsplit('/').next().unwrap_or(address)
}

/// The folder or file of a repository to read, as git names it. The whole repository is an empty name. The
/// refusal never repeats the path, because it may be a private one.
///
/// # Errors
/// When the path leads out of the repository.
pub fn folder(path: &str) -> Result<String, String> {
    let parts: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let inside = !path.starts_with(['/', '~']) && !path.contains(['\\', ':', '\0']);
    if path.is_empty() || !inside || parts.contains(&"..") {
        return Err(
            "path must be a folder or file inside the repository, such as src, or . for all of it."
                .to_owned(),
        );
    }
    Ok(parts.join("/"))
}

/// Accepts a version number that is safe as a folder name and as part of a git name.
///
/// # Errors
/// When the version does not start with a digit or holds anything but letters, digits, `.` and `-`.
pub fn version(text: &str) -> Result<(), String> {
    let plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if plain
        && text.starts_with(|c: char| c.is_ascii_digit())
        && !text.contains("..")
        && !text.ends_with('.')
    {
        Ok(())
    } else {
        Err(format!("{text:?} is not a version number such as 12.1.0."))
    }
}

/// Puts a version into a pattern such as `v{version}` or `{major}.x`.
#[must_use]
pub fn expand(pattern: &str, version: &str) -> String {
    let major = version.split('.').next().unwrap_or(version);
    pattern
        .replace("{version}", version)
        .replace("{major}", major)
}

/// The commit a branch was at on a date. `log` is the branch's first parents, newest first, each
/// with its committer date.
#[must_use]
pub fn at_date(log: &[(String, i64)], date: i64) -> Option<&str> {
    log.iter()
        .find(|(_, committed)| *committed <= date)
        .map(|(id, _)| id.as_str())
}

/// What to do with a commit that was looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Record,
    Same,
    /// The recorded commit, which is kept.
    Differs(String),
}

#[must_use]
pub fn compare(recorded: &[Release], found: &Release) -> Change {
    match recorded
        .iter()
        .find(|r| r.version == found.version && r.repo == found.repo)
    {
        None => Change::Record,
        Some(r) if r.commit == found.commit => Change::Same,
        Some(r) => Change::Differs(r.commit.clone()),
    }
}

/// `releases.toml` with new entries after what it already holds. Every value was checked, so none
/// needs escaping.
#[must_use]
pub fn append(text: &str, new: &[&Release]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !text.trim().is_empty() {
        parts.push(format!("{}\n", text.trim_end()));
    }
    parts.extend(new.iter().map(|r| {
        let (address, id) = if r.site {
            ("site", "sha256")
        } else if r.book {
            ("file", "sha256")
        } else {
            ("repo", "commit")
        };
        format!(
            "[[release]]\nversion = \"{}\"\n{address} = \"{}\"\n{id} = \"{}\"\n",
            r.version, r.repo, r.commit
        )
    }));
    parts.join("\n")
}

/// The folder name for a project copied from a web address.
///
/// # Errors
/// When the address is not public or does not end in a usable name.
pub fn project_name(address: &str) -> Result<&str, String> {
    public_address("repo", address)?;
    let path = address["https://".len()..].trim_end_matches('/');
    let name = path
        .split_once('/')
        .map_or("", |(_, rest)| rest.rsplit('/').next().unwrap_or_default());
    let name = name.trim_end_matches(".git");
    if name.is_empty() || name.starts_with(['.', '-']) {
        return Err("The address does not end in a project name.".to_owned());
    }
    Ok(name)
}

/// A full commit ID: 40 hexadecimal characters.
#[must_use]
pub fn full_id(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "09f4a014c3fea7726c6824f5e04fca6ee165e328";

    fn source(repo: &str, rule: &str) -> String {
        format!("[[source]]\nrepo = \"{repo}\"\npath = \"src\"\n{rule}\n")
    }

    #[test]
    fn several_folders_and_files_can_be_read() {
        let files = [
            "README.md",
            "a/src/x.php",
            "a/tests/x.php",
            "b/src/x.php",
            "src/a/y.php",
            "srcs/z.php",
        ];
        let pick = |path: &str| {
            let text = format!(
                "[[source]]\nrepo = \"https://e.com/a\"\npath = {path}\ntag = \"{{version}}\"\n"
            );
            sources(&text).map(|s| {
                let picked = s[0].path.pick(&files);
                picked.map(|p| p.into_iter().map(|(_, name)| name).collect::<Vec<_>>())
            })
        };
        assert_eq!(pick("\"src\""), Ok(Ok(vec!["a/y.php"])));
        assert_eq!(pick("\"README.md\""), Ok(Ok(vec!["README.md"])));
        assert_eq!(pick("\".\"").unwrap().unwrap().len(), files.len());
        let all = Ok(Ok(vec![
            "README.md",
            "a/src/x.php",
            "b/src/x.php",
            "src/a/y.php",
        ]));
        assert_eq!(pick("[\"*/src\", \"README.md\", \"src\", \"src/a\"]"), all);
        assert_eq!(
            pick("\"*/src\""),
            Ok(Ok(vec!["a/src/x.php", "b/src/x.php"]))
        );
        assert_eq!(
            pick("[\"src\", \"docs\"]"),
            Ok(Err("It has no docs.".to_owned()))
        );
        assert!(pick("[]").is_err() && pick("[\"../src\"]").is_err() && pick("3").is_err());
    }

    #[test]
    fn a_path_is_refused_and_never_repeated() {
        for private in [
            "/Users/me/framework",
            "../framework",
            "file:///Users/me/framework",
            "ext::sh -c me",
        ] {
            let error = sources(&source(private, "tag = \"v{version}\"")).unwrap_err();
            assert!(error.contains("insteadOf"), "{error}");
            assert!(
                !error.contains("me/framework") && !error.contains("sh -c"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_password_in_an_address_is_refused_and_never_repeated() {
        let error = sources(&source(
            "https://mary:secret@github.com/a/b",
            "tag = \"{version}\"",
        ))
        .unwrap_err();
        assert!(!error.contains("secret"), "{error}");
    }

    #[test]
    fn a_folder_stays_inside_its_repository() {
        assert_eq!(folder("."), Ok(String::new()));
        assert_eq!(folder("./src/Illuminate/"), Ok("src/Illuminate".to_owned()));
        for bad in ["", "/Users/me", "~/me", "../me", "src/../..", "C:\\me"] {
            let error = folder(bad).unwrap_err();
            assert!(
                !error.contains("me/") && !error.contains("Users"),
                "{error}"
            );
        }
    }

    #[test]
    fn a_project_has_one_source_with_a_tag() {
        let code = source("https://example.com/code", "tag = \"v{version}\"");
        let docs = source("https://example.com/docs", "branch = \"{major}.x\"");
        assert_eq!(sources(&format!("{code}{docs}")).unwrap().len(), 2);
        assert!(sources(&docs).is_err());
        assert!(sources(&format!("{code}{code}")).is_err());
        assert!(sources(&source("https://example.com/code", "")).is_err());
    }

    #[test]
    fn a_book_has_a_web_address_or_an_isbn() {
        let book = |file: &str| sources(&format!("[[source]]\nfile = \"{file}\"\n"));
        for good in [
            "https://example.com/{version}/book.pdf",
            "isbn:9781484200773",
            "isbn:080442957X",
        ] {
            assert_eq!(book(good).unwrap()[0].rule(), Ok(Rule::File), "{good}");
        }
        for bad in [
            "/Users/me/book.pdf",
            "http://example.com/me.pdf",
            "https://example.com",
            "isbn:9781484200774",
            "isbn:978-1-4842-0077-3",
            "isbn:/Users/me",
        ] {
            let error = book(bad).unwrap_err();
            assert!(
                !error.contains("me.pdf") && !error.contains("Users"),
                "{error}"
            );
        }
        let code = source("https://example.com/code", "tag = \"v{version}\"");
        assert!(sources(&format!("{code}file = \"https://example.com/a.pdf\"")).is_err());
        let docs = source("https://example.com/docs", "branch = \"1.x\"");
        let file = "[[source]]\nfile = \"https://example.com/a.pdf\"\n";
        assert!(
            sources(&format!("{docs}{file}")).is_err(),
            "no tag to follow"
        );
        assert_eq!(sources(&format!("{code}{file}")).unwrap().len(), 2);
    }

    #[test]
    fn a_website_has_a_public_address_and_nothing_else() {
        let site = |rest: &str| sources(&format!("[[source]]\n{rest}\n"));
        let found = site("site = \"https://example.com/docs/{major}/\"").unwrap();
        assert!(found[0].book && found[0].site);
        for bad in [
            "site = \"/Users/me/docs\"",
            "site = \"http://example.com/\"",
            "site = \"https://example.com/\"\ntag = \"v{version}\"",
            "site = \"https://example.com/\"\nfile = \"https://example.com/a.pdf\"",
        ] {
            let error = site(bad).unwrap_err();
            assert!(!error.contains("Users"), "{error}");
        }
    }

    #[test]
    fn a_version_is_safe_as_a_folder_and_a_git_name() {
        for good in ["12.1.0", "9.0.0-beta.1", "5.3"] {
            assert!(version(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "v12.1.0",
            "../12",
            "12..1",
            "12/1",
            "--upload-pack",
            "12.1.0 ",
            "12.",
        ] {
            assert!(version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn patterns_take_the_version_and_the_major_number() {
        assert_eq!(expand("v{version}", "12.1.0"), "v12.1.0");
        assert_eq!(expand("{major}.x", "12.1.0"), "12.x");
    }

    #[test]
    fn the_branch_commit_is_the_newest_one_not_after_the_release() {
        let log = [
            ("c".to_owned(), 30),
            ("b".to_owned(), 20),
            ("a".to_owned(), 10),
        ];
        assert_eq!(at_date(&log, 25), Some("b"));
        assert_eq!(at_date(&log, 20), Some("b"));
        assert_eq!(at_date(&log, 5), None);
    }

    #[test]
    fn a_recorded_commit_is_kept_when_the_source_moved() {
        let old = Release {
            version: "1.0.0".into(),
            repo: "https://example.com/a".into(),
            commit: ID.into(),
            book: false,
            site: false,
        };
        let moved = Release {
            commit: ID.replace('0', "1"),
            ..old.clone()
        };
        assert_eq!(compare(&[], &old), Change::Record);
        assert_eq!(compare(std::slice::from_ref(&old), &old), Change::Same);
        assert_eq!(
            compare(std::slice::from_ref(&old), &moved),
            Change::Differs(ID.into())
        );
    }

    #[test]
    fn entries_read_back_and_keep_what_was_there() {
        let release = Release {
            version: "1.0.0".into(),
            repo: "https://example.com/a".into(),
            commit: ID.into(),
            book: false,
            site: false,
        };
        let book = Release {
            repo: "isbn:9781484200773".into(),
            commit: ID.repeat(2)[..64].to_owned(),
            book: true,
            ..release.clone()
        };
        let site = Release {
            repo: "https://example.com/docs/".into(),
            site: true,
            ..book.clone()
        };
        let once = append("# my note\n\n\n", &[&release]);
        assert!(once.starts_with("# my note\n\n[[release]]"), "{once}");
        assert_eq!(
            releases(&append(&once, &[&book, &site])).unwrap(),
            [release, book, site]
        );
    }

    #[test]
    fn a_project_is_named_by_the_end_of_its_address() {
        assert_eq!(
            project_name("https://github.com/you/laravel.git"),
            Ok("laravel")
        );
        for bad in [
            "https://github.com",
            "https://github.com/you/..",
            "https://github.com/you/-x",
            "git@github.com:you/x",
        ] {
            assert!(project_name(bad).is_err(), "{bad}");
        }
    }
}
