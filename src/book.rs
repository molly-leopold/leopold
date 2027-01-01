//! Gets the bytes of a book or a website from its web address, or from a private copy. Everything that is
//! downloaded is kept in the project's private store under its SHA-256, which is never committed. A
//! version that was recorded is built from that copy, also when the address holds something else by then.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::{crawl, git};

/// The SHA-256 of some bytes, in hexadecimal.
#[must_use]
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// The copy of a download that was recorded with this SHA-256, when this machine still has it.
#[must_use]
pub fn kept(project: &Path, store: &Path, address: &str, sha: &str) -> Option<Vec<u8>> {
    let location = git::location(project, address).ok()?;
    if !location.starts_with("https://") {
        return None;
    }
    // Before 0.7.0, a copy was kept under its address.
    [sha.to_lowercase(), sha256(location.as_bytes())]
        .iter()
        .filter_map(|name| fs::read(store.join("books").join(name)).ok())
        .find(|bytes| sha256(bytes).eq_ignore_ascii_case(sha))
}

/// Reads a book or a website as it is now, and keeps a copy of what it downloads.
///
/// # Errors
/// When an ISBN has no private copy, or the source cannot be read or downloaded.
pub fn read(project: &Path, store: &Path, address: &str, site: bool) -> Result<Vec<u8>, String> {
    let location = git::location(project, address)?;
    let failed = |why: &dyn std::fmt::Display| format!("{address} cannot be read: {why}");
    if !location.starts_with("https://") {
        if location == address {
            return Err(format!(
                "{address} has no web address. To read it from a file on your machine, run this inside the \
                 project:\n  git config --local url.\"<path to the book>\".insteadOf \"{address}\""
            ));
        }
        let path = location.strip_prefix("file://").unwrap_or(&location);
        return fs::read(project.join(path)).map_err(|e| failed(&e));
    }
    let folder = store.join("books");
    fs::create_dir_all(&folder).map_err(|e| failed(&e))?;
    let partial = folder.join("partial");
    let bytes = if site {
        crawl::read(&location, &partial)?
    } else {
        download(&location, &partial).map_err(|why| failed(&why))?
    };
    fs::write(&partial, &bytes)
        .and_then(|()| fs::rename(&partial, folder.join(sha256(&bytes))))
        .map_err(|e| failed(&e))?;
    Ok(bytes)
}

fn download(location: &str, partial: &Path) -> Result<Vec<u8>, String> {
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--globoff", "--proto", "=https", "--connect-timeout", "30"])
        .arg("--output")
        .arg(partial)
        .arg(location)
        .output()
        .map_err(|e| format!("curl could not be started: {e}"))?;
    if !output.status.success() {
        let _ = fs::remove_file(partial);
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    fs::read(partial).map_err(|e| e.to_string())
}
