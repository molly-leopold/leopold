//! The import tracker: a page that only this machine can open.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::project;
use crate::tracker::{self, List, Project};

const PORT: u16 = 5367;
/// The most bytes a request's head or body may hold.
const LIMIT: u64 = 16 * 1024;
const POLICY: &str = "default-src 'none'; img-src data:; script-src 'self'; style-src 'self'; font-src 'self'; \
                      connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub struct Server {
    listener: TcpListener,
    shared: Arc<Shared>,
}

struct Shared {
    port: u16,
    list: Mutex<List>,
    /// Held while a project is changed, so that two imports never run at once.
    work: Mutex<()>,
    running: Mutex<Vec<Running>>,
}

#[derive(Clone, PartialEq, Serialize)]
struct Running {
    project: String,
    version: String,
}

#[derive(Serialize)]
struct State {
    home: Option<PathBuf>,
    /// Where a project that is given as a web address is copied to.
    here: Option<PathBuf>,
    projects: Vec<Project>,
    running: Vec<Running>,
}

#[derive(Deserialize)]
struct Place {
    place: String,
}

#[derive(Deserialize)]
struct Which {
    project: String,
    #[serde(default)]
    version: String,
}

struct Request {
    method: String,
    path: String,
    host: String,
    /// True when the page itself sent this. Another site cannot add the header without asking first,
    /// and is never told yes.
    ours: bool,
    body: Vec<u8>,
}

struct Answer {
    code: &'static str,
    kind: &'static str,
    body: Vec<u8>,
}

impl Server {
    /// Takes the usual port, or any free one when that is in use.
    ///
    /// # Errors
    /// When no port can be used.
    pub fn open(list: List) -> Result<Self, String> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, PORT))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
            .map_err(|e| format!("The page cannot be served: {e}"))
            .and_then(|listener| Self::on(listener, list))
    }

    /// # Errors
    /// When the listener has no address.
    pub fn on(listener: TcpListener, list: List) -> Result<Self, String> {
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        Ok(Self {
            listener,
            shared: Arc::new(Shared {
                port,
                list: Mutex::new(list),
                work: Mutex::new(()),
                running: Mutex::new(Vec::new()),
            }),
        })
    }

    #[must_use]
    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}/", self.shared.port)
    }

    /// Answers until the program is stopped.
    pub fn run(self) {
        for stream in self.listener.incoming().flatten() {
            let shared = Arc::clone(&self.shared);
            std::thread::spawn(move || {
                // A browser that goes away is not a fault.
                let _ = serve(&shared, stream);
            });
        }
    }
}

/// What a lock guards here is whole after every step, so a thread that stopped halfway left it usable.
fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

fn serve(shared: &Shared, mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let answer = match read(&stream)? {
        Some(request) => respond(shared, &request),
        None => text("400 Bad Request", "This request cannot be read."),
    };
    write!(
        stream,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nContent-Security-Policy: {POLICY}\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        answer.code,
        answer.kind,
        answer.body.len()
    )?;
    stream.write_all(&answer.body)
}

fn read(stream: &TcpStream) -> std::io::Result<Option<Request>> {
    let mut reader = BufReader::new(stream);
    let mut head = (&mut reader).take(LIMIT);
    let mut line = String::new();
    head.read_line(&mut line)?;
    let mut words = line.split_whitespace();
    let (Some(method), Some(path)) = (words.next(), words.next()) else {
        return Ok(None);
    };
    let mut request = Request {
        method: method.to_owned(),
        path: path.to_owned(),
        host: String::new(),
        ours: false,
        body: Vec::new(),
    };
    let mut length = 0;
    loop {
        let mut line = String::new();
        if head.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Ok(None);
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "host" => value.clone_into(&mut request.host),
            "x-leopold" => request.ours = true,
            "content-length" => match value.parse() {
                Ok(n) if n <= LIMIT => length = n,
                _ => return Ok(None),
            },
            _ => {}
        }
    }
    reader.take(length).read_to_end(&mut request.body)?;
    Ok((request.body.len() as u64 == length).then_some(request))
}

fn text(code: &'static str, body: &str) -> Answer {
    Answer {
        code,
        kind: "text/plain; charset=utf-8",
        body: body.as_bytes().to_vec(),
    }
}

