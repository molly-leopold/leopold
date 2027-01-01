//! Gets the bytes of a book from its web address, or from a private copy. The copy of a download is
//! kept in the project's private store, which is never committed.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::git;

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

/// Reads a book as it is now. With `kept`, a copy that was downloaded earlier will do.
///
/// # Errors
/// When an ISBN has no private copy, or the book cannot be read or downloaded.
pub fn read(project: &Path, store: &Path, address: &str, kept: bool) -> Result<Vec<u8>, String> {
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
    let copy = folder.join(sha256(location.as_bytes()));
    if kept && copy.is_file() {
        return fs::read(&copy).map_err(|e| failed(&e));
    }
    fs::create_dir_all(&folder).map_err(|e| failed(&e))?;
    let partial = folder.join("partial");
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--globoff", "--proto", "=https", "--connect-timeout", "30"])
        .arg("--output")
        .arg(&partial)
        .arg(&location)
        .output()
        .map_err(|e| failed(&format!("curl could not be started: {e}")))?;
    if !output.status.success() {
        let _ = fs::remove_file(&partial);
        return Err(failed(&String::from_utf8_lossy(&output.stderr).trim()));
    }
    fs::rename(&partial, &copy).map_err(|e| failed(&e))?;
    fs::read(&copy).map_err(|e| failed(&e))
}
