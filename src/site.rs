//! The saved copy of a documentation website, and the rules for reading one: which addresses belong to
//! it, and what its `robots.txt` allows.
//!
//! A website has no commits, so the copy takes their place. It is one file of text: its first line names
//! the site, and each line after it is one page, in byte order of their addresses. The same pages give the
//! same bytes, and their SHA-256 is what a project records.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::epub::{decode, unread, Chapter, Places};
use crate::{markdown, web};

/// The most pages one site may have.
pub const MOST: usize = 2000;

/// The first line of a copy.
#[derive(Debug, Deserialize, Serialize)]
struct Head {
    site: String,
}

/// One page of a copy.
#[derive(Debug, Deserialize, Serialize)]
struct Line {
    address: String,
    #[serde(flatten)]
    found: Found,
}

/// What stands at an address.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Found {
    Html(String),
    Markdown(String),
    /// Another address of the same site.
    Moved(String),
    /// Why the page could not be read.
    Gap(String),
}

/// What a site answers when one address is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Found(Found),
    /// There is nothing, or nothing that is a page, such as a picture.
    Nothing,
}

/// The reasons that a page of a site is a gap.
const GAPS: [&str; 3] = [ROBOTS, REFUSED, NOT_TEXT];
pub const ROBOTS: &str = "robots.txt does not allow it";
pub const REFUSED: &str = "the site refuses it";
pub const NOT_TEXT: &str = "not text";

/// The folder of a site that an address names. Every page under it belongs to the source.
#[must_use]
pub fn scope(address: &str) -> String {
    let rest = address.find("://").map_or(0, |i| i + 3);
    let Some(slash) = address[rest..].rfind('/').map(|i| rest + i) else {
        return format!("{address}/");
    };
    let last = &address[slash + 1..];
    let file = last.rsplit_once('.').is_some_and(|(_, end)| {
        ["html", "htm", "md", "txt", "php"].contains(&end.to_ascii_lowercase().as_str())
    });
    if last.is_empty() || file {
        address[..=slash].to_owned()
    } else {
        format!("{address}/")
    }
}

/// True when an address belongs to a scope. The folder itself may be written without its last slash.
#[must_use]
pub fn inside(scope: &str, address: &str) -> bool {
    address.starts_with(scope) || address == scope.trim_end_matches('/')
}

/// The full address that a link leads to from a page, without what follows `#`. Nothing when it is no
/// web page of its own, such as a search with `?`.
#[must_use]
pub fn resolve(page: &str, link: &str) -> Option<String> {
    let link = link.split('#').next().unwrap_or_default().trim();
    if link.contains(['?', '\\']) || link.contains(char::is_control) {
        return None;
    }
    if link.is_empty() {
        return Some(page.to_owned());
    }
    let after = page.strip_prefix("https://")?;
    let (host, path) = after.split_once('/').unwrap_or((after, ""));
    let (host, path) = if let Some(rest) = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))
        .or_else(|| link.strip_prefix("//"))
    {
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        (host.to_lowercase(), path.to_owned())
    } else if let Some(path) = link.strip_prefix('/') {
        (host.to_owned(), path.to_owned())
    } else if link.split('/').next().unwrap_or_default().contains(':') {
        return None;
    } else {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        (host.to_owned(), format!("{folder}/{link}"))
    };
    if host.is_empty() || host.contains(['@', ' ']) {
        return None;
    }
    let folder =
        path.is_empty() || path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let path = markdown::join("", &path).replace(' ', "%20");
    let end = if folder && !path.is_empty() { "/" } else { "" };
    Some(format!("https://{host}/{path}{end}"))
}

/// What a `robots.txt` says to every program.
#[derive(Debug, Default)]
pub struct Robots {
    /// Each rule: if it allows, and the start of the path it is about.
    rules: Vec<(bool, String)>,
    /// How many seconds to wait between pages.
    pub delay: Option<f64>,
}

impl Robots {
    #[must_use]
    pub fn read(text: &str) -> Self {
        let mut robots = Robots::default();
        // A group names its programs first, and then gives their rules.
        let (mut ours, mut naming) = (false, false);
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.split('#').next().unwrap_or_default();
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match key.trim().to_lowercase().as_str() {
                "user-agent" => {
                    ours = (naming && ours) || value == "*";
                    naming = true;
                }
                key @ ("allow" | "disallow") => {
                    naming = false;
                    if ours && !value.is_empty() {
                        robots.rules.push((key == "allow", value.to_owned()));
                    }
                }
                "crawl-delay" => {
                    naming = false;
                    if ours {
                        robots.delay = value
                            .parse()
                            .ok()
                            .filter(|d: &f64| d.is_finite() && *d >= 0.0);
                    }
                }
                _ => {}
            }
        }
        robots
    }

    /// True when a program may read an address. The longest rule wins, and of two the one that allows.
    #[must_use]
    pub fn allow(&self, address: &str) -> bool {
        let rest = address.strip_prefix("https://").unwrap_or(address);
        let path = rest.find('/').map_or("/", |i| &rest[i..]);
        let fits = self.rules.iter().filter(|(_, rule)| fits(rule, path));
        fits.max_by_key(|(allows, rule)| (rule.len(), *allows))
            .is_none_or(|(allows, _)| *allows)
    }
}

