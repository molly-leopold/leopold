//! Calls to GitHub through `gh`, its own command-line tool, which holds the person's sign-in. Leopold
//! never sees a password or token.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

use crate::issue::{self, Ask, LABEL};

/// Stands for a `GET` that gives a file's own text in place of a description of it.
const RAW: &str = "RAW";

/// Asks GitHub's API for something, and sends it `input` when there is some.
fn api(method: &str, path: &str, input: Option<&Value>) -> Result<String, String> {
    let mut command = Command::new("gh");
    if method == RAW {
        let raw = "Accept: application/vnd.github.raw+json";
        command.args(["api", "--method", "GET", path, "--header", raw]);
    } else {
        command.args(["api", "--method", method, path]);
    }
    if method == "GET" {
        command.arg("--paginate");
    }
    if input.is_some() {
        command.args(["--input", "-"]).stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            format!(
                "gh, GitHub's command-line tool, could not be started: {e}\nInstall it from \
                 https://cli.github.com and run gh auth login."
            )
        })?;
    if let (Some(value), Some(mut stdin)) = (input, child.stdin.take()) {
        // When gh stops early, its own message below says why.
        let _ = stdin.write_all(value.to_string().as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("gh gave no answer: {e}"))?;
    if output.status.success() {
        String::from_utf8(output.stdout)
            .map_err(|_| "gh answered with text that is not UTF-8.".to_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Makes an empty public repository, for the signed-in person or for an organization.
///
/// # Errors
/// When the name is not usable or is taken, or the person may not make it.
pub fn create(slug: &str) -> Result<(), String> {
    let (owner, name) = issue::owner_and_name(slug)?;
    let user: Value = serde_json::from_str(&api("GET", "user", None)?)
        .map_err(|e| format!("GitHub gave an unexpected answer: {e}"))?;
    let mine = user["login"]
        .as_str()
        .is_some_and(|login| login.eq_ignore_ascii_case(owner));
    let path = if mine {
        "user/repos".to_owned()
    } else {
        format!("orgs/{owner}/repos")
    };
    let about = json!({
        "name": name,
        "private": false,
        "description": "Source and documentation graphs made by Leopold",
    });
    api("POST", &path, Some(&about))
        .map(drop)
        .map_err(|why| format!("{slug} cannot be made on GitHub.\n{why}"))
}

/// The files with this name in the folders of `place`, on the main branch: each folder's name and the
/// file's text.
///
/// # Errors
/// When GitHub cannot be asked.
pub fn files(slug: &str, place: &str, name: &str) -> Result<Vec<(String, String)>, String> {
    let read = || -> Result<Vec<(String, String)>, String> {
        let tree = api(
            "GET",
            &format!("repos/{slug}/git/trees/HEAD?recursive=1"),
            None,
        )?;
        let tree: Value = serde_json::from_str(&tree)
            .map_err(|e| format!("GitHub gave an unexpected answer: {e}"))?;
        let paths = tree["tree"].as_array().into_iter().flatten();
        let folders = paths.filter_map(|entry| {
            let rest = entry["path"].as_str()?.strip_prefix(place)?;
            let (folder, file) = rest.strip_prefix('/')?.split_once('/')?;
            (file == name).then(|| Some((folder.to_owned(), entry["sha"].as_str()?)))?
        });
        folders
            .map(|(folder, id)| {
                Ok((
                    folder,
                    api(RAW, &format!("repos/{slug}/git/blobs/{id}"), None)?,
                ))
            })
            .collect()
    };
    read().map_err(|why| format!("The watched projects in {slug} cannot be read.\n{why}"))
}

/// Sets these files of a repository in one commit on its main branch, and leaves the others alone.
/// Gives false when they already hold this text, and then changes nothing.
///
/// # Errors
/// When GitHub refuses, or someone else changed the branch in the meantime.
pub fn set_files(slug: &str, message: &str, files: &[(String, String)]) -> Result<bool, String> {
    let ask = |method: &str, path: &str, input: Option<&Value>| -> Result<Value, String> {
        serde_json::from_str(&api(method, path, input)?)
            .map_err(|e| format!("GitHub gave an unexpected answer: {e}"))
    };
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or("GitHub gave an unexpected answer.")
    };
    let set = || {
        let base = format!("repos/{slug}");
        let branch = text(&ask("GET", &base, None)?["default_branch"])?;
        let tip = ask("GET", &format!("{base}/commits/{branch}"), None)?;
        let (parent, before) = (text(&tip["sha"])?, text(&tip["commit"]["tree"]["sha"])?);
        let entries: Vec<Value> = files
            .iter()
            .map(|(path, content)| {
                json!({ "path": path, "mode": "100644", "type": "blob", "content": content })
            })
            .collect();
        let tree = json!({ "base_tree": before, "tree": entries });
        let after = text(&ask("POST", &format!("{base}/git/trees"), Some(&tree))?["sha"])?;
        if after == before {
            return Ok(false);
        }
        let commit = json!({ "message": message, "tree": after, "parents": [parent] });
        let commit = text(&ask("POST", &format!("{base}/git/commits"), Some(&commit))?["sha"])?;
        let tip = json!({ "sha": commit, "force": false });
        ask(
            "PATCH",
            &format!("{base}/git/refs/heads/{branch}"),
            Some(&tip),
        )?;
        Ok(true)
    };
    set().map_err(|why: String| {
        format!("The list of watched projects in {slug} cannot be changed.\n{why}")
    })
}

/// The open issues that ask for an update.
///
/// # Errors
/// When GitHub cannot be asked.
pub fn asks(slug: &str) -> Result<Vec<Ask>, String> {
    issue::owner_and_name(slug)?;
    let path = format!("repos/{slug}/issues?state=open&labels={LABEL}&per_page=100");
    let text = api("GET", &path, None)
        .map_err(|why| format!("The issues of {slug} cannot be read.\n{why}"))?;
    issue::asks(&text)
}

/// Comments on an issue and closes it.
///
/// # Errors
/// When GitHub refuses either.
pub fn close(slug: &str, number: u64, comment: &str) -> Result<(), String> {
    let path = format!("repos/{slug}/issues/{number}");
    api(
        "POST",
        &format!("{path}/comments"),
        Some(&json!({ "body": comment })),
    )
    .and_then(|_| {
        let done = json!({ "state": "closed", "state_reason": "completed" });
        api("PATCH", &path, Some(&done))
    })
    .map(drop)
    .map_err(|why| format!("Issue {number} of {slug} cannot be closed.\n{why}"))
}
