//! Splits text into tokens and passages, finds passages that repeat, and cuts the rest into chunks.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

/// A place in a file: the start and end byte, counted from 0.
pub type At = [usize; 2];

/// The most tokens a chunk may have.
pub const CHUNK: usize = 512;
/// The fewest tokens a repeated passage must have.
pub const REPEAT: usize = 16;
/// How many tokens of a repeated passage are kept.
pub const KEPT: usize = 8;

/// One name, word, number or punctuation mark.
#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub at: At,
    pub line: usize,
    /// Counts the runs of lines that have no empty line in them.
    pub passage: usize,
    pub word: bool,
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn starts_name(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

/// Every token of a text, in order. A full name such as `Illuminate\Queue\Worker` is one token.
#[must_use]
pub fn tokens(text: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut passage = 0;
    let mut start = 0;
    for (line, content) in text.split_inclusive('\n').enumerate() {
        if content.trim().is_empty() {
            passage += 1;
        }
        let mut chars = content.char_indices().peekable();
        while let Some((from, first)) = chars.next() {
            if first.is_whitespace() {
                continue;
            }
            let word = in_word(first);
            let mut to = from + first.len_utf8();
            while let Some(&(at, c)) = chars.peek() {
                let joins = in_word(c) || (c == '\\' && content[at + 1..].starts_with(starts_name));
                if !(word && joins) {
                    break;
                }
                to = at + c.len_utf8();
                chars.next();
            }
            found.push(Token {
                at: [start + from, start + to],
                line,
                passage,
                word,
            });
        }
        start += content.len();
    }
    found
}

/// A passage that appears in several places.
#[derive(Debug)]
pub struct Repeat {
    pub id: String,
    /// Its first tokens.
    pub text: String,
    /// The file, by its number in the list given, and the place in it.
    pub places: Vec<(usize, At)>,
}

/// Finds every passage that appears more than once in the files. Two passages are the same when only
/// their spacing differs.
#[must_use]
pub fn repeats(files: &[(&str, &[Token])]) -> Vec<Repeat> {
    let mut seen: BTreeMap<String, Repeat> = BTreeMap::new();
    for (number, (text, tokens)) in files.iter().enumerate() {
        for passage in tokens.chunk_by(|a, b| a.passage == b.passage) {
            if passage.len() < REPEAT {
                continue;
            }
            let at = span(passage);
            let even = even(&text[at[0]..at[1]]);
            let mut id = "repeat:".to_owned();
            for byte in &Sha256::digest(even.as_bytes())[..8] {
                let _ = write!(id, "{byte:02x}");
            }
            seen.entry(id.clone())
                .or_insert_with(|| Repeat {
                    id,
                    text: even_start(&even),
                    places: Vec::new(),
                })
                .places
                .push((number, at));
        }
    }
    seen.into_values().filter(|r| r.places.len() > 1).collect()
}

fn even(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn even_start(even: &str) -> String {
    let end = tokens(even).get(KEPT - 1).map_or(even.len(), |t| t.at[1]);
    even[..end].to_owned()
}

fn span(tokens: &[Token]) -> At {
    [
        tokens.first().map_or(0, |t| t.at[0]),
        tokens.last().map_or(0, |t| t.at[1]),
    ]
}

/// Cuts a run of tokens into pieces of at most [`CHUNK`] tokens: at empty lines, then at line ends
/// inside a passage that is too long alone, then anywhere inside a line that is too long alone.
#[must_use]
pub fn chunks(run: &[Token]) -> Vec<(At, usize)> {
    let mut pieces: Vec<&[Token]> = Vec::new();
    for passage in run.chunk_by(|a, b| a.passage == b.passage) {
        if passage.len() <= CHUNK {
            pieces.push(passage);
            continue;
        }
        for line in passage.chunk_by(|a, b| a.line == b.line) {
            pieces.extend(line.chunks(CHUNK));
        }
    }
    let mut chunks = Vec::new();
    let (mut first, mut next) = (0, 0);
    for piece in pieces {
        if next > first && next + piece.len() - first > CHUNK {
            chunks.push(&run[first..next]);
            first = next;
        }
        next += piece.len();
    }
    chunks.push(&run[first..next]);
    chunks
        .into_iter()
        .filter(|c| c.iter().any(|t| t.word))
        .map(|c| (span(c), c.len()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<&str> {
        tokens(text)
            .iter()
            .map(|t| &text[t.at[0]..t.at[1]])
            .collect()
    }

    #[test]
    fn a_full_name_is_one_token() {
        assert_eq!(
            words("new \\Illuminate\\Queue\\Worker($a_1, 2.5)"),
            [
                "new",
                "\\",
                "Illuminate\\Queue\\Worker",
                "(",
                "$",
                "a_1",
                ",",
                "2",
                ".",
                "5",
                ")"
            ]
        );
    }

    #[test]
    fn a_repeat_ignores_spacing_and_keeps_eight_tokens() {
        let passage =
            "/**\n * Resolve the fully-qualified path one two three four five six seven\n */";
        let a = format!("{passage}\n\nalone");
        let b = format!("other\n \n{}", passage.replace("\n *", "\r\n     *"));
        let (ta, tb) = (tokens(&a), tokens(&b));
        let found = repeats(&[(&a, &ta), (&b, &tb)]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "/** * Resolve the fully-");
        assert_eq!(found[0].places[0], (0, [0, passage.len()]));
        assert_eq!(found[0].places[1].0, 1);
        assert!(repeats(&[(&a, &ta)]).is_empty());
    }

    #[test]
    fn a_chunk_ends_at_an_empty_line_when_it_can() {
        let part = |n: usize| "word ".repeat(n);
        let text = format!("{}\n\n{}\n\n{}", part(300), part(200), part(100));
        let sizes: Vec<usize> = chunks(&tokens(&text)).iter().map(|c| c.1).collect();
        assert_eq!(sizes, [500, 100]);
        let sizes: Vec<usize> = chunks(&tokens(&part(1100))).iter().map(|c| c.1).collect();
        assert_eq!(sizes, [512, 512, 76]);
        assert!(chunks(&tokens("});")).is_empty());
    }
}
