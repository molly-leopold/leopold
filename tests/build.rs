//! Builds graphs from real git repositories on this machine, with no network.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use leopold::graph::{self, Content, File, FILES};
use leopold::project;
use serde_json::Value;

mod lab;

use lab::{git, lab, Lab};

const WORKER: &str =
    "<?php\n\nnamespace App\\Queue;\n\nuse App\\Contracts\\Runs;\n\nclass Worker implements \
                      Runs\n{\n    /** Process a job. */\n    public function process() {}\n}\n";
const FACADE: &str =
    "<?php\n\nnamespace App\\Facades;\n\n/**\n * @method static void process()\n *\n * @see \
                      \\App\\Queue\\Worker\n */\nclass Worker {}\n";
const HELPERS: &str =
    "<?php\n\nif (! function_exists('collect')) {\n    /** Make a list. */\n    function \
                       collect() {}\n}\n\nfunction process() {}\n";
const QUEUES: &str = "# Queues\n\nSee [retries](#retry) and [the cache](/docs/{{version}}/cache#stores).\n\n\
                      <a name=\"retry\"></a>\n## Retrying\n\nThe `App\\Queue\\Worker` class and `Worker::process`.\n\n\
                      ```php\nuse App\\Queue\\Worker;\n\nWorker::process();\ncollect([1]);\n```\n\nOr call `process()`.\n";
const SAME: &str = "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen.";

/// The project of [`lab`] with real files in its code and docs.
fn filled(name: &str) -> (Lab, PathBuf) {
    let (lab, ..) = lab(name);
    let (code, docs, project) = (
        lab.0.join("code"),
        lab.0.join("docs"),
        lab.0.join("project"),
    );
    let write = |file: PathBuf, text: &str| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write(code.join("src/Queue/Worker.php"), WORKER);
    write(code.join("src/Facades/Worker.php"), FACADE);
    write(
        code.join("src/broken.php"),
        "<?php\nclass Broken { public function a() { $x = ; } }\n",
    );
    write(code.join("src/helpers.php"), HELPERS);
    write(code.join("src/logo.png"), "\0png");
    write(code.join("outside.php"), "<?php class Outside {}\n");
    write(docs.join("queues.md"), QUEUES);
    write(
        docs.join("cache.md"),
        &format!("# Cache\n\n{SAME}\n\n## Stores\n\n{SAME}\n"),
    );
    for (folder, date) in [(&code, 50), (&docs, 45)] {
        git(folder, date, &["add", "--all"]);
        git(folder, date, &["commit", "-q", "-m", "files"]);
    }
    git(&code, 50, &["tag", "v1.3.0"]);
    git(&project, 0, &["config", "user.name", "Chosen"]);
    git(&project, 0, &["config", "user.email", "chosen@example.com"]);
    (lab, project)
}

