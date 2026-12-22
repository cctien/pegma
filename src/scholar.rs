//! Semantic Scholar Graph API batch lookups.
use crate::curl_with;
use anyhow::{Context, Result, ensure};
use std::path::Path;

const CHUNK: usize = 100;

/// Look up papers by Semantic Scholar IDs such as `arXiv:2305.17310` or `DOI:10.1/x`.
/// Records are returned in request order, null where Semantic Scholar has none.
/// `SEMANTIC_SCHOLAR_API_KEY` raises the shared rate limit.
pub fn batch(root: &Path, ids: &[String], fields: &str) -> Result<Vec<serde_json::Value>> {
    let key = std::env::var("SEMANTIC_SCHOLAR_API_KEY").ok();
    let header = key.as_ref().map(|k| format!("x-api-key: {k}"));
    let url = format!("https://api.semanticscholar.org/graph/v1/paper/batch?fields={fields}");
    let mut out = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(CHUNK) {
        let body = serde_json::json!({ "ids": chunk }).to_string();
        let mut extra = vec![
            "--header",
            "Content-Type: application/json",
            "--data",
            body.as_str(),
        ];
        if let Some(h) = &header {
            extra.extend(["--header", h.as_str()]);
        }
        let json = curl_with(root, &url, None, &extra)?;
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
