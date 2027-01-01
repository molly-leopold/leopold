//! Runs the program against real git repositories on this machine and a stand-in for GitHub's `gh`.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

mod lab;

use lab::{commit, git, lab, Lab};

/// Notes each call and what it was sent, and answers from files beside it.
const GH: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$3 $4 $5" >> "$here/calls"
case "$*" in *--input*) cat >> "$here/calls"; echo >> "$here/calls";; esac
case "$4" in
  user) echo '{"login":"chosen"}';;
  user/repos) if [ -e "$here/taken" ]; then echo 'name already exists' >&2; exit 1; fi; echo '{}';;
  repos/*/git/trees/HEAD*) cat "$here/watched";;
  repos/*/git/blobs/*) cat "$here/sources";;
  repos/*/git/trees) echo "{\"sha\":\"$(cat "$here/tree")\"}";;
  repos/*/git/commits) echo '{"sha":"made"}';;
  repos/*/commits/main) echo '{"sha":"tip","commit":{"tree":{"sha":"before"}}}';;
  *issues\?*) cat "$here/issues";;
  *) echo '{"default_branch":"main"}';;
esac
"#;
const MIT: &str = "The MIT License\n\nCopyright (c) Code & Co <code@example.com>\n\nPermission is hereby \
                   granted, free of charge, to any person obtaining a copy\nof it, if this notice is in all \
                   copies or substantial portions of it.\n";
const ADDRESS: &str = "https://github.com/chosen/project";

struct Desk {
    lab: Lab,
    project: PathBuf,
}

/// The project of [`lab`], where the public address of its graphs leads to a repository on this machine.
fn desk(name: &str) -> Desk {
    let (lab, ..) = lab(name);
    let project = lab.0.join("project");
    for folder in ["bin", "public"] {
        fs::create_dir(lab.0.join(folder)).unwrap();
    }
    git(&lab.0.join("public"), 0, &["init", "-q", "--bare"]);
    let gh = lab.0.join("bin/gh");
    fs::write(&gh, GH).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(lab.0.join("bin/issues"), "[]").unwrap();
    fs::write(lab.0.join("bin/tree"), "after").unwrap();
    fs::write(lab.0.join("bin/watched"), "{\"tree\":[]}").unwrap();
    let code = lab.0.join("code");
    fs::create_dir(code.join("src")).unwrap();
    fs::write(code.join("src/a.php"), "<?php\nclass A {}\n").unwrap();
    git(&code, 20, &["add", "--all"]);
    commit(&code, 20);
    licence(&lab.0.join("docs"), "license.md", 19);
    licence(&code, "LICENSE", 20);
    git(&code, 20, &["tag", "-f", "v1.2.0"]);
    let public = format!("url.{}.insteadOf", lab.0.join("public").display());
    for (key, value) in [
        ("user.name", "Chosen"),
        ("user.email", "chosen@example.com"),
        (&public, ADDRESS),
    ] {
        git(&project, 0, &["config", key, value]);
    }
    Desk { lab, project }
}

fn licence(folder: &Path, name: &str, date: u32) {
    fs::write(folder.join(name), MIT).unwrap();
    git(folder, date, &["add", "--all"]);
    commit(folder, date);
}

impl Desk {
    fn leopold(&self, args: &[&str]) -> Result<String, String> {
        self.leopold_in(&self.lab.0, args)
    }

    fn leopold_in(&self, folder: &Path, args: &[&str]) -> Result<String, String> {
        self.run(folder, args, "")
    }

    /// Runs `leopold add` with these answers.
    fn answer(&self, answers: &str) -> Result<String, String> {
        self.run(&self.lab.0, &["add"], answers)
    }