fn rows(folder: &Path, file: &str) -> Vec<Value> {
    let text = fs::read_to_string(folder.join(file)).unwrap();
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn built(project: &Path) -> PathBuf {
    project::record(project, "1.3.0").unwrap();
    assert!(project::build(project, "1.3.0").unwrap());
    project.join("1.3.0")
}

fn has(edges: &[Value], from: &str, kind: &str, to: &str) -> bool {
    edges
        .iter()
        .any(|e| e["from"] == from && e["kind"] == kind && e["to"] == to)
}

#[test]
fn code_and_docs_become_one_graph() {
    let (_lab, project) = filled("graph");
    let folder = built(&project);
    let edges = rows(&folder, "edges.jsonl");
    for (from, kind, to) in [
        ("Queue/Worker.php", "contains", "App\\Queue\\Worker"),
        ("Queue/Worker.php", "imports", "App\\Contracts\\Runs"),
        ("App\\Queue\\Worker", "implements", "App\\Contracts\\Runs"),
        (
            "App\\Queue\\Worker",
            "contains",
            "App\\Queue\\Worker::process",
        ),
        (
            "App\\Facades\\Worker",
            "contains",
            "App\\Facades\\Worker::process",
        ),
        ("App\\Facades\\Worker", "names", "App\\Queue\\Worker"),
        ("helpers.php", "contains", "collect"),
        ("queues.md#retry", "names", "collect"),
        ("queues.md#retry", "may_name", "process"),
        ("queues.md", "contains", "queues.md#queues"),
        ("queues.md#queues", "contains", "queues.md#retry"),
        ("queues.md#queues", "links_to", "queues.md#retry"),
        ("queues.md#queues", "links_to", "cache.md#stores"),
        ("queues.md#retry", "names", "App\\Queue\\Worker"),
        ("queues.md#retry", "may_name", "App\\Queue\\Worker::process"),
        (
            "queues.md#retry",
            "may_name",
            "App\\Facades\\Worker::process",
        ),
        // The block imports one of the two, so there it is a fact.
        ("queues.md#retry", "names", "App\\Queue\\Worker::process"),
    ] {
        assert!(has(&edges, from, kind, to), "{from} {kind} {to}");
    }
    assert!(!has(
        &edges,
        "queues.md#retry",
        "names",
        "App\\Facades\\Worker::process"
    ));
    let nodes = rows(&folder, "nodes.jsonl");
    assert!(!nodes.iter().any(|n| n["id"] == "Outside"));

    let gaps = rows(&folder, "gaps.jsonl");
    let reasons: HashSet<(&str, &str)> = gaps
        .iter()
        .map(|g| (g["file"].as_str().unwrap(), g["reason"].as_str().unwrap()))
        .collect();
    assert_eq!(
        reasons,
        [("broken.php", "syntax"), ("logo.png", "not text")].into()
    );
}

#[test]
fn a_repeated_passage_is_kept_once_and_left_out_of_chunks_and_counts() {
    let (_lab, project) = filled("repeat");
    let folder = built(&project);
    let nodes = rows(&folder, "nodes.jsonl");
    let repeat = nodes.iter().find(|n| n["kind"] == "repeat").unwrap();
    assert_eq!(repeat["text"], "One two three four five six seven eight");
    let id = repeat["id"].as_str().unwrap();
    let edges = rows(&folder, "edges.jsonl");
    assert!(has(&edges, "cache.md#cache", "repeats", id));
    assert!(has(&edges, "cache.md#stores", "repeats", id));
    let counts = rows(&folder, "tokens.jsonl");
    let eleven = counts.iter().find(|t| t["token"] == "eleven").unwrap();
    assert_eq!(eleven["count"], 1);
    let chunks = rows(&folder, "chunks.jsonl");
    let cache = chunks.iter().find(|c| c["of"] == "cache.md#cache").unwrap();
    assert_eq!(cache["tokens"], 2);
}

/// The rules of the state model that can be read from the rows alone.
fn check_rules(rows: &[Vec<Value>; 5]) {
    let [nodes, edges, gaps, chunks, _] = rows;
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let kinds: BTreeMap<String, String> = nodes
        .iter()
        .map(|n| (text(&n["id"]), text(&n["kind"])))
        .collect();
    assert_eq!(kinds.len(), nodes.len(), "every ID is unique");
    let mut parents: HashMap<String, String> = HashMap::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for edge in edges {
        assert!(kinds.contains_key(edge["from"].as_str().unwrap()));
        match edge["kind"].as_str().unwrap() {
            "contains" => {
                let before = parents.insert(text(&edge["to"]), text(&edge["from"]));
                assert!(before.is_none(), "one item contains another");
            }
            "repeats" => *places.entry(text(&edge["to"])).or_default() += 1,
            _ => {}
        }
    }
    for (id, kind) in &kinds {
        let top = matches!(kind.as_str(), "file" | "page" | "repeat");
        assert_eq!(parents.contains_key(id), !top, "{id}");
        if kind == "repeat" {
            assert!(places[id] > 1);
        }
    }
    for row in nodes.iter().chain(edges).chain(gaps).chain(chunks) {
        if let Some(at) = row.get("at") {
            assert!(at[0].as_u64() < at[1].as_u64(), "{row}");
        }
    }
    let mut ranges: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
    for chunk in chunks {
        assert!(chunk["tokens"].as_u64().unwrap() <= 512);
        let mut file = text(&chunk["of"]);
        while let Some(parent) = parents.get(&file) {
            file.clone_from(parent);
        }
        let at = &chunk["at"];
        ranges
            .entry(file)
            .or_default()
            .push((at[0].as_u64().unwrap(), at[1].as_u64().unwrap()));
    }
    for ranges in ranges.values_mut() {
        ranges.sort_unstable();
        assert!(
            ranges.windows(2).all(|w| w[0].1 <= w[1].0),
            "chunks never overlap"
        );
    }
}

#[test]
fn a_graph_keeps_the_rules_and_ignores_the_order_of_files() {
    let (_lab, project) = filled("rules");
    let folder = built(&project);
    check_rules(&FILES.map(|f| rows(&folder, f)));

    let file = |repo: &str, path: &str, text: &str| File {
        repo: format!("https://example.com/{repo}"),
        path: path.to_owned(),
        content: Content::Bytes(text.as_bytes().to_vec()),
    };
    let mut files = vec![
        file("code", "README.md", "# One\n\n# One\n"),
        file("docs", "README.md", "No heading.\n"),
        file(
            "code",
            "a.php",
            "<?php if (1) { class A { function x() {} } } else { class A {} }",
        ),
        file(
            "code",
            "b.php",
            "<?php class A { const x = 1; function x() {} }",
        ),
        file("code", "empty.php", ""),
        File {
            content: Content::Other("another repository"),
            ..file("code", "sub", "")
        },
    ];
    let texts = graph::build(&files).unwrap();
    files.reverse();
    assert_eq!(graph::build(&files).unwrap(), texts);
    let parsed = texts.map(|t| {
        t.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    });
    check_rules(&parsed);
    let ids: HashSet<&str> = parsed[0]
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    for id in [
        "example.com/code:README.md#one-1",
        "example.com/docs:README.md",
        "A~3::x~2",
    ] {
        assert!(ids.contains(id), "{id} {ids:?}");
    }
}

#[test]
fn a_link_finds_the_page_that_a_website_shows_there() {
    let file = |path: &str, text: &str| File {
        repo: "https://example.com/code".to_owned(),
        path: path.to_owned(),
        content: Content::Bytes(text.as_bytes().to_vec()),
    };
    let select = "packages/forms/docs/03-select.md";
    let links =
        "[a](../styling/icons#size) [b](../actions) [c](overview) [d](../twice) [e](../none)";
    let texts = graph::build(&[
        file(select, links),
        file("packages/forms/docs/01-overview.md", "Forms.\n"),
        file("packages/actions/docs/01-overview.md", "Actions.\n"),
        file("docs/08-styling/04-icons.md", "# Size\n"),
        file("docs/01-twice.md", "One.\n"),
        file("docs/02-twice.md", "Two.\n"),
    ])
    .unwrap();
    let edges: Vec<Value> = texts[1]
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    for to in [
        "docs/08-styling/04-icons.md#size",
        "packages/actions/docs/01-overview.md",
        "packages/forms/docs/01-overview.md",
        "packages/forms/twice",
        "packages/forms/none",
    ] {
        assert!(has(&edges, select, "links_to", to), "{to}");
    }
}

#[test]
fn several_folders_of_one_repository_are_read() {
    let (_lab, project) = filled("several");
    let sources = lab::SOURCES.replace("\"src\"", "[\"src/*\", \"outside.php\"]");
    fs::write(
        project.join("sources.toml"),
        sources.replace("\".\"", "\"cache.md\""),
    )
    .unwrap();
    let nodes = rows(&built(&project), "nodes.jsonl");
    let mut found: Vec<&str> = nodes
        .iter()
        .filter(|n| n["kind"] == "file" || n["kind"] == "page")
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    found.sort_unstable();
    assert_eq!(found.len(), 7, "{found:?}");
    assert!(found.contains(&"cache.md") && found.contains(&"outside.php"));
    assert!(found.contains(&"src/Queue/Worker.php") && !found.contains(&"queues.md"));
}

#[test]
fn a_build_saves_one_entry_and_leaves_other_files_alone() {
    let (_lab, project) = filled("history");
    fs::write(project.join("notes.txt"), "mine").unwrap();
    fs::write(project.join("staged.txt"), "mine").unwrap();
    git(&project, 0, &["add", "staged.txt"]);
    built(&project);
    let saved = git(&project, 0, &["show", "--name-only", "--format=%an|%s"]);
    let mut lines = saved.lines();
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        lines.next().unwrap(),
        format!("Chosen|1.3.0, built by Leopold {version}")
    );
    let names: Vec<&str> = lines.filter(|l| !l.is_empty()).collect();
    assert_eq!(names.len(), 8, "{names:?}");
    assert!(names.contains(&"sources.toml") && names.contains(&"releases.toml"));

    let tree = git(&project, 0, &["rev-parse", "HEAD:1.3.0"]);
    fs::remove_dir_all(project.join(".git/leopold")).unwrap();
    assert!(
        !project::build(&project, "1.3.0").unwrap(),
        "nothing changed"
    );
    fs::remove_dir_all(project.join("1.3.0")).unwrap();
    assert!(!project::build(&project, "1.3.0").unwrap(), "made again");
    assert_eq!(git(&project, 0, &["rev-parse", "HEAD:1.3.0"]), tree);
    assert_eq!(git(&project, 0, &["rev-list", "--count", "HEAD"]), "1");
}

