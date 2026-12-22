//! What makes two catalogue records one work: the identifiers they carry. A record's
//! identifiers come from its `sources` URLs (except under keys starting with
//! `code`, which name code, such as a Zenodo archive), PDF landing pages, and a book's `isbn`.
//!
//! No two records may claim one identifier; `catalogue::save` refuses a catalogue
//! that would introduce such a clash. Loading tolerates one (a Git merge of two
//! machines' stores can bring it), `pegma check` reports it, and `pegma merge`
//! resolves it.
//!
//! A title never decides identity on its own: works share titles (editions of a
//! book, unrelated papers with short titles), and one work's versions differ in
//! title. `differs` says when two records' identifiers show they are distinct.
use crate::{arxiv, books, doi, map, openreview, text};
use anyhow::Result;
use serde_yaml::Value;
use std::{collections::BTreeMap, fmt};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Identifier {
    /// Without version; an arXiv DOI (10.48550/arXiv.…) is read as its arXiv ID.
    Arxiv(String),
    /// Lowercase, as DOIs compare without regard to case.
    Doi(String),
    OpenReview(String),
    /// ISBN-13 digits.
    Isbn(String),
    GoogleBooks(String),
    /// A web page's normalized URL (`web::normalize`), from `sources.web` alone:
    /// other source URLs, such as a paper's project page, do not make it the page.
    Web(String),
}
impl fmt::Display for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Arxiv(id) => write!(f, "arXiv {id}"),
            Self::Doi(id) => write!(f, "DOI {id}"),
            Self::OpenReview(id) => write!(f, "OpenReview {id}"),
            Self::Isbn(id) => write!(f, "ISBN {id}"),
            Self::GoogleBooks(id) => write!(f, "Google Books {id}"),
            Self::Web(url) => write!(f, "web page {url}"),
        }
    }
}
impl Identifier {
    /// The identifier a source URL names, if any.
    pub fn parse(url: &str) -> Option<Self> {
        if let Ok(reference) = arxiv::Reference::parse(url) {
            return Some(Self::Arxiv(reference.id));
        }
        if let Some(forum) = openreview::forum_id(url) {
            return Some(Self::OpenReview(forum));
        }
        if let Some(id) = books::google_id(url) {
            return Some(Self::GoogleBooks(id));
        }
        if let Some(isbn) = url
            .strip_prefix("https://openlibrary.org/isbn/")
            .and_then(books::parse)
        {
            return Some(Self::Isbn(isbn));
        }
        let found = crate::dagstuhl::paper_doi(url).or_else(|| {
            url.split_once("doi.org/")
                .and_then(|(_, doi)| doi::parse(doi))
        })?;
        Some(match doi::arxiv_id(&found) {
            Some(id) => Self::Arxiv(id),
            None => Self::Doi(found),
        })
    }
    /// Whether two works holding these identifiers can be one: one arXiv
    /// preprint and one publisher DOI per work. A work may have several
    /// OpenReview submissions and several ISBNs (print, ebook), so those
    /// differing says nothing.
    fn excludes(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Arxiv(a), Self::Arxiv(b)) | (Self::Doi(a), Self::Doi(b)) => a != b,
            (Self::Arxiv(_), _)
            | (Self::Doi(_), _)
            | (Self::OpenReview(_), _)
            | (Self::Isbn(_), _)
            | (Self::GoogleBooks(_), _)
            | (Self::Web(_), _) => false,
        }
    }
}

/// A record's identifiers, sorted and without repeats.
pub fn of(paper: &Value) -> Vec<Identifier> {
    let mut found: Vec<Identifier> = paper["sources"]
        .as_mapping()
        .into_iter()
        .flatten()
        .filter(|(kind, _)| !kind.as_str().is_some_and(|k| k.starts_with("code")))
        .filter_map(|(_, url)| url.as_str().and_then(Identifier::parse))
        .collect();
    found.extend(
        paper["documents"]
            .as_sequence()
            .into_iter()
            .flatten()
            .filter_map(|document| {
                document["landing_page"]
                    .as_str()
                    .and_then(Identifier::parse)
            }),
    );
    if let Some(isbn) = paper["isbn"].as_str().and_then(books::parse) {
        found.push(Identifier::Isbn(isbn));
    }
    if let Some(url) = paper["sources"]["web"].as_str() {
        found.push(Identifier::Web(
            crate::web::normalize(url).unwrap_or_else(|_| url.to_owned()),
        ));
    }
    found.sort();
    found.dedup();
    found
}

/// The record that holds `id`.
pub fn owner(c: &Value, id: &Identifier) -> Result<Option<String>> {
    for (key, paper) in map(&c["papers"])? {
        if of(paper).contains(id) {
            return Ok(Some(text(key)?.to_owned()));
        }
    }
    Ok(None)
}

