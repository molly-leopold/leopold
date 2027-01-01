//! Builds graphs from web pages made here, in an archive or as the copy of a site, with no network.

use std::fs;
use std::path::PathBuf;

use flate2::{write::GzEncoder, Compression};
use leopold::graph::{self, Content, File};
use leopold::model::Change;
use leopold::site::{self, Answer, Found, Robots};
use leopold::{project, web};
use serde_json::Value;

mod lab;

use lab::{archive, git, Lab};

const MANUAL: &str = "https://leopold.invalid/manual.tar.gz";
const SITE: &str = "https://leopold.invalid/docs/{major}/";

fn tar(files: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (path, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        archive
            .append_data(&mut header, path, text.as_bytes())
            .unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

/// Pages as the PHP manual writes them.
fn manual() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "html/class.exception.html",
            "<html><head><title>No</title></head><body><div class=navheader><a href=x.html>Menu</a></div>\
             <div id=\"class.exception\" class=\"reference\"><h1 class=\"title\">Exception</h1>\
             <div class=\"section\" id=\"exception.synopsis\"><h2>Class synopsis</h2><div class=\"classsynopsis\">\
             <div class=\"classsynopsisinfo\"><span>class</span> <strong><strong>Exception</strong></strong> \
             <span>implements</span> <a href=\"class.throwable.html\">Throwable</a> {</div>\
             <div class=\"methodsynopsis\"><span class=\"methodname\"><a href=\"exception.getmessage.html\">getMessage</a>\
             </span>()</div></div></div></div></body></html>",
        ),
        (
            "html/exception.getmessage.html",
            "<div id=\"exception.getmessage\"><div><h1 class=\"refname\">Exception::getMessage</h1></div>\
             <p>Gets it. <code class=\"parameter\">run</code></p></div>",
        ),
        (
            "html/function.strlen.html",
            "<div id=\"function.strlen\"><div><h1 class=\"refname\">strlen</h1><h1 class=\"refname\">str_size</h1></div>\
             <div id=\"examples\"><h3>Examples</h3><div class=\"phpcode\"><pre><code>&lt;?php strlen($a); run();\
             </code></pre></div><div class=\"cdata\"><pre>run()</pre></div>\
             <p>See <a href=\"exception.getmessage.html#here\">this</a>.</p></div></div>",
        ),
        (
            "html/reserved.variables.get.html",
            "<div id=\"reserved.variables.get\"><h1 class=\"refname\">Superglobals</h1></div>",
        ),
        ("html/style.css", "body {}"),
    ]
}