#[test]
fn nothing_private_is_saved() {
    let (lab, project) = filled("secret");
    let folder = built(&project);
    let private = lab.0.to_str().unwrap();
    for file in FILES.into_iter().chain(["CREDITS.md"]) {
        assert!(!fs::read_to_string(folder.join(file))
            .unwrap()
            .contains(private));
    }
    assert!(!git(&project, 0, &["log", "--format=%B"]).contains(private));
}

#[test]
fn no_name_is_made_up_for_an_entry() {
    let (_lab, project) = filled("nameless");
    git(&project, 0, &["config", "user.email", ""]);
    git(&project, 0, &["config", "user.name", ""]);
    project::record(&project, "1.3.0").unwrap();
    let error = project::build(&project, "1.3.0").unwrap_err();
    assert!(error.contains("git config --global user.name"), "{error}");
    assert!(!project.join("1.3.0").exists());
}

#[test]
fn a_commit_that_cannot_be_obtained_is_named_and_changes_nothing() {
    let (_lab, project) = filled("lost");
    let folder = built(&project);
    let before = fs::read_to_string(folder.join("nodes.jsonl")).unwrap();
    let file = project.join("releases.toml");
    let text = fs::read_to_string(&file).unwrap();
    let start = text.find("commit = \"").unwrap() + 10;
    let lost = "1234567890123456789012345678901234567890";
    fs::write(&file, text.replace(&text[start..start + 40], lost)).unwrap();
    let error = project::build(&project, "1.3.0").unwrap_err();
    assert!(error.contains(lost), "{error}");
    assert_eq!(
        fs::read_to_string(folder.join("nodes.jsonl")).unwrap(),
        before
    );
}

