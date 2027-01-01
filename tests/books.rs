//! Builds graphs from PDF and EPUB books made here, with no network.

use std::fs;
use std::path::{Path, PathBuf};

use leopold::graph::{self, Content, File, FILES};
use leopold::model::Change;
use leopold::project;
use leopold::tracker::{self, Status};
use serde_json::{json, Value};

mod lab;

use lab::{archive, epub, git, pdf, Lab, PICTURE};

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
        ("other", b"BOOKMOBI", "not a PDF, an EPUB"),
        ("damaged", b"PK\x03\x04", "damaged EPUB"),
        ("archive", &archive(&[("a.txt", "a")]), "not an EPUB"),
        (
            "locked",
            &locked("http://www.w3.org/2001/04/xmlenc#aes128-cbc"),
            "locked against copying",
        ),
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

/// A book whose container says that parts of it are locked in this way.
fn locked(how: &str) -> Vec<u8> {
    let lock = format!(
        "<encryption><enc:EncryptedData xmlns:enc=\"x\"><enc:EncryptionMethod Algorithm=\"{how}\"/></enc:EncryptedData></encryption>"
    );
    archive(&[
        ("META-INF/encryption.xml", &lock),
        (
            "META-INF/container.xml",
            "<container><rootfile full-path=\"a.opf\"/></container>",
        ),
        (
            "a.opf",
            "<package><item id=\"a\" href=\"a.xhtml\"/><itemref idref=\"a\"/></package>",
        ),
        ("a.xhtml", "<p>Words</p>"),
    ])
}

const LONG: &str = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen";

#[test]
fn an_epub_becomes_chapters_sections_links_and_names() {
    let code =
        "<?php\nnamespace App\\Queue;\nclass Worker { function process() {} }\nclass Queue {}\n";
    let first = format!(
        "<h1 id=\"a\">1. Queues</h1><p>The Queue is App\\Queue\\<b>Worker</b>. See <a href=\"b%20c.xhtml#late\">later</a>, \
         <a href=\"b%20c.xhtml\">all</a>, <a href=\"#a\">above</a> and <a href=\"https://example.com\">this</a>.</p>\
         <h2>Retry &amp; wait</h2><pre>use App\\Queue\\Worker;\nWorker::process();</pre><p>{LONG}</p>"
    );
    let second = format!(
        "<p>{}</p><h2 id=\"late\">Late</h2><p>Use <code>Queue</code>.</p>",
        LONG.replace(' ', "\n  ")
    );
    let bytes = epub(&[
        ("a.xhtml", &first),
        ("b c.xhtml", &second),
        ("cover.xhtml", "<img src=\"cover.png\" alt=\"Cover\"/>"),
    ]);
    let files = [
        file(
            "code",
            "Queue.php",
            Content::Bytes(code.as_bytes().to_vec()),
        ),
        file("code", "docs/manual.epub", Content::Bytes(bytes)),
    ];
    let rows = graph::build(&files).unwrap();
    assert!(!rows.iter().any(|t| t.contains("Hidden")
        || t.contains("nine") && !t.contains("\"token\":\"nine\",\"count\":1}")));
    let [nodes, edges, gaps, chunks, _] = rows.map(|t| parse(&t));
    let [a, b, cover] =
        ["a.xhtml", "b c.xhtml", "cover.xhtml"].map(|n| format!("docs/manual.epub/OEBPS/text/{n}"));
    let body = "<?xml version=\"1.0\"?>\n<html><head><title>Hidden</title></head><body>";
    let whole = format!("{body}{first}</body></html>");
    let words = |at: &Value| {
        let at = [0, 1].map(|i| usize::try_from(at[i].as_u64().unwrap()).unwrap());
        &whole[at[0]..at[1]]
    };
    let node = |id: &str| nodes.iter().find(|n| n["id"] == id).expect(id);
    assert_eq!(node("docs/manual.epub")["kind"], "file");
    assert_eq!(node(&a)["kind"], "page");
    assert_eq!(node(&a)["at"], json!([0, whole.len()]));
    let retry = format!("{a}#retry--wait");
    assert!(words(&node(&retry)["at"]).starts_with("Retry &amp; wait</h2>"));
    let edge = |from: &str, kind: &str, to: &str| {
        edges
            .iter()
            .find(|e| e["from"] == from && e["kind"] == kind && e["to"] == to)
    };
    let queues = format!("{a}#1-queues");
    let late = format!("{b}#late");
    for (from, kind, to, text) in [
        (&a, "contains", &queues, None),
        (&queues, "contains", &retry, None),
        (&queues, "links_to", &late, Some("later")),
        (&queues, "links_to", &b, Some("all")),
        (&queues, "links_to", &queues, Some("above")),
        (
            &queues,
            "names",
            &"App\\Queue\\Worker".to_owned(),
            Some("App\\Queue\\<b>Worker"),
        ),
        (
            &retry,
            "names",
            &"App\\Queue\\Worker::process".to_owned(),
            Some("Worker::process"),
        ),
    ] {
        let found = edge(from, kind, to).unwrap_or_else(|| panic!("{from} {kind} {to}"));
        if let Some(text) = text {
            assert_eq!(words(&found["at"]), text);
        }
    }
    assert!(edge(&late, "may_name", "App\\Queue\\Queue").is_some());
    assert!(edge(&queues, "may_name", "App\\Queue\\Queue").is_none());
    assert_eq!(edges.iter().filter(|e| e["kind"] == "links_to").count(), 3);
    assert_eq!(edges.iter().filter(|e| e["kind"] == "repeats").count(), 2);
    assert!(chunks.iter().any(|c| c["of"] == *retry));
    assert_eq!(gaps, [json!({"file": cover, "reason": "no readable text"})]);
}