/// True when a path starts as a rule says. In a rule, `*` is any text and a last `$` is the end.
fn fits(rule: &str, path: &str) -> bool {
    let (rule, whole) = rule.strip_suffix('$').map_or((rule, false), |r| (r, true));
    let mut parts = rule.split('*');
    let Some(mut rest) = path.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let mut parts = parts.peekable();
    let star = parts.peek().is_some();
    while let Some(part) = parts.next() {
        if whole && parts.peek().is_none() {
            return rest.ends_with(part);
        }
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    !whole || star || rest.is_empty()
}

/// True for the address of a page in Markdown, or of a list of them.
#[must_use]
pub fn is_written(address: &str) -> bool {
    [".md", ".markdown", "llms.txt"]
        .iter()
        .any(|end| address.ends_with(end))
}

/// True for the address of something that is surely no page, so that it is not asked for.
fn is_other(address: &str) -> bool {
    const ENDS: [&str; 31] = [
        "png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico", "css", "js", "mjs", "json",
        "xml", "pdf", "epub", "zip", "gz", "tgz", "bz2", "xz", "tar", "woff", "woff2", "ttf",
        "mp4", "webm", "mp3", "exe", "dmg", "whl", "txt",
    ];
    let last = address.rsplit('/').next().unwrap_or_default();
    last.rsplit_once('.')
        .is_some_and(|(_, end)| ENDS.contains(&end.to_ascii_lowercase().as_str()))
}

/// Reads every page that can be reached from the address of a site, and gives the copy. `ask` gets one
/// page, and decides how long to wait between two.
///
/// # Errors
/// When the first page is not there, a page cannot be got, the site has too many pages, or none has text.
pub fn copy(
    address: &str,
    robots: &Robots,
    mut ask: impl FnMut(&str) -> Result<Answer, String>,
) -> Result<Vec<u8>, String> {
    let scope = scope(address);
    // A site that lists its Markdown pages, as in `llms.txt`, has each page a second time as HTML.
    let markdown = is_written(address);
    let mut pages: BTreeMap<String, Found> = BTreeMap::new();
    let mut seen: HashSet<String> = HashSet::from([address.to_owned()]);
    let mut next = VecDeque::from([address.to_owned()]);
    while let Some(page) = next.pop_front() {
        let found = if robots.allow(&page) {
            match ask(&page)? {
                Answer::Found(found) => found,
                Answer::Nothing if page == address => {
                    return Err(format!("There is no web page at {address}."))
                }
                Answer::Nothing => continue,
            }
        } else {
            Found::Gap(ROBOTS.to_owned())
        };
        let (base, links) = match &found {
            Found::Html(text) => web::links(text),
            Found::Markdown(text) => {
                let links = markdown::read(text).links;
                (None, links.into_iter().map(|(link, _)| link).collect())
            }
            Found::Moved(to) => (None, vec![to.clone()]),
            Found::Gap(why) if page == address => {
                return Err(format!("{address} cannot be read: {why}."))
            }
            Found::Gap(_) => (None, Vec::new()),
        };
        if let (Found::Moved(to), true) = (&found, page == address) {
            if !inside(&scope, to) {
                return Err(format!(
                    "{address} leads to {to}. Use that address as the site."
                ));
            }
        }
        let base = base
            .and_then(|b| resolve(&page, &b))
            .unwrap_or_else(|| page.clone());
        for link in links.iter().filter_map(|link| resolve(&base, link)) {
            let wanted = is_written(&link) || (!markdown && !is_other(&link));
            if inside(&scope, &link) && wanted && seen.insert(link.clone()) {
                next.push_back(link);
            }
        }
        pages.insert(page, found);
        if pages.len() > MOST {
            return Err(format!(
                "{address} has more than {MOST} pages. Use the address of a part of it, or a download if the \
                 site offers one."
            ));
        }
    }
    join_same(&mut pages);
    let write = |line: serde_json::Result<String>| {
        line.map_err(|e| format!("The copy cannot be written: {e}"))
    };
    let mut copy = write(serde_json::to_string(&Head {
        site: address.to_owned(),
    }))? + "\n";
    for (address, found) in pages {
        copy += &write(serde_json::to_string(&Line { address, found }))?;
        copy.push('\n');
    }
    let has_text = |c: &Chapter| !c.text.is_empty();
    if !read(copy.as_bytes())?.iter().any(has_text) {
        return Err(format!(
            "No page of {address} holds text. The site may write its pages in the browser, which Leopold \
             cannot read."
        ));
    }
    Ok(copy.into_bytes())
}

/// Keeps one address for pages that are the same, such as a folder and its `index.html`.
fn join_same(pages: &mut BTreeMap<String, Found>) {
    let mut same: HashMap<&str, Vec<&String>> = HashMap::new();
    for (address, found) in &*pages {
        if let Found::Html(text) | Found::Markdown(text) = found {
            same.entry(text).or_default().push(address);
        }
    }
    let mut moved = Vec::new();
    for mut addresses in same.into_values().filter(|a| a.len() > 1) {
        addresses.sort_by_key(|a| (!a.ends_with('/'), a.len(), *a));
        moved.extend(
            addresses[1..]
                .iter()
                .map(|a| ((*a).clone(), addresses[0].clone())),
        );
    }
    for (address, to) in moved {
        pages.insert(address, Found::Moved(to));
    }
}

/// Reads the pages of a copy. Each page is named by its address, and so are its links.
///
/// # Errors
/// When a line is not one of a copy.
pub fn read(copy: &[u8]) -> Result<Vec<Chapter>, String> {
    let bad = |e: &dyn std::fmt::Display| format!("It is not a copy of a website: {e}");
    let text = std::str::from_utf8(copy).map_err(|e| bad(&e))?;
    let mut lines = text.lines();
    serde_json::from_str::<Head>(lines.next().unwrap_or_default()).map_err(|e| bad(&e))?;
    let pages = lines
        .map(|line| serde_json::from_str::<Line>(line).map_err(|e| bad(&e)))
        .collect::<Result<Vec<Line>, String>>()?;
    let moved: HashMap<&str, &str> = pages
        .iter()
        .filter_map(|p| match &p.found {
            Found::Moved(to) => Some((p.address.as_str(), to.as_str())),
            _ => None,
        })
        .collect();
    // A link may write a letter as `%20` that the address of the page writes out, or the other way round.
    let known: HashMap<String, &str> = pages
        .iter()
        .map(|p| (decode(&p.address), p.address.as_str()))
        .collect();
    let mut found = Vec::new();
    for page in &pages {
        let (mut chapter, base) = match &page.found {
            Found::Moved(_) => continue,
            Found::Html(text) => (web::page(text), web::links(text).0),
            Found::Markdown(text) => (written(text), None),
            Found::Gap(why) => {
                let why = GAPS.into_iter().find(|g| g == why).unwrap_or(REFUSED);
                (unread(0, why), None)
            }
        };
        let base = base.and_then(|b| resolve(&page.address, &b));
        let base = base.as_ref().unwrap_or(&page.address);
        for (link, _) in &mut chapter.page.links {
            let Some(mut to) = resolve(base, link) else {
                continue;
            };
            // Ten steps are more than any site needs, and end a circle.
            for _ in 0..10 {
                to = known.get(&decode(&to)).map_or(to, |k| (*k).to_owned());
                match moved.get(to.as_str()) {
                    Some(next) => to = (*next).to_owned(),
                    None => break,
                }
            }
            *link = match link.split_once('#') {
                Some((_, anchor)) => format!("{to}#{anchor}"),
                None => to,
            };
        }
        chapter.path.clone_from(&page.address);
        found.push(chapter);
    }
    Ok(found)
}

/// A page that is written in Markdown.
fn written(text: &str) -> Chapter {
    Chapter {
        text: text.to_owned(),
        places: Places::whole(text.len()),
        page: markdown::read(text),
        ..Chapter::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_is_everything_under_its_address() {
        for (address, folder) in [
            ("https://a.com", "https://a.com/"),
            ("https://a.com/docs/12.x", "https://a.com/docs/12.x/"),
            ("https://a.com/docs/", "https://a.com/docs/"),
            ("https://a.com/docs/index.html", "https://a.com/docs/"),
        ] {
            assert_eq!(scope(address), folder);
        }
        assert!(inside("https://a.com/docs/", "https://a.com/docs"));
        assert!(!inside("https://a.com/docs/", "https://a.com/docs-old/x"));
        assert!(!inside("https://a.com/", "https://a.com.evil.org/"));
    }

    #[test]
    fn a_link_becomes_a_full_address() {
        let page = "https://a.com/docs/guide/one.html";
        for (link, full) in [
            ("two.html#x", Some("https://a.com/docs/guide/two.html")),
            ("../", Some("https://a.com/docs/")),
            ("/up/./b//c", Some("https://a.com/up/b/c")),
            ("http://A.com/docs/", Some("https://a.com/docs/")),
            ("//b.com", Some("https://b.com/")),
            ("#here", Some(page)),
            ("mailto:me@a.com", None),
            ("search?q=x", None),
            ("https://me:secret@a.com/", None),
        ] {
            assert_eq!(resolve(page, link).as_deref(), full, "{link}");
        }
    }

    #[test]
    fn robots_rules_are_followed() {
        let robots = Robots::read(
            "User-agent: other\nDisallow: /\n\nUser-agent: a\nUser-agent: *\nCrawl-delay: 2\nDisallow: /private\n\
             Allow: /private/open\nDisallow: /*.php$\nDisallow:\n\nUser-agent: bad\nDisallow: /docs",
        );
        for (path, allowed) in [
            ("/", true),
            ("/docs", true),
            ("/private/x", false),
            ("/private/open/x", true),
            ("/a.php", false),
            ("/a.php/b", true),
        ] {
            assert_eq!(
                robots.allow(&format!("https://a.com{path}")),
                allowed,
                "{path}"
            );
        }
        assert_eq!(robots.delay, Some(2.0));
        assert!(Robots::read("").allow("https://a.com"));
    }

    fn html(body: &str) -> Answer {
        Answer::Found(Found::Html(format!("<body>{body}</body>")))
    }

    #[test]
    fn a_copy_stays_on_the_site_and_is_the_same_in_any_order() {
        let site = |address: &str| {
            Ok(match address {
                "https://a.com/docs/" => html(
                    "<nav><a href=b>B</a><a href='index.html'>I</a></nav><p>Start <a href=old#x>old</a> \
                     <a href='https://b.com/'>away</a> <a href=/blog>blog</a> <a href=secret>s</a> <a href=a.png>p</a>",
                ),
                "https://a.com/docs/index.html" => html(
                    "<nav><a href=b>B</a><a href='index.html'>I</a></nav><p>Start <a href=old#x>old</a> \
                     <a href='https://b.com/'>away</a> <a href=/blog>blog</a> <a href=secret>s</a> <a href=a.png>p</a>",
                ),
                "https://a.com/docs/b" => html("<h1 id=x>Bee</h1><a href=gone>gone</a>"),
                "https://a.com/docs/old" => Answer::Found(Found::Moved("https://a.com/docs/b".into())),
                "https://a.com/docs/gone" => Answer::Nothing,
                other => panic!("{other} was asked for"),
            })
        };
        let robots = Robots::read("User-agent: *\nDisallow: /docs/secret");
        let copy = copy("https://a.com/docs/", &robots, site).unwrap();
        let pages = read(&copy).unwrap();
        let names: Vec<&str> = pages.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            names,
            [
                "https://a.com/docs/",
                "https://a.com/docs/b",
                "https://a.com/docs/secret"
            ]
        );
        assert_eq!(pages[0].page.links[0].0, "https://a.com/docs/b#x");
        assert_eq!(pages[2].gaps, [(None, ROBOTS)]);
    }

    #[test]
    fn a_list_of_markdown_pages_leads_only_to_those() {
        let site = |address: &str| {
            Ok(match address {
                "https://a.com/llms.txt" => {
                    Answer::Found(Found::Markdown("# A\n[b](/b.md) [c](/c)".into()))
                }
                "https://a.com/b.md" => {
                    Answer::Found(Found::Markdown("# B\n[d](notes.txt)".into()))
                }
                other => panic!("{other} was asked for"),
            })
        };
        let copy = copy("https://a.com/llms.txt", &Robots::default(), site).unwrap();
        assert_eq!(read(&copy).unwrap().len(), 2);
    }

    #[test]
    fn a_site_that_cannot_be_read_is_refused() {
        let none = Robots::default();
        let refuse = |answer: Answer| {
            copy("https://a.com/docs/", &none, |_| Ok(answer.clone())).unwrap_err()
        };
        assert!(refuse(html("<div id=app></div>")).contains("in the browser"));
        assert!(refuse(Answer::Nothing).contains("no web page"));
        assert!(refuse(Answer::Found(Found::Moved("https://a.com/new/".into()))).contains("/new/"));
        let mut number = 0;
        let endless = copy("https://a.com/", &none, |_| {
            number += 1;
            Ok(html(&format!("<a href=/{number}>x</a>")))
        });
        assert!(endless.unwrap_err().contains("more than"));
    }
}