#[test]
fn go_and_php_share_a_graph() {
    let file = |path: &str, text: &str| File {
        repo: "https://example.com/code".to_owned(),
        path: path.to_owned(),
        content: Content::Bytes(text.as_bytes().to_vec()),
    };
    let files = [
        file("go.mod", "module example.com/app\n"),
        file("queue/job.go", "package queue\n\nimport \"io\"\n\n// Job is what [Job.Run] runs.\ntype Job struct{ io.Reader }\n"),
        file("queue/run.go", "package queue\n\nfunc (j *Job) Run() {}\nfunc (j *Job) Run() {}\n"),
        file("queue/broken.go", "package queue\n\nfunc ( {\n"),
        file("Job.php", "<?php\nclass Job { function Run() {} }\n"),
        file("docs.md", "Call `Run`.\n\n```go\nimport \"example.com/app/queue\"\n\nqueue.Job{}.Run()\n```\n\n```php\nqueue.Job;\n```\n"),
    ];
    let parsed = graph::build(&files).unwrap().map(|t| {
        t.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect::<Vec<Value>>()
    });
    check_rules(&parsed);
    let job = "example.com/app/queue.Job";
    let run = "example.com/app/queue.Job.Run";
    for (from, kind, to) in [
        ("queue/job.go", "contains", job),
        ("queue/job.go", "imports", "io"),
        (job, "includes", "io.Reader"),
        (job, "names", run),
        ("queue/run.go", "contains", run),
        ("docs.md", "names", job),
        ("docs.md", "may_name", run),
        ("docs.md", "may_name", "Job::Run"),
        ("docs.md", "may_name", "Job"),
    ] {
        assert!(has(&parsed[1], from, kind, to), "{from} {kind} {to}");
    }
    assert!(!has(&parsed[1], "docs.md", "may_name", job));
    assert_eq!(parsed[2][0]["file"], "queue/broken.go");
}

