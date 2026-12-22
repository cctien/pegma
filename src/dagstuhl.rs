//! Read a published paper's metadata and PDF link from its DROPS document page.
use crate::{curl, doi};
use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use std::path::Path;
use url::Url;

const HOST: &str = "drops.dagstuhl.de";
const DOCUMENT: &str = "/entities/document/";

pub(crate) fn is_doi(doi: &str) -> bool {
    doi.strip_prefix("10.4230/").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
    })
}

pub(crate) fn paper_doi(input: &str) -> Option<String> {
    let page = Url::parse(input.trim()).ok()?;
    if page.scheme() != "https"
        || page.host_str() != Some(HOST)
        || !page.username().is_empty()
        || page.password().is_some()
        || page.port().is_some()
    {
        return None;
    }
    let doi = page.path().strip_prefix(DOCUMENT)?.trim_end_matches('/');
    doi::parse(doi).filter(|doi| is_doi(doi))
}

pub(crate) fn work(root: &Path, doi: &str) -> Result<doi::Work> {
    let page = format!("https://{HOST}{DOCUMENT}{doi}");
    let body =
        curl(root, &page, None).with_context(|| format!("Cannot read Dagstuhl paper {page}"))?;
    parse(&Url::parse(&page)?, doi, &body).with_context(|| format!("Invalid Dagstuhl paper {page}"))
}

fn parse(page: &Url, doi: &str, html: &str) -> Result<doi::Work> {
    let document = Html::parse_document(html);
    let selector = Selector::parse("meta[name][content]").expect("a constant selector parses");
    let fields = |name: &'static str| {
        document.select(&selector).filter_map(move |tag| {
            tag.value()
                .attr("name")
                .filter(|field| field.eq_ignore_ascii_case(name))?;
            tag.value()
                .attr("content")
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
    };
    let first = |name: &'static str| fields(name).next();
    ensure!(
        first("citation_doi").and_then(crate::doi::parse).as_deref() == Some(doi),
        "Publisher DOI does not match {doi}"
    );
    ensure!(
        first("DC.Type").is_some_and(|kind| {
            kind.eq_ignore_ascii_case("InProceedings") || kind.eq_ignore_ascii_case("Article")
        }),
        "The DROPS document is not a proceedings or journal paper"
    );
    let title = first("citation_title").context("Missing paper title")?;
    let authors: Vec<_> = fields("citation_author").map(str::to_owned).collect();
    ensure!(!authors.is_empty(), "Missing paper authors");
    let year = first("citation_date")
        .and_then(|date| date.get(..4))
        .filter(|year| year.bytes().all(|byte| byte.is_ascii_digit()))
        .context("Missing publication year")?;
    let venue = first("citation_conference_title")
        .or_else(|| first("citation_journal_title"))
        .or_else(|| first("DC.Source"))
        .context("Missing proceedings or journal title")?;
    let venue = venue
        .strip_suffix(')')
        .and_then(|name| name.rsplit_once('('))
        .map(|(_, short)| short)
        .filter(|short| short.ends_with(year))
        .unwrap_or(venue);
    let venue = if venue.ends_with(year) {
        venue.to_owned()
    } else {
        format!("{venue} {year}")
    };
    let mut pdf = page.join(first("citation_pdf_url").context("Missing publisher PDF link")?)?;
    ensure!(
        pdf.scheme() == "https"
            && pdf.host_str() == Some(HOST)
            && pdf.username().is_empty()
            && pdf.password().is_none()
            && pdf.port().is_none()
            && pdf.path().ends_with(".pdf"),
        "Invalid publisher PDF URL: {pdf}"
    );
    pdf.set_fragment(None);
    Ok(doi::Work {
        title: title.to_owned(),
        authors,
        venue,
        book: false,
        isbn: None,
        abstract_: first("DC.Description").map(str::to_owned),
        pdfs: vec![pdf.to_string()],
    })
}