    fn run(&self, folder: &Path, args: &[&str], answers: &str) -> Result<String, String> {
        let path = std::env::var("PATH").unwrap();
        let typed = self.lab.0.join("typed");
        fs::write(&typed, answers).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_leopold"))
            .args(args)
            .stdin(fs::File::open(typed).unwrap())
            .current_dir(folder)
            .env(
                "PATH",
                format!("{}:{path}", self.lab.0.join("bin").display()),
            )
            .env("LEOPOLD_HOME", self.lab.0.join("home"))
            .env("HOME", self.lab.0.join("me"))
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        if output.status.success() {
            Ok(text(output.stdout))
        } else {
            Err(text(output.stderr))
        }
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.lab.0.join("bin/calls")).unwrap_or_default()
    }

    fn issue(&self, source: &str, version: &str, change: &str) {
        let body = format!(
            "<!-- leopold: {{\"repo\":\"https://leopold.invalid/{source}\",\"version\":\"{version}\",\"change\":\"{change}\"}} -->"
        );
        let list = serde_json::json!([{ "number": 7, "body": body }]);
        fs::write(self.lab.0.join("bin/issues"), list.to_string()).unwrap();
    }

    fn published(&self) -> String {
        git(
            &self.lab.0.join("public"),
            0,
            &["for-each-ref", "--format=%(objectname)"],
        )
    }
}

fn head(folder: &Path) -> String {
    git(folder, 0, &["rev-parse", "HEAD"])
}

#[test]
fn a_new_project_is_a_repository_with_its_sources() {
    let desk = desk("new");
    let code = "https://leopold.invalid/code";
    desk.leopold(&["new", "fresh", code, "https://leopold.invalid/docs"])
        .unwrap();
    assert_eq!(
        fs::read_to_string(desk.lab.0.join("me/graphs/fresh/sources.toml")).unwrap(),
        lab::SOURCES
    );
    let again = desk.leopold(&["new", "fresh", code]).unwrap_err();
    assert!(again.contains("exists already"), "{again}");
    assert!(desk.leopold(&["new", "other", "/home/me/code"]).is_err());
    assert!(!desk.lab.0.join("me/graphs/other").exists());
}

#[test]
fn a_project_is_found_by_name_from_any_folder() {
    let desk = desk("named");
    let away = desk.lab.0.join("away");
    fs::create_dir(&away).unwrap();
    let issues = |name| desk.leopold_in(&away, &["issues", name]);
    let error = issues("fresh").unwrap_err();
    assert!(error.contains("no project named fresh"), "{error}");

    let code = "https://leopold.invalid/code";
    desk.leopold(&["new", "fresh", code]).unwrap();
    issues("fresh").unwrap();
    // One in the usual place needs no list.
    fs::remove_dir_all(desk.lab.0.join("home")).unwrap();
    issues("fresh").unwrap();

    // One that was made by its path is found too, unless the name then means two projects.
    desk.leopold(&["new", "./elsewhere/other", code]).unwrap();
    issues("other").unwrap();
    let again = desk.leopold(&["new", "other", code]).unwrap_err();
    assert!(again.contains("elsewhere/other"), "{again}");
    desk.leopold(&["new", "./elsewhere/fresh", code]).unwrap();
    let error = issues("fresh").unwrap_err();
    assert!(
        error.contains("More than one") && error.contains("me/graphs/fresh"),
        "{error}"
    );
    issues("../elsewhere/fresh").unwrap();
}

#[test]
fn a_folder_that_is_not_a_project_is_passed_over() {
    let desk = desk("app");
    desk.leopold(&["new", "fresh", "https://leopold.invalid/code"])
        .unwrap();
    let app = desk.lab.0.join("fresh");
    fs::create_dir(&app).unwrap();
    git(&app, 0, &["init", "-q"]);
    desk.leopold(&["issues", "fresh"]).unwrap();
}

