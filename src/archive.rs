//! Finds the web pages in an archive, such as the download of a documentation website.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use flate2::read::MultiGzDecoder;
use zip::ZipArchive;

use crate::epub;

const DAMAGED: &str = "damaged archive";
/// The most bytes the pages of an archive may hold. A small archive can claim to hold far more.
const LARGEST: u64 = 1 << 30;

fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// True for the two kinds that can be read: `.zip` and `.tar.gz`.
#[must_use]
pub fn is_archive(bytes: &[u8]) -> bool {
    is_gzip(bytes) || epub::is_archive(bytes)
}

/// Every web page in an archive with its path, in byte order. Pictures, styles and the like are passed
/// over.
///
/// # Errors
/// When the archive cannot be read or holds no web page.
pub fn pages(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, &'static str> {
    let mut left = LARGEST;
    let mut pages = BTreeMap::new();
    let mut add = |path: String, file: &mut dyn Read| {
        let mut page = Vec::new();
        let read = file.take(left + 1).read_to_end(&mut page);
        let size = read.map_err(|_| DAMAGED)? as u64;
        left = left.checked_sub(size).ok_or("too large an archive")?;
        pages.insert(path, page);
        Ok::<(), &'static str>(())
    };
    if is_gzip(bytes) {
        let mut archive = tar::Archive::new(MultiGzDecoder::new(bytes));
        for file in archive.entries().map_err(|_| DAMAGED)? {
            let mut file = file.map_err(|_| DAMAGED)?;
            let path = String::from_utf8_lossy(&file.path_bytes()).into_owned();
            if file.header().entry_type().is_file() && is_page(&path) {
                add(path.trim_start_matches("./").to_owned(), &mut file)?;
            }
        }
    } else {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| DAMAGED)?;
        for number in 0..archive.len() {
            let mut file = archive.by_index(number).map_err(|_| DAMAGED)?;
            let path = file.name().map_err(|_| DAMAGED)?.into_owned();
            if file.is_file() && is_page(&path) {
                add(path, &mut file)?;
            }
        }
    }
    if pages.is_empty() {
        return Err("an archive with no web pages");
    }
    Ok(pages.into_iter().collect())
}

fn is_page(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, end)| {
        ["html", "htm", "xhtml"]
            .iter()
            .any(|e| end.eq_ignore_ascii_case(e))
    })
}