fn respond(shared: &Shared, request: &Request) -> Answer {
    // A site whose name was pointed at this machine sends its own name here.
    let names = ["127.0.0.1", "localhost"].map(|n| format!("{n}:{}", shared.port));
    if !names.contains(&request.host) {
        return text("403 Forbidden", "Leopold answers only to this machine.");
    }
    let file = |kind, body: &[u8]| Answer {
        code: "200 OK",
        kind,
        body: body.to_vec(),
    };
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") => file("text/html; charset=utf-8", include_bytes!("ui/page.html")),
        ("GET", "/page.css") => file("text/css; charset=utf-8", include_bytes!("ui/page.css")),
        ("GET", "/page.js") => file(
            "text/javascript; charset=utf-8",
            include_bytes!("ui/page.js"),
        ),
        ("GET", "/hanken-grotesk.woff2") => {
            file("font/woff2", include_bytes!("ui/hanken-grotesk.woff2"))
        }
        ("GET", "/ibm-plex-mono.woff2") => {
            file("font/woff2", include_bytes!("ui/ibm-plex-mono.woff2"))
        }
        ("GET", "/state") => json(state(shared)),
        ("POST", path) if request.ours => match path {
            "/import" => json(import(shared, &request.body)),
            "/keep" => json(keep(shared, &request.body)),
            "/add" => json(add(shared, &request.body)),
            "/remove" => json(remove(shared, &request.body)),
            _ => text("404 Not Found", "There is no such page."),
        },
        _ => text("404 Not Found", "There is no such page."),
    }
}

fn json<T: Serialize>(result: Result<T, String>) -> Answer {
    match result.and_then(|value| serde_json::to_vec(&value).map_err(|e| e.to_string())) {
        Ok(body) => Answer {
            code: "200 OK",
            kind: "application/json",
            body,
        },
        Err(why) => text("422 Unprocessable Content", &why),
    }
}

fn parse<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|_| "This request cannot be read.".to_owned())
}

fn state(shared: &Shared) -> Result<State, String> {
    let paths = lock(&shared.list).projects()?;
    Ok(State {
        home: tracker::home(),
        here: std::env::current_dir().ok(),
        projects: paths.iter().map(|p| tracker::look(p)).collect(),
        running: lock(&shared.running).clone(),
    })
}

/// A project that is on the list. The page can change no other folder.
fn listed(shared: &Shared, project: &str) -> Result<PathBuf, String> {
    lock(&shared.list)
        .projects()?
        .into_iter()
        .find(|p| p == Path::new(project))
        .ok_or_else(|| "This project is not on the list.".to_owned())
}

/// Gives true when the graph changed.
fn import(shared: &Shared, body: &[u8]) -> Result<bool, String> {
    let which: Which = parse(body)?;
    let project = listed(shared, &which.project)?;
    let this = Running {
        project: which.project,
        version: which.version,
    };
    {
        let mut running = lock(&shared.running);
        if running.contains(&this) {
            return Err(format!("{} is being imported already.", this.version));
        }
        running.push(this.clone());
    }
    let result = {
        let _work = lock(&shared.work);
        tracker::import(&project, &this.version, |_| ())
    };
    lock(&shared.running).retain(|r| *r != this);
    result
}

fn keep(shared: &Shared, body: &[u8]) -> Result<(), String> {
    let which: Which = parse(body)?;
    let project = listed(shared, &which.project)?;
    let _work = lock(&shared.work);
    tracker::keep(&project, &which.version)
}

/// Gives the full path of the project.
fn add(shared: &Shared, body: &[u8]) -> Result<PathBuf, String> {
    let Place { place } = parse(body)?;
    let place = place.trim();
    let folder = match (place.strip_prefix("~/"), tracker::home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(place),
    };
    if !place.contains("://") && !folder.is_absolute() {
        return Err(
            "Enter the full path of a folder, or an address that starts with https://.".to_owned(),
        );
    }
    let opened = project::open(&folder.to_string_lossy())?;
    lock(&shared.list).add(&opened)
}

fn remove(shared: &Shared, body: &[u8]) -> Result<(), String> {
    let which: Which = parse(body)?;
    lock(&shared.list).remove(Path::new(&which.project))
}
