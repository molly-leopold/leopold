//! Gets the pages of a documentation website with the `curl` program, one at a time.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::site::{self, Answer, Found, Robots};

/// The name that a site sees in its records.
const AGENT: &str = "documentation-reader/1.0";
/// How long to wait between two pages when the site does not say.
const PAUSE: f64 = 0.5;
/// How often to ask for a page that a busy site does not give.
const TRIES: u32 = 4;
/// The most bytes one page may hold.
const LARGEST: &str = "67108864";

struct Reply {
    status: u16,
    kind: String,
    /// Where the page has moved to.
    to: String,
    /// How many seconds a busy site asks to wait.
    wait: Option<u64>,
    bytes: Vec<u8>,
}

/// Reads a whole site and gives its copy. `partial` is a file to write each page to while it arrives.
///
/// # Errors
/// When the site cannot be reached or may not be read. Nothing is kept then.
pub fn read(address: &str, partial: &Path) -> Result<Vec<u8>, String> {
    let robots = robots(address, partial)?;
    let pause = Duration::from_secs_f64(robots.delay.unwrap_or(PAUSE).clamp(PAUSE, 60.0));
    let mut last: Option<Instant> = None;
    let mut count = 0;
    eprintln!("reading   {address}");
    let copy = site::copy(address, &robots, |page| {
        if let Some(last) = last {
            sleep(pause.saturating_sub(last.elapsed()));
        }
        let reply = patient(page, partial);
        last = Some(Instant::now());
        count += 1;
        if count % 50 == 0 {
            eprintln!("  {count} pages");
        }
        answer(page, reply?)
    });
    let _ = fs::remove_file(partial);
    copy
}

/// What a site allows. A site with no `robots.txt` allows everything.
fn robots(address: &str, partial: &Path) -> Result<Robots, String> {
    let host = address["https://".len()..]
        .split('/')
        .next()
        .unwrap_or_default();
    let mut place = format!("https://{host}/robots.txt");
    for _ in 0..5 {
        let reply = patient(&place, partial)?;
        match reply.status {
            200..=299 => return Ok(Robots::read(&String::from_utf8_lossy(&reply.bytes))),
            300..=399 if reply.to.starts_with("https://") => place = reply.to,
            _ => break,
        }
    }
    Ok(Robots::default())
}

/// Asks for a page, and again later when the site is busy or cannot be reached.
fn patient(address: &str, partial: &Path) -> Result<Reply, String> {
    let mut tries = 1;
    loop {
        let why = match ask(address, partial)? {
            Ok(reply) if reply.status != 429 && reply.status < 500 => return Ok(reply),
            Ok(reply) => {
                if tries < TRIES {
                    sleep(Duration::from_secs(
                        reply.wait.unwrap_or(2 << tries).min(60),
                    ));
                }
                format!("the site answers {}", reply.status)
            }
            Err(why) => {
                if tries < TRIES {
                    sleep(Duration::from_secs(1 << tries));
                }
                why
            }
        };
        if tries == TRIES {
            return Err(format!("{address} cannot be read: {why}."));
        }
        tries += 1;
    }
}

/// Asks for a page once. The inner error is one that may pass.
fn ask(address: &str, partial: &Path) -> Result<Result<Reply, String>, String> {
    let _ = fs::remove_file(partial);
    let output = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--globoff",
            "--compressed",
            "--proto",
            "=https",
        ])
        .args([
            "--connect-timeout",
            "30",
            "--max-time",
            "120",
            "--max-filesize",
            LARGEST,
        ])
        .args([
            "--user-agent",
            AGENT,
            "--header",
            "Accept: text/html, text/markdown;q=0.9, */*;q=0.1",
        ])
        .args([
            "--write-out",
            "%{http_code}\n%{content_type}\n%{redirect_url}\n%header{retry-after}",
        ])
        .arg("--output")
        .arg(partial)
        .args(["--url", address])
        .output()
        .map_err(|e| format!("curl could not be started: {e}"))?;
    if !output.status.success() {
        return Ok(Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .to_owned()));
    }
    let facts = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut facts = facts.split('\n').map(str::to_owned);
    let mut fact = || facts.next().unwrap_or_default();
    Ok(Ok(Reply {
        status: fact().parse().unwrap_or(0),
        kind: fact().to_lowercase(),
        to: fact(),
        wait: fact().trim().parse().ok(),
        // An empty page leaves no file.
        bytes: fs::read(partial).unwrap_or_default(),
    }))
}

fn answer(page: &str, reply: Reply) -> Result<Answer, String> {
    let gap = |why: &str| Answer::Found(Found::Gap(why.to_owned()));
    Ok(match reply.status {
        200..=299 => {
            let written = reply.kind.starts_with("text/markdown")
                || (reply.kind.starts_with("text/plain")
                    && [".md", ".markdown", "llms.txt"]
                        .iter()
                        .any(|end| page.ends_with(end)));
            let html =
                reply.kind.starts_with("text/html") || reply.kind.starts_with("application/xhtml");
            if !written && !html {
                return Ok(Answer::Nothing);
            }
            match String::from_utf8(reply.bytes) {
                Ok(text) if written => Answer::Found(Found::Markdown(text)),
                Ok(text) => Answer::Found(Found::Html(text)),
                Err(_) => gap(site::NOT_TEXT),
            }
        }
        300..=399 => match site::resolve(page, &reply.to) {
            Some(to) if !reply.to.is_empty() && to != page => Answer::Found(Found::Moved(to)),
            _ => Answer::Nothing,
        },
        404 | 410 => Answer::Nothing,
        400..=499 => gap(site::REFUSED),
        status => return Err(format!("{page} cannot be read: the site answers {status}.")),
    })
}
