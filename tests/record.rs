//! Records releases from real git repositories on this machine, with no network.

use std::fs;

mod lab;

use leopold::model::Change;
use leopold::project;

use lab::{commit, git, lab, SOURCES};

#[test]
fn a_release_records_its_tag_and_the_docs_of_that_day() {
    let (lab, released, docs) = lab("release");
    let project = lab.0.join("project");
    let results = project::record(&project, "1.2.0").unwrap();
    assert_eq!(results[0].release.commit, released);
    assert_eq!(results[1].release.commit, docs);
    let first = fs::read_to_string(project.join("releases.toml")).unwrap();
    assert!(project::record(&project, "1.2.0")
        .unwrap()
        .iter()
        .all(|r| r.change == Change::Same));
    assert_eq!(
        fs::read_to_string(project.join("releases.toml")).unwrap(),
        first
    );
}

#[test]
fn a_moved_tag_is_reported_and_the_record_is_kept() {
    let (lab, released, _) = lab("moved");
    let project = lab.0.join("project");
    project::record(&project, "1.2.0").unwrap();
    let before = fs::read_to_string(project.join("releases.toml")).unwrap();
    let code = lab.0.join("code");
    commit(&code, 50);
    git(&code, 50, &["tag", "-f", "v1.2.0"]);
    assert_eq!(
        project::record(&project, "1.2.0").unwrap()[0].change,
        Change::Differs(released)
    );
    assert_eq!(
        fs::read_to_string(project.join("releases.toml")).unwrap(),
        before
    );
}

#[test]
fn an_unknown_version_records_nothing() {
    let (lab, ..) = lab("unknown");
    let project = lab.0.join("project");
    let error = project::record(&project, "1.3.0").unwrap_err();
    assert!(error.contains("no release tagged v1.3.0"), "{error}");
    assert!(!project.join("releases.toml").exists());
}

#[test]
fn no_private_path_reaches_a_file_git_would_save() {
    let (lab, ..) = lab("private");
    let project = lab.0.join("project");
    project::record(&project, "1.2.0").unwrap();
    git(&project, 60, &["add", "--all"]);
    commit(&project, 60);
    let saved = git(&project, 60, &["ls-files"]);
    assert_eq!(saved, "releases.toml\nsources.toml");
    for file in saved.lines() {
        assert!(!fs::read_to_string(project.join(file))
            .unwrap()
            .contains(lab.0.to_str().unwrap()));
    }
}

#[test]
fn a_folder_without_git_is_refused() {
    let (lab, ..) = lab("plain");
    let plain = lab.0.join("plain");
    fs::create_dir(&plain).unwrap();
    assert!(project::open(plain.to_str().unwrap())
        .unwrap_err()
        .contains("not a git repository"));
}

#[test]
fn a_project_in_a_linked_worktree_works() {
    let (lab, released, _) = lab("worktree");
    let (project, linked) = (lab.0.join("project"), lab.0.join("linked"));
    git(&project, 60, &["add", "sources.toml"]);
    commit(&project, 60);
    git(
        &project,
        60,
        &["worktree", "add", "-q", linked.to_str().unwrap()],
    );
    assert_eq!(
        project::record(&linked, "1.2.0").unwrap()[0].release.commit,
        released
    );
    assert!(linked.join("releases.toml").exists());
}

#[test]
fn the_private_store_can_be_deleted_without_changing_the_answer() {
    let (lab, ..) = lab("store");
    let project = lab.0.join("project");
    project::record(&project, "1.2.0").unwrap();
    fs::remove_dir_all(project.join(".git/leopold")).unwrap();
    assert!(project::record(&project, "1.2.0")
        .unwrap()
        .iter()
        .all(|r| r.change == Change::Same));
}

#[test]
#[ignore = "uses the network"]
fn six_laravel_releases_match_the_commits_found_by_hand() {
    let (lab, ..) = lab("laravel");
    let project = lab.0.join("laravel");
    fs::create_dir(&project).unwrap();
    git(&project, 0, &["init", "-q"]);
    let sources = SOURCES.replace(
        "https://leopold.invalid/code",
        "https://github.com/laravel/framework",
    );
    fs::write(
        project.join("sources.toml"),
        sources.replace(
            "https://leopold.invalid/docs",
            "https://github.com/laravel/docs",
        ),
    )
    .unwrap();
    for (version, code, docs) in [
        ("11.0.0", "6089f679d6d2", "659a0efce489"),
        ("11.44.1", "0883d4175f4e", "5098e264dd07"),
        ("12.0.0", "bd8aeb64d3f9", "f15d17fcea5c"),
        ("12.0.1", "d99e2385a6d4", "f15d17fcea5c"),
        ("12.1.0", "09f4a014c3fe", "78ba6edcdf00"),
        ("12.10.0", "be0d6f39e18d", "4d09ace14696"),
    ] {
        let found = project::record(&project, version).unwrap();
        assert!(
            found[0].release.commit.starts_with(code) && found[1].release.commit.starts_with(docs),
            "{version}: {found:?}"
        );
    }
}
