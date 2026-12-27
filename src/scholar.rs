//! Semantic Scholar Graph API batch lookups.
use crate::{
    bib,
    net::{config_quote, curl_secret},
    paper_id,
};
use anyhow::{Context, Result, ensure};
use serde_yaml::Value;
use std::path::Path;

/// The Semantic Scholar identifier for a paper: its arXiv ID, else a recorded DOI.
pub fn identity(paper: &Value) -> Option<String> {
    if let Some(id) = paper_id(paper) {
        return Some(format!("arXiv:{id}"));
    }
    paper["sources"].as_mapping()?.values().find_map(|url| {
        match bib::Venue::parse(url.as_str()?)? {
            bib::Venue::Doi(doi) => Some(format!("DOI:{doi}")),
            bib::Venue::Bibtex(_) | bib::Venue::Pmlr(_) | bib::Venue::OpenReview(_) => None,
        }
    })
}

pub(crate) const CHUNK: usize = 100;

/// Look up papers by Semantic Scholar IDs such as `arXiv:2305.17310` or `DOI:10.1/x`.
/// Records are returned in request order, null where Semantic Scholar has none.
/// `SEMANTIC_SCHOLAR_API_KEY` raises the shared rate limit.
pub fn batch(root: &Path, ids: &[String], fields: &str) -> Result<Vec<serde_json::Value>> {
    let key = std::env::var("SEMANTIC_SCHOLAR_API_KEY").ok();
    if let Some(key) = &key {
        ensure!(
            !key.contains(['\r', '\n']),
            "Invalid Semantic Scholar API key"
        );
    }
    let url = format!("https://api.semanticscholar.org/graph/v1/paper/batch?fields={fields}");
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(CHUNK) {
        let body = serde_json::json!({ "ids": chunk }).to_string();
        let mut config = format!(
            "header = \"Content-Type: application/json\"\ndata = {}\n",
            config_quote(&body)
        );
        if let Some(key) = &key {
            config.push_str(&format!(
                "header = {}\n",
                config_quote(&format!("x-api-key: {key}"))
            ));
        }
        let json = curl_secret(root, &url, None, &config)?;
        let records: Vec<serde_json::Value> =
            serde_json::from_str(&json).context("Unexpected Semantic Scholar response")?;
        ensure!(
            records.len() == chunk.len(),
            "Semantic Scholar returned {} records for {} papers",
            records.len(),
            chunk.len()
        );
        out.extend(records);
    }
    Ok(out)
}
