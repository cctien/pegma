//! Published papers by DOI: metadata and PDF links from Crossref or Dagstuhl,
//! and citations negotiated through doi.org.
use crate::{bib, curl, curl_with};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::Path;

/// The DOI in a doi.org URL, a `doi:` reference or a bare DOI, lowercased.
pub fn parse(input: &str) -> Option<String> {
    let input = input.trim();
    let doi = [
        "https://doi.org/",
        "https://dx.doi.org/",
        "http://doi.org/",
        "doi:",
    ]
    .iter()
    .find_map(|prefix| input.strip_prefix(prefix))
    .unwrap_or(input);
    let (prefix, suffix) = doi.split_once('/')?;
    (prefix.starts_with("10.")
        && prefix[3..].bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && !suffix.is_empty()
        && !suffix.contains(char::is_whitespace))
    .then(|| doi.to_lowercase())
}
/// The DOI in a DOI reference or a recognized publisher paper URL.
pub fn reference(input: &str) -> Option<String> {
    parse(input).or_else(|| crate::dagstuhl::paper_doi(input))
}
/// The arXiv identifier an arXiv DOI (10.48550/arXiv.NNNN) stands for.
pub fn arxiv_id(doi: &str) -> Option<String> {
    doi.strip_prefix("10.48550/arxiv.").map(str::to_owned)
}
pub fn url(doi: &str) -> String {
    format!("https://doi.org/{doi}")
}

pub struct Work {
    pub title: String,
    pub authors: Vec<String>,
    /// A version label such as "Nature Communications 2025", or for a book its
    /// publisher and year, "Springer 2020".
    pub venue: String,
    /// Whether Crossref lists a book (or monograph) rather than an article.
    pub book: bool,
    pub isbn: Option<String>,
    pub abstract_: Option<String>,
    /// Open PDFs Crossref lists, most likely first.
    pub pdfs: Vec<String>,
}

/// Text from Crossref's JATS markup, such as `<jats:p>`, with tags removed.
fn plain(markup: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in markup.chars() {
        match c {
            '<' => tag = true,
            '>' => {
                tag = false;
                out.push(' ');
            }
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The publisher metadata for a published work; preprints and datasets are refused.
pub fn work(root: &Path, doi: &str) -> Result<Work> {
    if crate::dagstuhl::is_doi(doi) {
        return crate::dagstuhl::work(root, doi);
    }
    let body = curl(root, &format!("https://api.crossref.org/works/{doi}"), None)
        .with_context(|| format!("Crossref has no record of {doi}"))?;
    let json: Value = serde_json::from_str(&body)?;
    let m = &json["message"];
    let kind = m["type"].as_str().unwrap_or_default();
    ensure!(
        !matches!(
            kind,
            "posted-content" | "dataset" | "component" | "peer-review"
        ),
        "{doi} is a {kind}, not a published paper"
    );
    let first = |field: &str| {
        m[field]
            .as_array()
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(plain)
            .filter(|s| !s.is_empty())
    };
    let title = first("title").context("Crossref record has no title")?;
    let book = matches!(
        kind,
        "book" | "monograph" | "edited-book" | "reference-book"
    );
    // A book's "container" is its series; its publisher names it better.
    let name = if book {
        short_publisher(
            m["publisher"]
                .as_str()
                .context("Crossref record names no publisher")?,
        )
    } else {
        let container =
            first("container-title").context("Crossref record names no journal or proceedings")?;
        // Long proceedings names read better in their short form.
        match first("short-container-title") {
            Some(short) if container.len() > 40 => short,
            _ => container,
        }
    };
    let year = ["published", "issued", "published-print", "published-online"]
        .iter()
        .find_map(|k| m[*k]["date-parts"][0][0].as_u64());
    let venue = match year {
        Some(year) => format!("{name} {year}"),
        None => name,
    };
    // Edited books have editors instead of authors.
    let people = if m["author"].is_array() {
        &m["author"]
    } else {
        &m["editor"]
    };
    let authors = people
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let family = a["family"].as_str()?;
            Some(match a["given"].as_str() {
                Some(given) => format!("{given} {family}"),
                None => family.to_owned(),
            })
        })
        .collect();
    let mut pdfs: Vec<String> = Vec::new();
    for link in m["link"].as_array().into_iter().flatten() {
        if link["content-type"].as_str() == Some("application/pdf")
            && let Some(url) = link["URL"].as_str().filter(|u| u.starts_with("https://"))
            && !pdfs.iter().any(|p| p == url)
        {
            pdfs.push(url.to_owned());
        }
    }
    Ok(Work {
        title,
        authors,
        venue,
        book,
        isbn: m["ISBN"]
            .as_array()
            .and_then(|a| a.iter().filter_map(Value::as_str).find(|i| i.len() >= 13))
            .map(|i| i.replace('-', "")),
        abstract_: m["abstract"].as_str().map(plain).filter(|s| !s.is_empty()),
        pdfs,
    })
}

/// A publisher's short name: "Springer" for Springer's imprints, and no legal suffix.
pub fn short_publisher(name: &str) -> String {
    if name.starts_with("Springer") {
        return "Springer".to_owned();
    }
    let mut name = name.trim();
    for suffix in [" LLC", " Inc.", " Inc", " Ltd.", " Ltd", " Publishing"] {
        name = name
            .strip_suffix(suffix)
            .unwrap_or(name)
            .trim_end_matches(',');
    }
    name.to_owned()
}
/// The publisher's citation for a DOI, with `key` as its cite key.
pub fn citation(root: &Path, doi: &str, key: &str) -> Result<String> {
    let body = curl_with(
        root,
        &url(doi),
        None,
        &["--header", "Accept: application/x-bibtex; charset=utf-8"],
    )?;
    let mut entry = bib::entries(&body)?
        .into_iter()
        .next()
        .context("doi.org returned no citation")?;
    entry.key = key.to_owned();
    entry.fields.retain(|(name, _)| name != "abstract");
    Ok(entry.render())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dois_in_their_usual_forms() {
        for input in [
            "https://doi.org/10.1038/s41467-025-60252-z",
            "doi:10.1038/S41467-025-60252-Z",
            "10.1038/s41467-025-60252-z",
        ] {
            assert_eq!(
                parse(input).as_deref(),
                Some("10.1038/s41467-025-60252-z"),
                "{input}"
            );
        }
        assert_eq!(parse("https://arxiv.org/abs/2305.17310"), None);
        assert_eq!(parse("10.x/y"), None);
        assert_eq!(
            arxiv_id("10.48550/arxiv.2305.17310").as_deref(),
            Some("2305.17310")
        );
        assert_eq!(
            plain("<jats:p>A <i>graph</i>\n model</jats:p>"),
            "A graph model"
        );
    }
}
