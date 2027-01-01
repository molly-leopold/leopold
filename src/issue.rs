//! The GitHub issues that ask for a graph to be updated. Whatever watches the sources opens them, and
//! Leopold closes them. A hidden line of JSON in each one says which release it is about.

use serde::Deserialize;

use crate::model;

/// The label of every issue that asks for an update. Only people who may manage a repository can set
/// a label, so a stranger's issue is never acted on.
pub const LABEL: &str = "graph-update";

const START: &str = "<!-- leopold:";
const END: &str = "-->";

/// An issue that asks for one release of one source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub number: u64,
    /// The public address of the source, as `sources.toml` gives it.
    pub repo: String,
    pub version: String,
    pub change: Change,
}

/// Why an issue was opened.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    #[default]
    New,
    /// The release now points at another commit.
    Moved,
    /// The release is gone, so there is nothing to build.
    Removed,
}

/// An issue as GitHub's API gives it. A pull request comes in the same list.
#[derive(Deserialize)]
struct Issue {
    number: u64,
    body: Option<String>,
    pull_request: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Mark {
    repo: String,
    version: String,
    #[serde(default)]
    change: Change,
}

/// Reads the issues in one or more JSON lists, lowest number first, and leaves out those that do not
/// name a release.
///
/// # Errors
/// When the text is not a list of issues.
pub fn asks(text: &str) -> Result<Vec<Ask>, String> {
    let mut asks = Vec::new();
    for page in serde_json::Deserializer::from_str(text).into_iter::<Vec<Issue>>() {
        let page = page.map_err(|e| format!("GitHub gave an unexpected list of issues: {e}"))?;
        asks.extend(page.into_iter().filter_map(|issue| {
            let mark = issue.pull_request.is_none().then(|| mark(&issue.body?))??;
            Some(Ask {
                number: issue.number,
                repo: mark.repo,
                version: mark.version,
                change: mark.change,
            })
        }));
    }
    asks.sort_by_key(|ask| ask.number);
    Ok(asks)
}

fn mark(body: &str) -> Option<Mark> {
    let (_, rest) = body.split_once(START)?;
    let (json, _) = rest.split_once(END)?;
    let mark: Mark = serde_json::from_str(json.trim()).ok()?;
    let sound =
        model::public_address("repo", &mark.repo).is_ok() && model::version(&mark.version).is_ok();
    sound.then_some(mark)
}

/// The `owner/name` of a repository on GitHub, from the address git uses for it.
#[must_use]
pub fn slug(address: &str) -> Option<&str> {
    let rest = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|start| address.strip_prefix(start))?;
    let rest = rest.trim_end_matches('/');
    let slug = rest.strip_suffix(".git").unwrap_or(rest);
    owner_and_name(slug).is_ok().then_some(slug)
}

/// Splits `owner/name`.
///
/// # Errors
/// When the text is not the owner and name of a repository on GitHub.
pub fn owner_and_name(slug: &str) -> Result<(&str, &str), String> {
    let usable = |part: &str| {
        !part.is_empty()
            && !part.starts_with(['.', '-'])
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    slug.split_once('/')
        .filter(|(owner, name)| usable(owner) && usable(name))
        .ok_or_else(|| format!("{slug:?} is not a repository on GitHub, such as you/laravel."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(number: u64, body: &str) -> String {
        serde_json::json!({ "number": number, "body": body }).to_string()
    }

    const MARK: &str = "Laravel 12.2.0 is out.\n\n<!-- leopold: {\"repo\":\"https://github.com/laravel/framework\",\
                        \"version\":\"12.2.0\",\"change\":\"new\"} -->\n";

    #[test]
    fn issues_are_read_from_every_page_in_order() {
        let text = format!("[{}][{}]", issue(9, MARK), issue(4, MARK));
        let numbers: Vec<u64> = asks(&text).unwrap().iter().map(|a| a.number).collect();
        assert_eq!(numbers, [4, 9]);
        assert!(asks("[]").unwrap().is_empty());
        assert!(asks("{\"message\":\"Not Found\"}").is_err());
    }

    #[test]
    fn an_issue_without_a_sound_mark_is_left_out() {
        for body in [
            "Please update.",
            "<!-- leopold: {\"version\":\"12.2.0\"} -->",
            "<!-- leopold: {\"repo\":\"https://github.com/a/b\",\"version\":\"../12\"} -->",
            "<!-- leopold: {\"repo\":\"/Users/me/b\",\"version\":\"12.2.0\"} -->",
        ] {
            assert!(asks(&format!("[{}]", issue(1, body))).unwrap().is_empty());
        }
        let none = "[{\"number\":1,\"body\":null}]";
        assert!(asks(none).unwrap().is_empty());
        let pull = serde_json::json!([{ "number": 1, "body": MARK, "pull_request": {} }]);
        assert!(asks(&pull.to_string()).unwrap().is_empty());
    }

    #[test]
    fn a_slug_comes_from_any_address_of_github() {
        for address in [
            "https://github.com/you/laravel",
            "https://github.com/you/laravel.git",
            "git@github.com:you/laravel.git",
            "ssh://git@github.com/you/laravel",
        ] {
            assert_eq!(slug(address), Some("you/laravel"), "{address}");
        }
        for other in [
            "/home/you/laravel",
            "https://example.com/you/laravel",
            "https://github.com/you",
        ] {
            assert_eq!(slug(other), None, "{other}");
        }
    }
}