#[test]
fn publishing_makes_the_repository_once() {
    let desk = desk("publish");
    let early = desk
        .leopold(&["publish", "project", "chosen/project"])
        .unwrap_err();
    assert!(early.contains("Build a version first"), "{early}");
    desk.leopold(&["project", "1.2.0"]).unwrap();
    assert_eq!(desk.calls(), "");

    desk.leopold(&["publish", "project", "chosen/project"])
        .unwrap();
    let calls = desk.calls();
    for part in [
        "POST user/repos",
        "\"private\":false",
        "watch/tracked/project/releases.toml",
        "PATCH repos/molly-leopold/leopold/git/refs/heads/main",
    ] {
        assert!(calls.contains(part), "{part} is not in {calls}");
    }
    assert_eq!(desk.published(), head(&desk.project));
    fs::remove_file(desk.lab.0.join("bin/calls")).unwrap();
    fs::write(desk.lab.0.join("bin/tree"), "before").unwrap();
    desk.leopold(&["publish", "project"]).unwrap();
    assert!(desk
        .leopold(&["publish", "project", "chosen/other"])
        .is_err());
    let calls = desk.calls();
    assert!(
        !calls.contains("user/repos") && !calls.contains("PATCH"),
        "{calls}"
    );
}

#[test]
fn a_published_version_gets_its_credits_when_it_is_built_again() {
    let desk = desk("credits");
    desk.leopold(&["project", "1.2.0"]).unwrap();
    let file = desk.project.join("1.2.0/CREDITS.md");
    let credits = fs::read_to_string(&file).unwrap();
    assert_eq!(credits.matches(MIT.trim_end()).count(), 2, "{credits}");
    desk.leopold(&["publish", "project", "chosen/project"])
        .unwrap();

    // As an earlier Leopold left it.
    git(&desk.project, 0, &["rm", "-q", "1.2.0/CREDITS.md"]);
    commit(&desk.project, 0);
    let before = desk.published();
    let error = desk.leopold(&["publish", "project"]).unwrap_err();
    assert!(
        error.contains("1.2.0") && !error.contains("sources.toml"),
        "{error}"
    );
    assert_eq!(desk.published(), before);
    let said = desk.leopold(&["project", "1.2.0"]).unwrap();
    assert!(said.contains("saved     1.2.0"), "{said}");
    assert_eq!(fs::read_to_string(&file).unwrap(), credits);
    desk.leopold(&["publish", "project"]).unwrap();
    assert_eq!(desk.published(), head(&desk.project));
}

#[test]
fn publishing_keeps_the_readme_up_to_date_until_a_person_changes_it() {
    let desk = desk("readme");
    desk.leopold(&["project", "1.2.0"]).unwrap();
    desk.leopold(&["publish", "project", "chosen/project"])
        .unwrap();
    let file = desk.project.join("README.md");
    let text = fs::read_to_string(&file).unwrap();
    let id = git(
        &desk.lab.0.join("code"),
        0,
        &["rev-parse", "v1.2.0^{commit}"],
    );
    assert!(
        text.starts_with("# project\n") && text.contains(&id),
        "{text}"
    );
    assert_eq!(desk.published(), head(&desk.project));
    desk.leopold(&["publish", "project"]).unwrap();
    assert_eq!(desk.published(), head(&desk.project));
    assert_eq!(git(&desk.project, 0, &["rev-list", "--count", "HEAD"]), "2");

    // As an earlier Leopold left it.
    git(&desk.project, 0, &["rm", "-q", "README.md"]);
    git(&desk.project, 0, &["add", "--all"]);
    commit(&desk.project, 0);
    let said = desk.leopold(&["publish", "project"]).unwrap();
    assert!(said.contains("saved     README.md"), "{said}");

    let own = text.replace("# project", "# My graph");
    fs::write(&file, &own).unwrap();
    git(&desk.project, 0, &["add", "--all"]);
    commit(&desk.project, 0);
    let said = desk.leopold(&["publish", "project"]).unwrap();
    assert!(said.contains("kept"), "{said}");
    assert_eq!(fs::read_to_string(&file).unwrap(), own);
    assert_eq!(desk.published(), head(&desk.project));
}