#[test]
fn a_zip_of_web_pages_becomes_pages_sections_and_links() {
    let index = "<!DOCTYPE html><html><head><title>Hidden</title>\
        <script>if (a < b && c > d) { document.write('<h1>Nope</h1>'); }</script>\
        <style>p > a { color: red }</style></head><body>\
        <h1>SQLite Documentation</h1><p>Read <a href=\"lang_select.html#where\">WHERE</a> first.<br>\
        <p>Then the rest.</body></html>";
    let select = format!(
        "<html><body><h1>SELECT</h1><p>{LONG}<h2 id=\"where\">The WHERE clause</h2>\
         <p>Filters rows &nbsp;one by one.</body></html>"
    );
    let bytes = archive(&[
        ("sqlite-doc/lang_select.html", &select),
        ("sqlite-doc/images/logo.png", "png"),
        ("sqlite-doc/index.html", index),
    ]);
    let files = [file("sqlite", "docs.zip", Content::Book(bytes))];
    let rows = graph::build(&files).unwrap();
    assert!(!rows
        .iter()
        .any(|t| t.contains("Hidden") || t.contains("Nope")));
    let [nodes, edges, gaps, _, _] = rows.map(|t| parse(&t));
    let [first, second] =
        ["index.html", "lang_select.html"].map(|n| format!("docs.zip/sqlite-doc/{n}"));
    let pages: Vec<_> = nodes.iter().filter(|n| n["kind"] == "page").collect();
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert_eq!(pages[0]["id"], *first);
    assert_eq!(pages[1]["id"], *second);
    let heading = format!("{first}#sqlite-documentation");
    let clause = format!("{second}#the-where-clause");
    assert!(nodes.iter().any(|n| n["id"] == *clause));
    assert!(edges
        .iter()
        .any(|e| e["from"] == *heading && e["kind"] == "links_to" && e["to"] == *clause));
    assert_eq!(gaps, Vec::<Value>::new());
}

#[test]
fn a_private_epub_is_recorded_and_built() {
    let (_lab, project, _) = shelf(
        "epub",
        &epub(&[("a.xhtml", "<h1>One</h1><p>The queue is slow.</p>")]),
    );
    project::record(&project, "1.0").unwrap();
    assert!(project::build(&project, "1.0").unwrap());
    assert!(read(&project, "nodes.jsonl").contains(&format!("{ISBN}/OEBPS/text/a.xhtml#one")));
    for name in FILES {
        assert!(
            !read(&project, name).contains("queue is slow"),
            "{name} holds a passage"
        );
    }
    assert!(!project::build(&project, "1.0").unwrap(), "nothing changed");
}

#[test]
fn an_epub_of_pictures_has_one_gap_and_scrambled_fonts_do_not_lock_it() {
    let picture = "<svg><image href=\"1.png\"/></svg>";
    let files = [file(
        "code",
        "a.epub",
        Content::Book(epub(&[("1.xhtml", picture), ("2.xhtml", picture)])),
    )];
    let gaps = parse(&graph::build(&files).unwrap()[2]);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0]["reason"], "no readable text");
    assert!(graph::check_book(&locked("http://www.idpf.org/2008/embedding")).is_ok());
}

#[test]
#[ignore = "uses the network"]
fn pro_git_is_read_as_an_epub_too() {
    let (_lab, project, _) = shelf("progit-epub", b"");
    fs::write(
        project.join("sources.toml"),
        "[[source]]\nfile = \"https://github.com/progit/progit2/releases/download/{version}/progit.epub\"\n",
    )
    .unwrap();
    project::record(&project, "2.1.450").unwrap();
    project::build(&project, "2.1.450").unwrap();
    let nodes = parse(&fs::read_to_string(project.join("2.1.450/nodes.jsonl")).unwrap());
    let count = |kind: &str| nodes.iter().filter(|n| n["kind"] == kind).count();
    assert_eq!((count("page"), count("section")), (21, 566));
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
