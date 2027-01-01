//! Builds graphs from PDF books made here, with no network.

use std::fs;
use std::path::{Path, PathBuf};

use leopold::graph::{self, Content, File, FILES};
use leopold::model::Change;
use leopold::project;
use leopold::tracker::{self, Status};
use serde_json::{json, Value};

mod lab;

use lab::{git, pdf, Lab, PICTURE};

const ISBN: &str = "isbn:9781484200773";
/// A PDF that opens without a password and does not allow copying.
const NO_COPY: &[u8] = include_bytes!("books/no-copy.pdf");
/// A PDF that opens only with a password.
const PASSWORD: &[u8] = include_bytes!("books/password.pdf");

fn book() -> Vec<u8> {
    pdf(
        &[
            "Contents\nQueues 2",
            "1 Queues\nThe queue is slow. Call Worker::process or collect([1]) now.\nSee App\\Queue\\Worker too.",
            "Retrying\nA JobRunner retries.",
            PICTURE,
            "",
        ],
        &[
            (0, "Queues", 1),
            (1, "Retrying", 2),
            (1, "Retrying", 2),
            (0, "Queues", 3),
            (0, "Nowhere", 99),
        ],
    )
}

/// A project that lists only a book, read from a private file.
fn shelf(name: &str, bytes: &[u8]) -> (Lab, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("leopold-book-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    let file = root.join("my private copy.pdf");
    fs::write(&file, bytes).unwrap();
    git(&project, 0, &["init", "-q"]);
    let key = format!("url.{}.insteadOf", file.display());
    for (key, value) in [
        (key.as_str(), ISBN),
        ("user.name", "Chosen"),
        ("user.email", "chosen@example.com"),
    ] {
        git(&project, 0, &["config", "--local", key, value]);
    }
    fs::write(
        project.join("sources.toml"),
        format!("[[source]]\nfile = \"{ISBN}\"\n"),
    )
    .unwrap();
    (Lab(root), project, file)
}

fn parse(text: &str) -> Vec<Value> {
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn file(repo: &str, path: &str, content: Content) -> File {
    File {
        repo: format!("https://example.com/{repo}"),
        path: path.to_owned(),
        content,
    }
}

fn read(project: &Path, name: &str) -> String {
    fs::read_to_string(project.join("1.0").join(name)).unwrap()
}

#[test]
fn a_book_becomes_pages_sections_and_names() {
    let code = "<?php\nnamespace App\\Queue;\nclass Worker { function process() {} }\nclass JobRunner {}\nclass Queue {}\n";
    let help = "<?php\nfunction collect() {}\n";
    let bytes = |t: &str| Content::Bytes(t.as_bytes().to_vec());
    let files = [
        file("code", "Worker.php", bytes(code)),
        file("code", "helpers.php", bytes(help)),
        file("code", "guide.md", bytes("[book](manual.pdf#page=2)\n")),
        file("code", "manual.pdf", Content::Bytes(book())),
    ];
    let [nodes, edges, gaps, chunks, _] = graph::build(&files).unwrap().map(|t| parse(&t));
    let node = |id: &str| nodes.iter().find(|n| n["id"] == id);
    for (id, kind) in [
        ("manual.pdf", "file"),
        ("manual.pdf#page=2", "page"),
        ("manual.pdf#page=5", "page"),
        ("manual.pdf#queues", "section"),
        ("manual.pdf#queues/retrying", "section"),
        ("manual.pdf#queues/retrying-1", "section"),
        ("manual.pdf#queues-1", "section"),
    ] {
        assert_eq!(node(id).expect(id)["kind"], kind, "{id}");
    }
    assert_eq!(node("manual.pdf#queues").unwrap()["at"], json!([2, 8]));
    assert!(node("manual.pdf#nowhere").is_none());

    let edge = |from: &str, kind: &str, to: &str| {
        edges
            .iter()
            .any(|e| e["from"] == from && e["kind"] == kind && e["to"] == to)
    };
    for (from, kind, to) in [
        ("manual.pdf#page=2", "contains", "manual.pdf#queues"),
        (
            "manual.pdf#page=3",
            "contains",
            "manual.pdf#queues/retrying",
        ),
        ("manual.pdf#page=4", "contains", "manual.pdf#queues-1"),
        ("manual.pdf#page=2", "names", "App\\Queue\\Worker"),
        (
            "manual.pdf#page=2",
            "may_name",
            "App\\Queue\\Worker::process",
        ),
        ("manual.pdf#page=2", "may_name", "collect"),
        ("manual.pdf#page=3", "may_name", "App\\Queue\\JobRunner"),
        ("guide.md", "links_to", "manual.pdf#page=2"),
    ] {
        assert!(edge(from, kind, to), "{from} {kind} {to}");
    }
    assert!(!edge("manual.pdf#page=2", "may_name", "App\\Queue\\Queue"));
    assert!(chunks.iter().any(|c| c["of"] == "manual.pdf#page=2"));
    assert_eq!(
        gaps,
        [
            json!({"file": "manual.pdf", "reason": "outline entry without a page"}),
            json!({"file": "manual.pdf#page=4", "reason": "no readable text"}),
        ]
    );
}

#[test]
fn a_private_book_is_recorded_and_gives_the_same_graph_again() {
    let (lab, project, _) = shelf("private", &book());
    project::record(&project, "1.0").unwrap();
    assert!(project::build(&project, "1.0").unwrap());
    let releases = fs::read_to_string(project.join("releases.toml")).unwrap();
    assert!(releases.contains(&format!("file = \"{ISBN}\"\nsha256 = \"")));
    assert!(read(&project, "nodes.jsonl").contains(&format!("{ISBN}#page=2")));
    assert_eq!(
        project::record(&project, "1.0").unwrap()[0].change,
        Change::Same
    );
    assert!(!project::build(&project, "1.0").unwrap(), "nothing changed");
    for name in FILES {
        let text = read(&project, name);
        assert!(!text.contains("private") && !text.contains(lab.0.to_str().unwrap()));
        assert!(!text.contains("queue is slow"), "{name} holds a passage");
    }
}

#[test]
fn another_file_is_reported_and_builds_nothing() {
    let (_lab, project, copy) = shelf("other", &book());
    project::record(&project, "1.0").unwrap();
    project::build(&project, "1.0").unwrap();
    let before = read(&project, "nodes.jsonl");
    fs::write(&copy, pdf(&["Another"], &[])).unwrap();
    let results = project::record(&project, "1.0").unwrap();
    assert!(matches!(results[0].change, Change::Differs(_)));
    let error = project::build(&project, "1.0").unwrap_err();
    assert!(error.contains("is not the file recorded"), "{error}");
    assert_eq!(read(&project, "nodes.jsonl"), before);
}

#[test]
fn a_scan_says_that_it_has_no_text() {
    let (_lab, project, _) = shelf("scan", &pdf(&[PICTURE, PICTURE], &[(0, "One", 1)]));
    project::record(&project, "1.0").unwrap();
    project::build(&project, "1.0").unwrap();
    let gaps = parse(&read(&project, "gaps.jsonl"));
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0]["reason"], "no readable text");
}