#[test]
fn a_source_with_no_licence_on_record_stops_publishing() {
    let desk = desk("unlicensed");
    let code = desk.lab.0.join("code");
    fs::write(code.join("LICENSE"), "All rights reserved.\n").unwrap();
    git(&code, 20, &["add", "--all"]);
    commit(&code, 20);
    git(&code, 20, &["tag", "-f", "v1.2.0"]);
    let said = desk.leopold(&["project", "1.2.0"]).unwrap();
    assert!(said.contains("license = "), "{said}");

    let publish = ["publish", "project", "chosen/project"];
    let error = desk.leopold(&publish).unwrap_err();
    assert!(
        error.contains("add to https://leopold.invalid/code:")
            && !error.contains("invalid/docs")
            && !error.contains("credit = "),
        "{error}"
    );
    assert_eq!(desk.calls(), "");

    let allowed = lab::SOURCES.replace("tag =", "license = \"Used with permission\"\ntag =");
    fs::write(desk.project.join("sources.toml"), allowed).unwrap();
    desk.leopold(&["project", "1.2.0"]).unwrap();
    desk.leopold(&publish).unwrap();
    assert!(desk.calls().contains("Used with permission"));
}

#[test]
fn a_repository_is_named_after_its_folder_under_the_chosen_owner() {
    for (chosen, owner) in [(None, "molly-leopold"), (Some("graphs"), "graphs")] {
        let desk = desk(&format!("owner-{owner}"));
        desk.leopold(&["project", "1.2.0"]).unwrap();
        let public = format!("url.{}.insteadOf", desk.lab.0.join("public").display());
        let address = format!("https://github.com/{owner}/project");
        git(&desk.project, 0, &["config", &public, &address]);
        if let Some(chosen) = chosen {
            git(&desk.project, 0, &["config", "leopold.owner", chosen]);
        }
        desk.leopold(&["publish", "project"]).unwrap();
        let made = format!("POST orgs/{owner}/repos");
        assert!(desk.calls().contains(&made));
        assert_eq!(desk.published(), head(&desk.project));
    }
}

#[test]
fn a_project_watched_under_another_name_keeps_that_name() {
    let desk = desk("watched");
    let bin = desk.lab.0.join("bin");
    let tree = "{\"tree\":[{\"path\":\"watch/tracked/older/sources.toml\",\"sha\":\"a1\"}]}";
    fs::write(bin.join("watched"), tree).unwrap();
    fs::write(bin.join("sources"), lab::SOURCES).unwrap();
    git(&desk.project, 0, &["remote", "add", "origin", ADDRESS]);
    desk.leopold(&["update", "project", "1.2.0"]).unwrap();
    let calls = desk.calls();
    assert!(
        calls.contains("watch/tracked/older/releases.toml"),
        "{calls}"
    );
    assert!(!calls.contains("watch/tracked/project"), "{calls}");

    let other = lab::SOURCES.replace("invalid/code", "invalid/other");
    fs::write(bin.join("sources"), other).unwrap();
    fs::write(bin.join("watched"), tree.replace("older", "project")).unwrap();
    let error = desk.leopold(&["publish", "project"]).unwrap_err();
    assert!(error.contains("another project named project"), "{error}");
}

#[test]
fn a_release_that_is_gone_is_left_to_the_person() {
    let desk = desk("gone");
    git(&desk.project, 0, &["remote", "add", "origin", ADDRESS]);
    desk.issue("code", "1.1.0", "removed");
    assert!(desk.leopold(&["issues"]).unwrap().contains("removed"));
    let said = desk.leopold(&["update", "project"]).unwrap();
    assert!(said.contains("nothing to build"), "{said}");
    assert!(!desk.calls().contains("PATCH"));
}

#[test]
fn a_taken_name_leaves_the_project_unpublished() {
    let desk = desk("taken");
    desk.leopold(&["project", "1.2.0"]).unwrap();
    fs::write(desk.lab.0.join("bin/taken"), "").unwrap();
    let error = desk
        .leopold(&["publish", "project", "chosen/project"])
        .unwrap_err();
    assert!(error.contains("already exists"), "{error}");
    fs::remove_file(desk.lab.0.join("bin/taken")).unwrap();
    desk.leopold(&["publish", "project", "chosen/project"])
        .unwrap();
}