#[test]
fn restructured_text_names_the_code_of_python() {
    let file = |path: &str, text: &str| File {
        repo: "https://example.com/code".to_owned(),
        path: path.to_owned(),
        content: Content::Bytes(text.as_bytes().to_vec()),
    };
    let files = [
        file("src/app/__init__.py", "from .main import App as App\n"),
        file("src/app/extra/__init__.py", ""),
        file("src/app/base.py", "class Base:\n    def run(self): pass\n"),
        file("src/app/main.py", "from .base import Base\n\nclass App(Base):\n    def stop(self): pass\n"),
        file("docs/conf.py", "source_suffix = {\".txt\": \"restructuredtext\"}\n"),
        file("docs/index.txt", "Home\n====\n\nSee :doc:`/more/api`, :ref:`stop` and :mod:`app.extra`.\n\n>>> from app import App\n>>> App().stop()\n"),
        file("docs/more/api.rst", "API\n===\n\n.. module:: app\n\n.. _stop:\n\nHow to stop\n-----------\n\n.. class:: App\n\n   Call :meth:`run` or :meth:`~app.App.stop`, not :class:`other.App`.\n\nThen :meth:`.App.stop`.\n"),
        file("notes.txt", "Home\n====\n"),
    ];
    let parsed = graph::build(&files).unwrap().map(|t| {
        t.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect::<Vec<Value>>()
    });
    check_rules(&parsed);
    let (home, stop) = ("docs/index.txt#home", "docs/more/api.rst#how-to-stop");
    for (from, kind, to) in [
        (home, "links_to", "docs/more/api.rst"),
        (home, "links_to", stop),
        (home, "names", "src/app/extra/__init__.py"),
        (home, "names", "app.main.App"),
        ("docs/more/api.rst#api", "names", "src/app/__init__.py"),
        (stop, "names", "app.main.App"),
        (stop, "names", "app.main.App.stop"),
        (stop, "names", "app.base.Base.run"),
    ] {
        assert!(has(&parsed[1], from, kind, to), "{from} {kind} {to}");
    }
    assert!(!parsed[0].iter().any(|n| n["id"] == "notes.txt#home"));
    assert!(parsed[2].is_empty());
}
