//! Asks the import tracker for what its page shows, with no network.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

use leopold::tracker::{self, List, Status};
use leopold::ui::Server;
use serde_json::{json, Value};

mod lab;

use lab::{commit, git, lab, Lab};

fn start(list: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = Server::on(listener, List::at(list)).unwrap();
    std::thread::spawn(move || server.run());
    port
}

/// Sends a request, and gives the code and the body of the answer.
fn send(port: u16, request: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body.to_owned())
}

fn post(port: u16, path: &str, body: &Value) -> (u16, String) {
    let body = body.to_string();
    send(
        port,
        &format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Leopold: 1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )
}

fn state(port: u16) -> Value {
    let (code, body) = send(
        port,
        &format!("GET /state HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
    );
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

/// The project of [`lab`] with a release 1.3.0 that holds a file in each source, and the commits of it.
fn filled(name: &str) -> (Lab, String, String) {
    let (lab, ..) = lab(name);
    let [code, docs] = ["code", "docs"].map(|n| lab.0.join(n));
    fs::create_dir(code.join("src")).unwrap();
    fs::write(code.join("src/Job.php"), "<?php\nclass Job {}\n").unwrap();
    fs::write(docs.join("jobs.md"), "# Jobs\n\nSee `Job`.\n").unwrap();
    let [released, current] = [(&code, 50), (&docs, 45)].map(|(folder, date)| {
        git(folder, date, &["add", "--all"]);
        commit(folder, date)
    });
    git(&code, 50, &["tag", "v1.3.0"]);
    (lab, released, current)
}

fn named(project: &Path) {
    git(project, 0, &["config", "user.name", "Chosen"]);
    git(project, 0, &["config", "user.email", "chosen@example.com"]);
}

#[test]
fn a_release_is_imported_and_listed() {
    let (lab, released, current) = filled("ui-import");
    let project = lab.0.join("project").canonicalize().unwrap();
    named(&project);
    let port = start(lab.0.join("list"));
    assert_eq!(state(port)["projects"], json!([]));

    let (code, body) = post(port, "/add", &json!({"place": project}));
    assert_eq!((code, body), (200, json!(project).to_string()));
    let which = json!({"project": project, "version": "1.3.0"});
    assert_eq!(post(port, "/import", &which), (200, "true".into()));
    assert_eq!(post(port, "/import", &which), (200, "false".into()));

    let state = state(port);
    let import = &state["projects"][0]["imports"][0];
    assert_eq!(import["version"], "1.3.0");
    assert_eq!(import["status"], "built");
    assert_eq!(import["released"], 1_700_000_050);
    assert_eq!(import["commits"][0]["commit"], released);
    assert_eq!(import["commits"][1]["commit"], current);
    assert_eq!(import["entries"].as_array().unwrap().len(), 1);

    let (code, why) = post(
        port,
        "/import",
        &json!({"project": project, "version": "9.9.9"}),
    );
    assert_eq!(code, 422);
    assert!(why.contains("no release tagged v9.9.9"), "{why}");
    assert_eq!(tracker::look(&project).imports.len(), 1);

    // What the tracker keeps is private, so git sees nothing new but the file a person wrote.
    assert_eq!(git(&project, 0, &["status", "--porcelain"]), "");
    assert_eq!(post(port, "/remove", &which).0, 200);
    assert!(project.join("1.3.0/nodes.jsonl").is_file());
    assert_eq!(post(port, "/import", &which).0, 422);
}

#[test]
fn a_failed_build_is_kept_until_it_works() {
    let (lab, ..) = filled("ui-failed");
    let project = lab.0.join("project");
    // Git may find a name in the settings of the person who runs the tests.
    git(&project, 0, &["config", "user.name", ""]);
    git(&project, 0, &["config", "user.email", ""]);
    assert!(tracker::import(&project, "1.3.0", |_| ()).is_err());
    let import = &tracker::look(&project).imports[0];
    assert_eq!(import.status, Status::Failed);
    assert!(import
        .failed
        .as_ref()
        .unwrap()
        .contains("git config --global user.name"));
    assert!(!import.graph && import.entries.is_empty());

    named(&project);
    assert!(tracker::import(&project, "1.3.0", |_| ()).unwrap());
    assert_eq!(tracker::look(&project).imports[0].status, Status::Built);
}

#[test]
fn a_moved_source_is_shown_until_a_person_keeps_the_record() {
    let (lab, released, _) = filled("ui-moved");
    let project = lab.0.join("project");
    named(&project);
    tracker::import(&project, "1.3.0", |_| ()).unwrap();
    let code = lab.0.join("code");
    let moved = commit(&code, 51);
    git(&code, 51, &["tag", "-f", "v1.3.0"]);

    assert!(!tracker::import(&project, "1.3.0", |_| ()).unwrap());
    let import = &tracker::look(&project).imports[0];
    assert_eq!(import.status, Status::Moved);
    assert_eq!(import.commits[0].commit, released);
    assert_eq!(import.commits[0].now.as_deref(), Some(&*moved));

    tracker::keep(&project, "1.3.0").unwrap();
    tracker::import(&project, "1.3.0", |_| ()).unwrap();
    assert_eq!(tracker::look(&project).imports[0].status, Status::Built);
}

#[test]
fn a_folder_that_is_gone_says_so_and_the_rest_is_shown() {
    let (lab, ..) = lab("ui-gone");
    let list = List::at(lab.0.join("list"));
    let gone = lab.0.join("gone");
    fs::create_dir_all(&gone).unwrap();
    list.add(&gone).unwrap();
    list.add(&lab.0.join("project")).unwrap();
    fs::remove_dir(&gone).unwrap();
    let state = state(start(lab.0.join("list")));
    assert!(state["projects"][0]["error"]
        .as_str()
        .unwrap()
        .contains("missing"));
    assert_eq!(state["projects"][1]["error"], Value::Null);
}

#[test]
fn another_site_can_read_and_change_nothing() {
    let (lab, ..) = lab("ui-other");
    let port = start(lab.0.join("list"));
    let (code, _) = send(
        port,
        "GET /state HTTP/1.1\r\nHost: leopold.example:80\r\n\r\n",
    );
    assert_eq!(code, 403);
    let body = json!({"place": lab.0.join("project")}).to_string();
    let (code, _) = send(
        port,
        &format!(
            "POST /add HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );
    assert_eq!(code, 404);
    assert_eq!(state(port)["projects"], json!([]));
}