#[test]
fn an_update_builds_publishes_and_closes_the_issue() {
    let desk = desk("update");
    desk.issue("code", "1.2.0", "new");
    assert!(desk
        .leopold(&["issues"])
        .unwrap()
        .contains("#7     new      1.2.0"));
    assert!(desk.leopold(&["issues", "project"]).unwrap().contains("#7"));
    let early = desk.leopold(&["update", "project"]).unwrap_err();
    assert!(early.contains("leopold publish first"), "{early}");

    git(&desk.project, 0, &["remote", "add", "origin", ADDRESS]);
    desk.leopold(&["update", "project"]).unwrap();
    let head = head(&desk.project);
    assert_eq!(desk.published(), head);
    let calls = desk.calls();
    assert!(
        calls.contains("POST repos/molly-leopold/leopold/issues/7/comments"),
        "{calls}"
    );
    assert!(
        calls.contains(&format!("{ADDRESS}/tree/{head}/1.2.0")),
        "{calls}"
    );
    assert!(
        calls.contains("PATCH repos/molly-leopold/leopold/issues/7"),
        "{calls}"
    );
    assert!(!calls.contains(desk.lab.0.to_str().unwrap()), "{calls}");
}

#[test]
fn an_issue_for_another_project_is_left_alone() {
    let desk = desk("another");
    git(&desk.project, 0, &["remote", "add", "origin", ADDRESS]);
    git(
        &desk.project,
        0,
        &["config", "leopold.issues", "chosen/tracker"],
    );
    desk.issue("something-else", "1.2.0", "new");
    let said = desk.leopold(&["update", "project"]).unwrap();
    assert!(said.contains("No open issue"), "{said}");
    desk.leopold(&["update", "project", "1.2.0"]).unwrap();
    let calls = desk.calls();
    assert!(calls.contains("repos/chosen/tracker/issues?"), "{calls}");
    assert!(
        !calls.contains("PATCH repos/chosen/tracker/issues"),
        "{calls}"
    );
}

#[test]
fn a_moved_release_keeps_its_issue_open_until_the_record_is_changed() {
    let desk = desk("moves");
    git(&desk.project, 0, &["remote", "add", "origin", ADDRESS]);
    desk.leopold(&["project", "1.2.0"]).unwrap();
    let code = desk.lab.0.join("code");
    commit(&code, 50);
    git(&code, 50, &["tag", "-f", "v1.2.0"]);
    desk.issue("code", "1.2.0", "moved");
    let said = desk.leopold(&["update", "project"]).unwrap();
    assert!(said.contains("left open #7"), "{said}");
    assert!(!desk.calls().contains("issues/7"));

    fs::write(desk.project.join("releases.toml"), "").unwrap();
    let said = desk.leopold(&["update", "project"]).unwrap();
    assert!(said.contains("closed    #7"), "{said}");
}

#[test]
fn a_failed_version_closes_nothing() {
    let desk = desk("failed");
    git(&desk.project, 0, &["remote", "add", "origin", ADDRESS]);
    desk.issue("code", "9.9.9", "new");
    let error = desk.leopold(&["update", "project"]).unwrap_err();
    assert!(error.contains("no release tagged v9.9.9"), "{error}");
    assert!(!desk.calls().contains("PATCH"));
}

#[test]
fn a_project_of_only_books_is_published_and_not_watched() {
    let desk = desk("books");
    desk.leopold(&["project", "1.2.0"]).unwrap();
    let book = "[[source]]\nfile = \"isbn:9781484200773\"\n";
    fs::write(desk.project.join("sources.toml"), book).unwrap();
    git(&desk.project, 0, &["commit", "-qam", "Only a book"]);
    let text = desk
        .leopold(&["publish", "project", "chosen/project"])
        .unwrap();
    assert!(text.contains("not watched"), "{text}");
    assert!(!desk.calls().contains("watch/tracked"));
}

/// Sends GitHub addresses to the repositories of [`lab`], and sets a name for git, as a person's own
/// settings do.
fn settings(desk: &Desk) {
    let me = desk.lab.0.join("me");
    fs::create_dir(&me).unwrap();
    let mut text = "[user]\nname = Chosen\nemail = chosen@example.com\n".to_owned();
    for (folder, address) in [
        ("code", "https://github.com/chosen/code"),
        ("docs", "https://github.com/chosen/docs"),
        ("public", "https://github.com/molly-leopold/code"),
        ("none", "https://github.com/"),
    ] {
        let folder = desk.lab.0.join(folder);
        text += &format!("[url \"{}\"]\ninsteadOf = {address}\n", folder.display());
    }
    fs::write(me.join(".gitconfig"), text).unwrap();
}

