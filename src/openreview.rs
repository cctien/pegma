//! OpenReview submissions and their PDFs. OpenReview answers anonymous scripted
//! requests with a browser challenge, so every request signs in with
//! OPENREVIEW_USERNAME and OPENREVIEW_PASSWORD from the environment. Venues from
//! about 2023 on are in the current API; older ones only in the previous API.
use crate::net::{config_quote, curl_secret};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const APIS: [&str; 2] = ["https://api2.openreview.net", "https://api.openreview.net"];
pub const CREDENTIALS: &str = "OPENREVIEW_USERNAME and OPENREVIEW_PASSWORD";

/// The submission ID in an OpenReview forum or PDF URL.
pub fn forum_id(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    if !matches!(host, "openreview.net" | "www.openreview.net") {
        return None;
    }
    let (page, query) = path.split_once('?')?;
    if !matches!(page, "forum" | "pdf") {
        return None;
    }
    let id = query
        .split(['&', '#'])
        .find_map(|pair| pair.strip_prefix("id="))?;
    (!id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| id.to_owned())
}
pub fn forum_url(id: &str) -> String {
    format!("https://openreview.net/forum?id={id}")
}
pub fn pdf_url(id: &str) -> String {
    format!("https://openreview.net/pdf?id={id}")
}

/// A version label from OpenReview's venue, such as "ICLR 2024" from "ICLR 2024
/// poster"; None for submissions that were not accepted.
pub fn venue_label(venue: &str) -> Option<String> {
    let lower = venue.to_lowercase();
    if lower.starts_with("submitted to")
        || ["withdrawn", "rejected", "under review"]
            .iter()
            .any(|w| lower.contains(w))
    {
        return None;
    }
    let venue = venue
        .strip_prefix("Accepted by ")
        .or_else(|| venue.strip_prefix("Accepted to "))
        .unwrap_or(venue);
    let mut words: Vec<&str> = venue.split_whitespace().collect();
    // Presentation formats follow the venue: poster, oral, "notable top 5%".
    loop {
        let n = words.len();
        let last = words.last().map(|w| w.to_lowercase()).unwrap_or_default();
        if ["poster", "oral", "spotlight", "accept", "accepted", "talk"].contains(&last.as_str()) {
            words.pop();
        } else if n >= 3
            && last.ends_with('%')
            && words[n - 2].eq_ignore_ascii_case("top")
            && words[n - 3].eq_ignore_ascii_case("notable")
        {
            words.truncate(n - 3);
        } else {
            break;
        }
    }
    (!words.is_empty()).then(|| words.join(" "))
}

pub struct Submission {
    pub id: String,
    pub title: String,
    /// OpenReview's venue, e.g. "ICLR 2024 poster" or "Submitted to ICLR 2024".
    pub venue: Option<String>,
    pub authors: Vec<String>,
    pub abstract_: Option<String>,
    /// OpenReview's citation, keyed like `wang2024neural`.
    pub bibtex: Option<String>,
    api: usize,
}