fn parse(text: &str) -> Vec<Value> {
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn has(edges: &[Value], from: &str, kind: &str, to: &str) -> bool {
    edges
        .iter()
        .any(|e| e["from"] == from && e["kind"] == kind && e["to"] == to)
}

fn shelf(name: &str, sources: &str, address: &str, bytes: &[u8]) -> (Lab, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("leopold-site-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    let file = root.join("my private copy");
    fs::write(&file, bytes).unwrap();
    git(&project, 0, &["init", "-q"]);
    let key = format!("url.{}.insteadOf", file.display());
    for (key, value) in [
        (key.as_str(), address),
        ("user.name", "Chosen"),
        ("user.email", "chosen@example.com"),
    ] {
        git(&project, 0, &["config", "--local", key, value]);
    }
    fs::write(project.join("sources.toml"), sources).unwrap();
    (Lab(root), project, file)
}

#[test]
fn the_php_manual_says_what_php_has() {
    let code = "<?php\nnamespace App;\nclass Failure extends \\Exception { function run() {} }\n";
    let files = [
        File {
            repo: "https://example.com/code".into(),
            path: "Failure.php".into(),
            content: Content::Bytes(code.into()),
        },
        File {
            repo: MANUAL.into(),
            path: "manual.tar.gz".into(),
            content: Content::Book(tar(&manual())),
        },
    ];
    let [nodes, edges, gaps, ..] = graph::build(&files).unwrap().map(|t| parse(&t));
    assert_eq!(gaps, Vec::<Value>::new());
    let kind = |id: &str| nodes.iter().find(|n| n["id"] == id).map(|n| &n["kind"]);
    for (id, wanted) in [
        ("Exception", "class"),
        ("Exception::getMessage", "method"),
        ("strlen", "function"),
        ("str_size", "function"),
        ("manual.tar.gz/html/function.strlen.html", "page"),
        (
            "manual.tar.gz/html/function.strlen.html#function.strlen",
            "section",
        ),
        (
            "manual.tar.gz/html/class.exception.html#exception.synopsis",
            "section",
        ),
    ] {
        assert_eq!(kind(id).expect(id), wanted, "{id}");
    }
    assert_eq!(kind("Superglobals"), None);
    for (from, kind, to) in [
        ("App\\Failure", "extends", "Exception"),
        ("Exception", "implements", "Throwable"),
        ("Exception", "contains", "Exception::getMessage"),
        (
            "manual.tar.gz/html/function.strlen.html",
            "contains",
            "strlen",
        ),
        (
            "manual.tar.gz/html/function.strlen.html#examples",
            "names",
            "strlen",
        ),
        (
            "manual.tar.gz/html/function.strlen.html#examples",
            "links_to",
            "manual.tar.gz/html/exception.getmessage.html#here",
        ),
    ] {
        assert!(has(&edges, from, kind, to), "{from} {kind} {to}");
    }
    assert!(
        !edges
            .iter()
            .any(|e| e["to"].as_str().unwrap().ends_with("x.html")),
        "a menu is no documentation"
    );
    assert!(
        !edges.iter().any(|e| e["kind"] == "may_name"),
        "parameters and output are no names"
    );
}

#[test]
fn a_zip_of_pages_is_read_and_an_archive_without_pages_is_refused() {
    assert!(graph::check_book(&archive(&manual())).is_ok());
    for bytes in [tar(&[("a.css", "x")]), archive(&[("a.css", "x")])] {
        let why = graph::check_book(&bytes).unwrap_err();
        assert!(why.contains("no web pages"), "{why}");
    }
    assert!(graph::check_book(&[0x1f, 0x8b, 1, 2]).is_err());
}

#[test]
fn only_the_documentation_on_a_page_counts() {
    let text = |page: &str| web::page(page).text;
    let menu = "<nav>Menu</nav><header>Top</header>";
    assert_eq!(
        text(&format!("<title>T</title>{menu}<p>One<br>two")),
        "One\ntwo"
    );
    assert_eq!(
        text(&format!(
            "{menu}<main><header>Kept</header>A<nav>x</nav></main>Out"
        )),
        "Kept\n\nA"
    );
    assert_eq!(
        text("<div>Out</div><article>In &lt; &amp &#x41;</article>"),
        "In < &amp A"
    );
    assert_eq!(
        text("<p>a<script>if (a<b) '</p>'</script>b<!-- c --><button>Copy</button>"),
        "ab"
    );
    let manual = "<div>Menu</div><div id=\"layout-content\">In</div><div>Search</div>";
    assert_eq!(text(manual), "In");
    let page = web::page(
        "<main id=main><h1>Top</h1><h2><a id=old></a>Two <a href=#two>#</a></h2>\
         <section id=three><h2>Three<a class=headerlink href=#three>¶</a></h2></section></main>",
    );
    let names: Vec<&str> = page.page.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["top", "two", "three"]);
    assert_eq!(page.page.links, []);
}

#[test]
fn a_site_is_recorded_and_built_from_its_copy() {
    let address = SITE.replace("{major}", "1");
    let copy = site::copy(&address, &Robots::default(), |page| {
        let found = match page.rsplit('/').next().unwrap() {
            "" => Found::Html("<main><h1>Start</h1><a href=\"two%20a#more\">two</a> <a href=three.md>3</a></main>".into()),
            "two%20a" => Found::Html("<main><h1>Two</h1><h2 id=more>More</h2>words</main>".into()),
            "three.md" => Found::Markdown("# Three\n\n[start](./#start)\n".into()),
            _ => return Ok(Answer::Nothing),
        };
        Ok(Answer::Found(found))
    })
    .unwrap();
    let source = format!("[[source]]\nsite = \"{SITE}\"\n");
    let (_lab, project, file) = shelf("copy", &source, &address, &copy);
    project::record(&project, "1.0").unwrap();
    assert!(project::build(&project, "1.0").unwrap());
    let releases = fs::read_to_string(project.join("releases.toml")).unwrap();
    assert!(
        releases.contains(&format!("site = \"{SITE}\"")),
        "{releases}"
    );
    let edges = parse(&fs::read_to_string(project.join("1.0/edges.jsonl")).unwrap());
    for (from, to) in [
        ("#start", "two%20a#more"),
        ("#start", "three.md"),
        ("three.md#three", "#start"),
    ] {
        let [from, to] = [from, to].map(|end| format!("{address}{end}"));
        assert!(
            has(&edges, &from, "links_to", &to),
            "{from} {to}: {edges:#?}"
        );
    }
    assert!(!project::build(&project, "1.0").unwrap(), "nothing changed");

    // The site is another one now.
    let text = String::from_utf8(copy).unwrap().replace("words", "other");
    fs::write(&file, text).unwrap();
    let found = project::record(&project, "1.0").unwrap();
    assert!(matches!(found[0].change, Change::Differs(_)));
    let why = project::build(&project, "1.0").unwrap_err();
    assert!(why.contains("is not the site recorded"), "{why}");
}

#[test]
#[ignore = "uses the network"]
fn a_part_of_the_node_manual_is_read_from_its_site() {
    let source = "[[source]]\nsite = \"https://nodejs.org/api/\"\n";
    let (_lab, project, _) = shelf("node", source, MANUAL, b"");
    project::record(&project, "1.0").unwrap();
    project::build(&project, "1.0").unwrap();
    let nodes = fs::read_to_string(project.join("1.0/nodes.jsonl")).unwrap();
    assert!(nodes.contains("\"https://nodejs.org/api/path.html#pathbasenamepath-suffix\""));
    // What was recorded is not asked for again.
    let again = project::record(&project, "1.0").unwrap();
    assert_eq!(again[0].change, Change::Same);
}