#[test]
fn the_questions_lead_to_a_published_project() {
    let desk = desk("add");
    settings(&desk);
    let body = "<!-- leopold: {\"repo\":\"https://github.com/chosen/code\",\"version\":\"1.2.0\",\"change\":\"new\"} -->";
    let list = serde_json::json!([{ "number": 7, "body": body }]);
    fs::write(desk.lab.0.join("bin/issues"), list.to_string()).unwrap();

    let docs = desk.lab.0.join("docs");
    fs::write(docs.join("code.md"), "# Code\n").unwrap();
    git(&docs, 18, &["add", "--all"]);
    commit(&docs, 18);

    // GitHub, a website and then the code, the newest release, its folder, the documentation that was
    // found with its address, branch and page, the name, and yes twice.
    let answers = "\nhttps://example.com/docs\ngithub.com/chosen/code\n\n\n\n\n\n\n\n\ny\n";
    let said = desk.answer(answers).unwrap();
    assert!(said.contains("website is another choice"), "{said}");
    assert!(
        said.contains("found code.md in https://github.com/chosen/docs"),
        "{said}"
    );
    assert!(said.contains("closed    #7"), "{said}");
    let project = desk.lab.0.join("me/graphs/code");
    assert!(project.join("1.2.0/nodes.jsonl").is_file());
    let sources = fs::read_to_string(project.join("sources.toml")).unwrap();
    assert!(
        sources.contains("path = [\"src\"]")
            && sources.contains("path = [\"code.md\"]\nbranch = \"1.x\""),
        "{sources}"
    );
    assert_eq!(desk.published(), head(&project));
}

#[test]
fn nothing_is_made_or_published_without_a_yes() {
    let desk = desk("add-no");
    settings(&desk);
    let to_the_end = "1\nchosen/code\n\ngone\n\n5\nmine\n";
    let error = desk.answer(to_the_end).unwrap_err();
    assert!(error.contains("no answer"), "{error}");
    desk.answer(&format!("{to_the_end}no\n")).unwrap();
    assert!(!desk.lab.0.join("me/graphs").exists());

    let said = desk.answer(&format!("{to_the_end}\n\n")).unwrap();
    assert!(said.contains("leopold publish mine"), "{said}");
    assert!(desk.lab.0.join("me/graphs/mine/1.2.0").is_dir());
    assert_eq!(desk.calls(), "");
    assert_eq!(desk.published(), "");
}

#[test]
fn a_book_on_this_computer_is_added_by_its_isbn() {
    let desk = desk("add-book");
    settings(&desk);
    let book = desk.lab.0.join("me/book.pdf");
    fs::write(&book, lab::pdf(&["Queues"], &[])).unwrap();
    desk.answer("2\n978-1-4842-0077-3\n~/none.pdf\n~/book.pdf\n\nbook\n\n\n\n")
        .unwrap();
    let project = desk.lab.0.join("me/graphs/book");
    assert!(project.join("1.0/nodes.jsonl").is_file());
    let sources = fs::read_to_string(project.join("sources.toml")).unwrap();
    assert_eq!(sources, "[[source]]\nfile = \"isbn:9781484200773\"\n");

    let said = desk
        .answer("2\nisbn:9781484200773\n~/book.pdf\nCC-BY-4.0\nA \"B\" C\nfree\n\n\n\n")
        .unwrap();
    assert!(said.contains("Publish it now?"), "{said}");
    let credits = fs::read_to_string(desk.lab.0.join("me/graphs/free/1.0/CREDITS.md")).unwrap();
    assert!(
        credits.contains("licenses/by/4.0/") && credits.contains("- Credit: A \"B\" C"),
        "{credits}"
    );
}