impl Submission {
    /// OpenReview's citation with its key replaced by `key`: OpenReview's own keys
    /// may hold accents in braces, such as `t{\"o}nshoff2024where`.
    pub fn citation(&self, key: &str) -> Option<String> {
        let bib = self.bibtex.as_deref()?;
        let open = bib.find('{')?;
        let comma = open + bib[open..].find(',')?;
        Some(format!("{}{key}{}", &bib[..=open], &bib[comma..]))
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct PdfRevision {
    api: usize,
    pub attachment: Option<String>,
    pub modified: Option<i64>,
    pub venue: Option<String>,
}

fn attachment_path(value: &str) -> Option<String> {
    let id = value.strip_prefix("/pdf/")?;
    let name = id.strip_suffix(".pdf").unwrap_or(id);
    (!name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then(|| value.to_owned())
}

fn revisions(response: &str, api: usize, ids: &[String]) -> Result<BTreeMap<String, PdfRevision>> {
    let json: serde_json::Value = serde_json::from_str(response)?;
    let notes = json["notes"]
        .as_array()
        .context("OpenReview response has no notes")?;
    let mut found = BTreeMap::new();
    for note in notes {
        let id = note["id"].as_str().context("OpenReview note has no ID")?;
        ensure!(
            ids.iter().any(|requested| requested == id),
            "OpenReview returned an unexpected note {id}"
        );
        let content = &note["content"];
        let field = |name: &str| {
            content[name]
                .get("value")
                .unwrap_or(&content[name])
                .as_str()
        };
        let revision = PdfRevision {
            api,
            attachment: (api == 0)
                .then(|| field("pdf").and_then(attachment_path))
                .flatten(),
            modified: note["tmdate"].as_i64(),
            venue: field("venue").and_then(venue_label),
        };
        ensure!(
            found.insert(id.to_owned(), revision).is_none(),
            "Duplicate OpenReview note {id}"
        );
    }
    Ok(found)
}

pub struct Client {
    root: PathBuf,
    username: String,
    password: String,
    tokens: RefCell<[Option<String>; 2]>,
}
impl Client {
    /// A client for the credentials in the environment, or None without them.
    pub fn from_env(root: &Path) -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
        Some(Self {
            root: root.to_path_buf(),
            username: var("OPENREVIEW_USERNAME")?,
            password: var("OPENREVIEW_PASSWORD")?,
            tokens: RefCell::new([None, None]),
        })
    }
    fn token(&self, api: usize) -> Result<String> {
        if let Some(token) = &self.tokens.borrow()[api] {
            return Ok(token.clone());
        }
        let body = serde_json::json!({"id": self.username, "password": self.password});
        let config = format!(
            "header = \"Content-Type: application/json\"\ndata = {}\n",
            config_quote(&body.to_string())
        );
        let response = curl_secret(&self.root, &format!("{}/login", APIS[api]), None, &config)
            .context(
                "OpenReview sign-in failed; check OPENREVIEW_USERNAME and OPENREVIEW_PASSWORD",
            )?;
        let token = serde_json::from_str::<serde_json::Value>(&response)?["token"]
            .as_str()
            .context("OpenReview sign-in returned no token")?
            .to_owned();
        self.tokens.borrow_mut()[api] = Some(token.clone());
        Ok(token)
    }
    fn get(&self, api: usize, path: &str, file: Option<&Path>) -> Result<String> {
        let config = format!(
            "header = {}\n",
            config_quote(&format!("Authorization: Bearer {}", self.token(api)?))
        );
        curl_secret(&self.root, &format!("{}{path}", APIS[api]), file, &config)
    }
    pub(crate) fn revisions(
        &self,
        legacy: bool,
        ids: &[String],
    ) -> Result<BTreeMap<String, PdfRevision>> {
        let api = usize::from(legacy);
        let path = format!("/notes?ids={}&limit={}", ids.join(","), ids.len());
        revisions(&self.get(api, &path, None)?, api, ids)
    }

    pub(crate) fn download_revision(
        &self,
        id: &str,
        revision: &PdfRevision,
        file: &Path,
    ) -> Result<()> {
        let path = revision
            .attachment
            .as_deref()
            .and_then(attachment_path)
            .unwrap_or_else(|| format!("/pdf?id={id}"));
        ensure!(
            revision.api < APIS.len(),
            "Invalid OpenReview API in revision cache"
        );
        self.get(revision.api, &path, Some(file))?;
        Ok(())
    }

    /// The submission, from whichever API holds it.
    pub fn submission(&self, id: &str) -> Result<Submission> {
        let mut errors = Vec::new();
        for api in 0..APIS.len() {
            let response = match self.get(api, &format!("/notes?id={id}"), None) {
                Ok(response) => response,
                Err(error) => {
                    errors.push(format!("{error:#}"));
                    continue;
                }
            };
            let json: serde_json::Value = serde_json::from_str(&response)?;
            let Some(content) = json["notes"].get(0).map(|n| &n["content"]) else {
                continue;
            };
            // The current API wraps each field as {"value": …}.
            let field = |name: &str| {
                content[name]["value"]
                    .as_str()
                    .or_else(|| content[name].as_str())
                    .map(str::to_owned)
            };
            let authors = content["authors"]
                .get("value")
                .unwrap_or(&content["authors"])
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().map(str::to_owned))
                .collect();
            return Ok(Submission {
                id: id.to_owned(),
                title: field("title").context("OpenReview submission has no title")?,
                venue: field("venue"),
                authors,
                abstract_: field("abstract"),
                bibtex: field("_bibtex"),
                api,
            });
        }
        bail!(
            "OpenReview has no submission {id}{}",
            if errors.is_empty() {
                String::new()
            } else {
                format!(" ({})", errors.join("; "))
            }
        )
    }
    pub fn download_pdf(&self, submission: &Submission, file: &Path) -> Result<()> {
        self.get(
            submission.api,
            &format!("/pdf?id={}", submission.id),
            Some(file),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn citations_get_a_plain_key() {
        let submission = Submission {
            id: "x".into(),
            title: "T".into(),
            venue: None,
            authors: vec![],
            abstract_: None,
            bibtex: Some(
                "@article{\nt{\\\"o}nshoff2024where,\ntitle={T},\nauthor={J. T{\\\"o}nshoff}\n}"
                    .into(),
            ),
            api: 0,
        };
        let bib = submission.citation("lrgb-gap").unwrap();
        let entry = &crate::bib::entries(&bib).unwrap()[0];
        assert_eq!(entry.key, "lrgb-gap");
        assert!(entry.get("author").unwrap().contains("nshoff"));
    }
    #[test]
    fn forum_ids_and_venue_labels() {
        assert_eq!(
            forum_id("https://openreview.net/forum?id=sNFLN3itAd").as_deref(),
            Some("sNFLN3itAd")
        );
        assert_eq!(
            forum_id("https://openreview.net/pdf?id=m1oqEOAozQU&noteId=x").as_deref(),
            Some("m1oqEOAozQU")
        );
        assert_eq!(forum_id("https://openreview.net/group?id=ICLR.cc"), None);
        assert_eq!(forum_id("https://example.org/forum?id=x"), None);
        for (venue, label) in [
            ("ICLR 2024 poster", Some("ICLR 2024")),
            ("ICLR 2023 notable top 5%", Some("ICLR 2023")),
            (
                "NeurIPS 2023 Datasets and Benchmarks Poster",
                Some("NeurIPS 2023 Datasets and Benchmarks"),
            ),
            (
                "ICML 2024 Workshop GRaM Poster",
                Some("ICML 2024 Workshop GRaM"),
            ),
            ("TMLR", Some("TMLR")),
            ("Accepted by TMLR", Some("TMLR")),
            ("Submitted to ICLR 2024", None),
            ("ICLR 2024 Conference Withdrawn Submission", None),
            ("ICLR 2023 Conference Desk Rejected Submission", None),
        ] {
            assert_eq!(venue_label(venue).as_deref(), label, "{venue}");
        }
    }
}
