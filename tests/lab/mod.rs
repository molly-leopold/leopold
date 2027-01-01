//! Real git repositories on this machine, for tests that use no network.

// Each test file uses a part of this.
#![allow(dead_code)]

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Lab(pub PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn git(folder: &Path, date: u32, args: &[&str]) -> String {
    let when = format!("{} +0000", 1_700_000_000 + date);
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_COMMITTER_DATE", &when)
        .env("GIT_AUTHOR_DATE", &when)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub fn commit(folder: &Path, date: u32) -> String {
    git(
        folder,
        date,
        &["commit", "-q", "--allow-empty", "-m", "change"],
    );
    git(folder, date, &["rev-parse", "HEAD"])
}

pub const SOURCES: &str = "[[source]]\nrepo = \"https://leopold.invalid/code\"\npath = \"src\"\ntag = \"v{version}\"\n\n\
                       [[source]]\nrepo = \"https://leopold.invalid/docs\"\npath = \".\"\nbranch = \"{major}.x\"\n";

/// A project with code, released at 20, and docs that changed at 10, 15 and 30.
pub fn lab(name: &str) -> (Lab, String, String) {
    let root = std::env::temp_dir().join(format!("leopold-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let [code, docs, project] = ["code", "docs", "project"].map(|n| root.join(n));
    for folder in [&code, &docs, &project] {
        fs::create_dir_all(folder).unwrap();
        git(folder, 0, &["init", "-q"]);
    }
    commit(&code, 5);
    let released = commit(&code, 20);
    git(&code, 20, &["tag", "-a", "v1.2.0", "-m", "release"]);
    commit(&code, 40);
    git(&docs, 0, &["checkout", "-q", "-b", "1.x"]);
    commit(&docs, 10);
    let current = commit(&docs, 15);
    commit(&docs, 30);
    fs::write(project.join("sources.toml"), SOURCES).unwrap();
    for (folder, name) in [(&code, "code"), (&docs, "docs")] {
        let key = format!("url.{}.insteadOf", folder.display());
        git(
            &project,
            0,
            &[
                "config",
                "--local",
                &key,
                &format!("https://leopold.invalid/{name}"),
            ],
        );
    }
    (Lab(root), released, current)
}

/// A small PDF. Each page has its lines of text, and each entry of the outline a level, a heading and
/// the number of its page, counted from 0.
pub fn pdf(pages: &[&str], outline: &[(usize, &str, usize)]) -> Vec<u8> {
    let first_page = 5;
    let first_entry = first_page + 2 * pages.len();
    let list: String = (0..pages.len())
        .map(|i| format!("{} 0 R ", first_page + 2 * i))
        .collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R /Outlines 4 0 R >>".to_owned(),
        format!("<< /Type /Pages /Kids [{list}] /Count {} >>", pages.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>"
            .to_owned(),
    ];
    // The entries below one, which are the later ones of the next level until one of its own level.
    let children = |of: Option<usize>| -> Vec<usize> {
        let level = of.map_or(0, |n| outline[n].0 + 1);
        (of.map_or(0, |n| n + 1)..outline.len())
            .take_while(|n| outline[*n].0 >= level)
            .filter(|n| outline[*n].0 == level)
            .collect()
    };
    let ends = |of: Option<usize>| {
        let all = children(of);
        all.first().map_or(String::new(), |first| {
            let last = all[all.len() - 1];
            format!(
                "/First {} 0 R /Last {} 0 R ",
                first_entry + first,
                first_entry + last
            )
        })
    };
    objects.push(format!("<< /Type /Outlines {}>>", ends(None)));
    for (i, page) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Resources << /Font << /F 3 0 R >> >> /Contents {} 0 R >>",
            first_page + 2 * i + 1
        ));
        let mut content = String::new();
        for (row, line) in page.lines().enumerate() {
            let line = line
                .replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)");
            let height = 760 - 14 * row;
            content += &format!("BT /F 10 Tf 40 {height} Td ({line}) Tj ET\n");
        }
        if *page == PICTURE {
            content = "q 600 0 0 800 0 0 cm /Scan Do Q".to_owned();
        }
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    for (n, (level, title, page)) in outline.iter().enumerate() {
        let next = (n + 1..outline.len())
            .take_while(|m| outline[*m].0 >= *level)
            .find(|m| outline[*m].0 == *level)
            .map_or(String::new(), |m| format!("/Next {} 0 R ", first_entry + m));
        let place = if *page < pages.len() {
            format!("/Dest [{} 0 R /Fit] ", first_page + 2 * page)
        } else {
            String::new()
        };
        objects.push(format!(
            "<< /Title ({title}) {place}{next}{}>>",
            ends(Some(n))
        ));
    }
    let mut file = "%PDF-1.4\n".to_owned();
    let mut places = String::new();
    for (i, object) in objects.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", file.len());
        file += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
    }
    let size = objects.len() + 1;
    let start = file.len();
    file += &format!(
        "xref\n0 {size}\n0000000000 65535 f \n{places}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
    );
    file.into_bytes()
}

/// A page that is only a picture.
pub const PICTURE: &str = "picture";

/// A small EPUB. Each chapter has a path in the folder `text` and what its body holds.
pub fn epub(chapters: &[(&str, &str)]) -> Vec<u8> {
    let items: String = chapters
        .iter()
        .enumerate()
        .map(|(i, (path, _))| {
            let href = path.replace(' ', "%20");
            format!("<item id=\"c{i}\" href=\"text/{href}\" media-type=\"application/xhtml+xml\"/>")
        })
        .collect();
    let order: String = (0..chapters.len())
        .map(|i| format!("<itemref idref=\"c{i}\"/>"))
        .collect();
    let mut files = vec![
        ("mimetype".to_owned(), "application/epub+zip".to_owned()),
        (
            "META-INF/container.xml".to_owned(),
            "<container><rootfiles><rootfile full-path=\"OEBPS/book.opf\"/></rootfiles></container>".to_owned(),
        ),
        (
            "OEBPS/book.opf".to_owned(),
            format!("<opf:package xmlns:opf=\"x\"><manifest>{items}</manifest><spine>{order}</spine></opf:package>"),
        ),
    ];
    files.extend(chapters.iter().map(|(path, body)| {
        (
            format!("OEBPS/text/{path}"),
            format!("<?xml version=\"1.0\"?>\n<html><head><title>Hidden</title></head><body>{body}</body></html>"),
        )
    }));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    archive(&files)
}

/// An archive that holds these files.
pub fn archive(files: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, text) in files {
        archive
            .start_file(*path, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(text.as_bytes()).unwrap();
    }
    archive.finish().unwrap().into_inner()
}