#[test]
fn a_book_that_cannot_be_used_is_refused_and_not_recorded() {
    for (name, bytes, why) in [
        ("copy", NO_COPY, "locked against copying"),
        ("password", PASSWORD, "locked with a password"),
        ("epub", b"PK\x03\x04", "not a PDF"),
    ] {
        let (_lab, project, _) = shelf(name, bytes);
        let error = project::record(&project, "1.0").unwrap_err();
        assert!(error.contains(why), "{error}");
        assert!(!project.join("releases.toml").exists());
    }
    // One inside a repository leaves the rest of the graph alone.
    let files = [file("code", "a.pdf", Content::Bytes(NO_COPY.to_vec()))];
    let gaps = parse(&graph::build(&files).unwrap()[2]);
    assert_eq!(gaps[0]["reason"], "locked against copying");
}

#[test]
fn an_isbn_without_a_private_copy_says_how_to_set_one() {
    let (_lab, project, copy) = shelf("unset", &book());
    let key = format!("url.{}.insteadOf", copy.display());
    git(&project, 0, &["config", "--local", "--unset", &key]);
    let error = project::record(&project, "1.0").unwrap_err();
    assert!(error.contains("insteadOf"), "{error}");
}

#[test]
#[ignore = "uses the network"]
fn pro_git_is_read_from_its_web_address() {
    let (_lab, project, _) = shelf("progit", b"");
    fs::write(
        project.join("sources.toml"),
        "[[source]]\nfile = \"https://github.com/progit/progit2/releases/download/{version}/progit.pdf\"\n",
    )
    .unwrap();
    project::record(&project, "2.1.450").unwrap();
    project::build(&project, "2.1.450").unwrap();
    let nodes = parse(&fs::read_to_string(project.join("2.1.450/nodes.jsonl")).unwrap());
    let count = |kind: &str| nodes.iter().filter(|n| n["kind"] == kind).count();
    assert_eq!((count("page"), count("section")), (501, 123));
}

#[test]
fn a_book_is_listed_by_the_import_tracker() {
    let (_lab, project, _) = shelf("listed", &book());
    tracker::import(&project, "1.0", |_| ()).unwrap();
    let seen = tracker::look(&project);
    assert_eq!(seen.error, None);
    assert_eq!(seen.sources[0].repo, ISBN);
    assert_ne!(seen.imports[0].status, Status::Failed);
    assert_eq!(seen.imports[0].commits[0].date, None);
    assert_eq!(seen.imports[0].commits[0].commit.len(), 64);
}
