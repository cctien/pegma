//! Review-only checks for DOI relationships, publisher notices and opted-in web sources.
use crate::{doi, net, pdftext, web};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Check {
    pub checked: u64,
    pub messages: Vec<String>,
    pub target: Option<String>,
    pub retry: u64,
    etag: Option<String>,
    modified: Option<String>,
    fingerprint: Option<String>,
}

fn relations(data: &Value, id: &str) -> Result<Vec<String>> {
    let mut messages = Vec::new();
    let mut add = |label: &str, value: &Value| {
        if let Some(other) = value.as_str().and_then(doi::parse).filter(|v| v != id) {
            messages.push(format!("{label}: {}", doi::url(&other)));
        }
    };
    if let Some(work) = data.get("message") {
        ensure!(
            work["DOI"].as_str().and_then(doi::parse).as_deref() == Some(id),
            "Crossref DOI mismatch"
        );
        for item in work["updated-by"].as_array().into_iter().flatten() {
            let kind = item["type"].as_str().unwrap_or("update");
            add(&format!("Crossref {kind} notice"), &item["DOI"]);
        }
        for (kind, label) in [
            ("is-preprint-of", "Crossref publication"),
            ("is-previous-version-of", "Crossref newer version"),
            ("is-version-of", "Crossref related version"),
        ] {
            for item in work["relation"][kind].as_array().into_iter().flatten() {
                add(label, &item["id"]);
            }
        }
    } else {
        let work = &data["data"];
        ensure!(
            work["id"].as_str().and_then(doi::parse).as_deref() == Some(id),
            "DataCite DOI mismatch"
        );
        for item in work["attributes"]["relatedIdentifiers"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let label = match item["relationType"].as_str() {
                Some("IsPreviousVersionOf") => "DataCite newer version",
                Some("IsPreprintOf") => "DataCite publication",
                Some("HasVersion") => "DataCite related version",
                _ => continue,
            };
            add(label, &item["relatedIdentifier"]);
        }
    }
    messages.sort();
    messages.dedup();
    Ok(messages)
}

pub fn publication(root: &Path, id: &str) -> Result<Check> {
    let mut result = Check::default();
    let tmp = tempfile::NamedTempFile::new()?;
    for base in [
        "https://api.crossref.org/works/",
        "https://api.datacite.org/dois/",
    ] {
        let mut url = url::Url::parse(base)?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid registry URL"))?
            .pop_if_empty()
            .push(id);
        if net::fetch_with(
            root,
            url.as_str(),
            tmp.path(),
            &["--globoff", "--max-filesize", "4194304"],
        )? {
            result.messages = relations(&serde_json::from_slice(&fs::read(tmp.path())?)?, id)?;
            break;
        }
    }
    Ok(result)
}

fn digest(content: &str) -> Result<String> {
    pdftext::sha256_reader(content.as_bytes())
}

pub fn local_fingerprint(file: &Path, pdf: bool) -> Result<String> {
    if pdf {
        return pdftext::sha256(file);
    }
    let text = fs::read_to_string(file)?;
    let article = text
        .split_once("Saved by Pegma from <")
        .and_then(|(_, tail)| tail.split_once("\n\n"))
        .map_or(text.as_str(), |(_, body)| body);
    digest(article.trim())
}

/// No redirects to unapproved hosts, browser execution or automatic replacement.
pub fn website(root: &Path, url: &str, file: &Path, pdf: bool, old: &Check) -> Result<Check> {
    let tmp = tempfile::NamedTempFile::new()?;
    let mut args = vec![
        "--globoff",
        "--no-location",
        "--max-filesize",
        if pdf { "33554432" } else { "4194304" },
        "--write-out",
        "%{http_code}\\n%{header_json}",
    ];
    let mut conditions = Vec::new();
    for (name, value) in [
        ("If-None-Match", &old.etag),
        ("If-Modified-Since", &old.modified),
    ] {
        if let Some(value) = value
            && !value.chars().any(char::is_control)
        {
            conditions.push(format!("{name}: {value}"));
        }
    }
    for header in &conditions {
        args.extend(["--header", header]);
    }
    let output = net::curl_with(root, url, Some(tmp.path()), &args)?;
    let (status, headers) = output
        .split_once('\n')
        .context("Expected HTTP status and validators from curl")?;
    let mut result = Check::default();
    match status {
        "304" => {
            result.fingerprint = old.fingerprint.clone();
            result.etag = old.etag.clone();
            result.modified = old.modified.clone();
        }
        "200" => {
            let headers: Value = serde_json::from_str(headers)?;
            result.etag = headers["etag"][0].as_str().map(str::to_owned);
            result.modified = headers["last-modified"][0].as_str().map(str::to_owned);
            result.fingerprint = Some(if pdf {
                net::validate_pdf(root, tmp.path())?;
                pdftext::sha256(tmp.path())?
            } else {
                let page = web::read(&fs::read_to_string(tmp.path())?, url)?;
                digest(page.markdown.trim())?
            });
        }
        _ => anyhow::bail!("Website returned HTTP {status}"),
    }
    let local = local_fingerprint(file, pdf)?;
    if result
        .fingerprint
        .as_ref()
        .is_some_and(|hash| *hash != local)
    {
        result.messages.push(format!(
            "{} differs from local copy (review): {url}",
            if pdf { "Publisher PDF" } else { "Web article" }
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn notices_follow_the_direction_of_the_relation() {
        let work = json!({"message":{"DOI":"10.1/old","updated-by":[{"DOI":"10.1/c","type":"correction"}],"relation":{"is-preprint-of":[{"id":"10.1/new"}]}}});
        let notes = relations(&work, "10.1/old").unwrap();
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().any(|s| s.contains("correction")));
        assert!(relations(&work, "10.1/other").is_err());
        let work = json!({"data":{"id":"10.1/p","attributes":{"relatedIdentifiers":[{"relationType":"IsPreviousVersionOf","relatedIdentifier":"10.1/new"},{"relationType":"IsNewVersionOf","relatedIdentifier":"10.1/old"}]}}});
        assert_eq!(
            relations(&work, "10.1/p").unwrap(),
            ["DataCite newer version: https://doi.org/10.1/new"]
        );
    }
}
