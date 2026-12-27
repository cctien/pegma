//! Browser links for one catalogue work and its directly associated code.
use crate::{
    arxiv, attach, documents, doi, map, openreview, picker, repository::Repository, seq, text,
};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_yaml::Value;
use std::{collections::BTreeSet, io::Write};
use url::Url;

#[derive(Serialize)]
pub(crate) struct Link {
    label: String,
    url: String,
}

/// Scholar's exact-title search works without a provider-specific record ID.
pub(crate) fn google_scholar(title: &str) -> Result<String> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut url = Url::parse("https://scholar.google.com/scholar")?;
    url.query_pairs_mut()
        .append_pair("q", &format!(r#""{}""#, title.replace('"', "")));
    Ok(url.into())
}

pub(crate) fn web_url(raw: &str) -> Option<Url> {
    let parsed = Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(parsed)
}

pub(crate) fn pdfs(paper: &Value) -> Result<Vec<String>> {
    let mut urls = Vec::new();
    for document in seq(&paper["documents"])? {
        if !text(&document["path"])?
            .to_ascii_lowercase()
            .ends_with(".pdf")
        {
            continue;
        }
        let url = match documents::arxiv(paper, document)? {
            Some(reference) => Some(reference.pdf_url()),
            None => document["source"]
                .as_str()
                .and_then(web_url)
                .map(String::from),
        };
        if let Some(url) = url
            && !urls.contains(&url)
        {
            urls.push(url);
        }
    }
    Ok(urls)
}

pub(crate) fn identifiers(paper: &Value, arxiv: bool) -> Vec<String> {
    use crate::identity::Identifier;
    crate::identity::of(paper)
        .into_iter()
        .filter_map(|identifier| match identifier {
            Identifier::Arxiv(id) => arxiv.then(|| arxiv::Reference { id, version: None }.url()),
            Identifier::Doi(id) => (!arxiv).then(|| doi::url(&id)),
            Identifier::OpenReview(_)
            | Identifier::Isbn(_)
            | Identifier::GoogleBooks(_)
            | Identifier::Web(_) => None,
        })
        .collect()
}

fn arxiv_link(reference: &arxiv::Reference) -> Link {
    Link {
        label: "arXiv".into(),
        url: reference.url(),
    }
}

fn paper_link(raw: &str, label: &str) -> Option<Link> {
    let url = web_url(raw)?;
    if let Ok(reference) = arxiv::Reference::parse(url.as_str()) {
        return Some(arxiv_link(&reference));
    }
    if let Some(id) = doi::parse(url.as_str().split(['?', '#']).next()?) {
        if let Some(id) = doi::arxiv_id(&id) {
            return Some(arxiv_link(&arxiv::Reference { id, version: None }));
        }
        return Some(Link {
            label: label.into(),
            url: doi::url(&id),
        });
    }
    if let Some(id) = openreview::forum_id(url.as_str()) {
        return Some(Link {
            label: "OpenReview".into(),
            url: openreview::forum_url(&id),
        });
    }
    if attach::source_kind(url.as_str()) == "proceedings"
        && let Ok(proceedings) = attach::resolve(url.as_str())
        && let Some(page) = proceedings.page
    {
        return Some(Link {
            label: proceedings.version.unwrap_or_else(|| label.into()),
            url: page,
        });
    }
    Some(Link {
        label: label.into(),
        url: url.into(),
    })
}

fn source_label(kind: &str) -> &str {
    match kind {
        "proceedings" => "Proceedings",
        "published_version" | "doi" => "Published version",
        "web" => "Web page",
        "project" | "project_page" => "Project",
        "code_archive" => "Code archive",
        "paper_record" => "Paper record",
        _ => "Source",
    }
}

fn link_key(url: &str) -> String {
    Repository::parse(url).map_or_else(|_| url.to_owned(), |repo| repo.identity().to_owned())
}

fn links(catalogue: &Value, paper: &Value) -> Result<Vec<Link>> {
    let mut links = Vec::new();
    let mut seen = BTreeSet::new();
    // A recorded landing page represents its PDF download as well.
    for document in seq(&paper["documents"])? {
        let fallback = if documents::is_web(paper) {
            "Web page"
        } else {
            "PDF"
        };
        let label = document["venue"].as_str().unwrap_or(fallback);
        let download = document["source"]
            .as_str()
            .and_then(|raw| paper_link(raw, label));
        let landing = document["landing_page"]
            .as_str()
            .and_then(|raw| paper_link(raw, label));
        let download_key = download.as_ref().map(|link| link_key(&link.url));
        let link = documents::arxiv(paper, document)?
            .as_ref()
            .map(arxiv_link)
            .or(landing)
            .or(download);
        if let Some(link) = link
            && seen.insert(link_key(&link.url))
        {
            links.push(link);
        }
        seen.extend(download_key);
    }
    for (kind, value) in paper["sources"].as_mapping().into_iter().flatten() {
        if let Some(link) = value
            .as_str()
            .and_then(|raw| paper_link(raw, source_label(kind.as_str().unwrap_or_default())))
            && seen.insert(link_key(&link.url))
        {
            links.push(link);
        }
    }
    let search = google_scholar(text(&paper["title"])?)?;
    if seen.insert(search.clone()) {
        links.push(Link {
            label: "Google Scholar".into(),
            url: search,
        });
    }
    let repositories = map(&catalogue["repositories"])?;
    for implementation in seq(&paper["implementations"])? {
        let repository = text(&implementation["repository"])?;
        let entry = repositories
            .get(Value::String(repository.into()))
            .with_context(|| format!("Unknown repository: {repository}"))?;
        let remote = text(&entry["url"])?;
        let browse = picker::browse_url(remote);
        let Some(url) = web_url(&browse) else {
            continue;
        };
        let label = if implementation["role"].as_str() == Some("official") {
            "Official code"
        } else {
            "Code"
        };
        let key = link_key(url.as_str());
        if seen.insert(key.clone()) {
            links.push(Link {
                label: label.into(),
                url: url.into(),
            });
        } else if let Some(link) = links.iter_mut().find(|link| link_key(&link.url) == key)
            && (label == "Official code" || link.label != "Official code")
        {
            link.label = label.into();
        }
    }
    Ok(links)
}

/// Keep the default list identical to `links --json`. Other selectors can
/// expose destinations that the default list folds into a landing page.
pub(crate) struct Full {
    pub urls: Vec<Link>,
    pub additional_urls: Vec<Link>,
}

impl Full {
    pub fn contains(&self, url: &str) -> bool {
        self.urls
            .iter()
            .chain(&self.additional_urls)
            .any(|link| link.url == url)
    }

    pub fn render(&self) -> String {
        let mut out = labelled(&self.urls);
        if !self.additional_urls.is_empty() {
            out.push_str("\nAdditional links:\n");
            out.push_str(&labelled(&self.additional_urls));
        }
        out
    }

    fn add(&mut self, label: &str, url: String) {
        if web_url(&url).is_some() && !self.contains(&url) {
            self.additional_urls.push(Link {
                label: label.into(),
                url,
            });
        }
    }
}

pub(crate) fn full(catalogue: &Value, paper: &Value) -> Result<Full> {
    let mut result = Full {
        urls: links(catalogue, paper)?,
        additional_urls: Vec::new(),
    };
    if let Some(page) = picker::web_url(paper) {
        result.add("Paper", page);
    }
    for url in identifiers(paper, true) {
        result.add("arXiv", url);
    }
    for url in identifiers(paper, false) {
        result.add("DOI", url);
    }
    for url in pdfs(paper)? {
        result.add("PDF", url);
    }
    let mut recorded = false;
    for doc in seq(&paper["documents"])? {
        if let Some(url) = doc["html"]["url"].as_str() {
            result.add("HTML", url.into());
            recorded = true;
        }
    }
    if !recorded && let Some(id) = crate::paper_id(paper) {
        result.add("HTML (unverified)", latest_html(&id));
    }
    Ok(result)
}

pub(crate) fn latest_html(id: &str) -> String {
    format!("https://arxiv.org/html/{id}")
}

fn labelled(urls: &[Link]) -> String {
    let width = urls
        .iter()
        .map(|link| link.label.chars().count())
        .max()
        .unwrap_or_default();
    urls.iter()
        .map(|link| {
            format!(
                "  {:width$}  {}\n",
                crate::show::plain(&link.label),
                crate::show::plain(&link.url)
            )
        })
        .collect()
}

fn summary(urls: &[Link], hyperlinks: bool) -> String {
    if !hyperlinks {
        return labelled(urls);
    }
    let labels = urls
        .iter()
        .map(|link| {
            // Keep the OSC 8 destination and visible text free of terminal controls.
            let url = crate::show::plain(&link.url);
            let label = crate::show::plain(&link.label);
            format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\")
        })
        .collect::<Vec<_>>();
    format!("  {}\n", labels.join(" · "))
}

pub(crate) fn for_show(catalogue: &Value, paper: &Value) -> Result<String> {
    Ok(summary(
        &links(catalogue, paper)?,
        crate::term::hyperlinks(),
    ))
}

pub(crate) fn print(catalogue: &Value, id: &str, json: bool, nul: bool) -> Result<i32> {
    let paper = &catalogue["papers"][id];
    let title = text(&paper["title"])?;
    let urls = links(catalogue, paper)?;
    let mut out = std::io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(
            &mut out,
            &serde_json::json!({ "id": id, "title": title, "urls": urls }),
        )?;
        writeln!(out)?;
    } else if nul {
        for link in urls {
            write!(out, "{}\0", link.url)?;
        }
    } else {
        writeln!(out, "{}", crate::show::plain(title))?;
        write!(out, "{}", labelled(&urls))?;
    }
    out.flush()?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyperlinks_are_closed_between_labels_and_cannot_inject_controls() {
        let urls = [
            Link {
                label: "Paper\x1b".into(),
                url: "https://example.org/a\x07".into(),
            },
            Link {
                label: "Code".into(),
                url: "https://example.org/b".into(),
            },
        ];
        assert_eq!(
            summary(&urls, true),
            concat!(
                "  \x1b]8;;https://example.org/a \x1b\\Paper \x1b]8;;\x1b\\ · ",
                "\x1b]8;;https://example.org/b\x1b\\Code\x1b]8;;\x1b\\\n"
            )
        );
    }
}