/// Identifiers that more than one record claims, with the records claiming each.
pub fn clashes(c: &Value) -> Result<Vec<(Identifier, Vec<String>)>> {
    let mut holders: BTreeMap<Identifier, Vec<String>> = BTreeMap::new();
    for (key, paper) in map(&c["papers"])? {
        for id in of(paper) {
            holders.entry(id).or_default().push(text(key)?.to_owned());
        }
    }
    Ok(holders
        .into_iter()
        .filter(|(_, keys)| keys.len() > 1)
        .collect())
}

/// The ordinal edition a book's label or edition names: "2nd edition, Springer
/// 2006" gives 2.
pub fn edition(label: &str) -> Option<u32> {
    let lower = label.to_lowercase();
    let (before, _) = lower.split_once(" edition")?;
    let word = before.rsplit([' ', ',']).next()?;
    let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() {
        return digits.parse().ok();
    }
    let words = [
        "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
        "tenth",
    ];
    words.iter().position(|w| *w == word).map(|i| i as u32 + 1)
}

/// What shows that `existing` and a new work are distinct: an identifier of
/// theirs that excludes one of `ours`, or a different edition of a book.
pub fn differs(existing: &Value, ours: &[Identifier], our_edition: Option<u32>) -> Option<String> {
    let theirs = of(existing);
    for mine in ours {
        if let Some(other) = theirs.iter().find(|t| mine.excludes(t)) {
            return Some(format!("{other}, not {mine}"));
        }
    }
    let their_edition = existing["venue"].as_str().and_then(edition);
    match (their_edition, our_edition) {
        (Some(a), Some(b)) if a != b => Some(format!("edition {a}, not {b}")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identifiers_from_sources_and_isbns() {
        let paper: Value = serde_yaml::from_str(
            r#"{isbn: "0387310738", sources: {
                arxiv: "https://arxiv.org/abs/2305.17310v2",
                paper_record: "https://doi.org/10.48550/arXiv.2305.17310",
                published_version: "https://doi.org/10.1145/ABC",
                openreview: "https://openreview.net/forum?id=sNFLN3itAd",
                googlebooks: "https://books.google.com/books?id=kOXDtAEACAAJ",
                code_archive: "https://doi.org/10.5281/zenodo.1",
                proceedings: "https://proceedings.mlr.press/v202/x.html"}}"#,
        )
        .unwrap();
        assert_eq!(
            of(&paper),
            [
                Identifier::Arxiv("2305.17310".into()),
                Identifier::Doi("10.1145/abc".into()),
                Identifier::OpenReview("sNFLN3itAd".into()),
                Identifier::Isbn("9780387310732".into()),
                Identifier::GoogleBooks("kOXDtAEACAAJ".into()),
            ]
        );
    }
    #[test]
    fn distinct_works_by_identifier_or_edition() {
        let existing: Value = serde_yaml::from_str(
            r#"{type: book, venue: "2nd edition, MIT Press 2018", isbn: "9780262039246",
                sources: {arxiv: "https://arxiv.org/abs/2305.17310"}}"#,
        )
        .unwrap();
        let arxiv = |id: &str| Identifier::Arxiv(id.into());
        assert_eq!(differs(&existing, &[arxiv("2305.17310")], None), None);
        assert_eq!(
            differs(&existing, &[arxiv("2401.00001")], None).as_deref(),
            Some("arXiv 2305.17310, not arXiv 2401.00001")
        );
        // Another ISBN may be the ebook; another edition is another work.
        assert_eq!(
            differs(&existing, &[Identifier::Isbn("9780262193986".into())], None),
            None
        );
        assert_eq!(
            differs(&existing, &[], edition("1st edition")).as_deref(),
            Some("edition 2, not 1")
        );
        assert_eq!(edition("Second Edition, Springer 2009"), Some(2));
        assert_eq!(edition("Springer 2006"), None);
    }
    #[test]
    fn clashing_identifiers() {
        let c: Value = serde_yaml::from_str(
            r#"{papers: {
                a: {sources: {arxiv: "https://arxiv.org/abs/2305.17310"}},
                b: {sources: {paper_record: "https://doi.org/10.48550/arXiv.2305.17310"}},
                c: {sources: {arxiv: "https://arxiv.org/abs/2401.00001"}}}}"#,
        )
        .unwrap();
        assert_eq!(
            clashes(&c).unwrap(),
            [(
                Identifier::Arxiv("2305.17310".into()),
                vec!["a".to_owned(), "b".to_owned()]
            )]
        );
        assert_eq!(
            owner(&c, &Identifier::Arxiv("2401.00001".into())).unwrap(),
            Some("c".into())
        );
    }
}
