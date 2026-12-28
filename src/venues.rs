//! Detect published versions of arXiv papers from arXiv and Semantic Scholar metadata.
use crate::{arxiv, bib, list, map, openreview, paper_id, save, scholar, select, validate};
use anyhow::{Context, Result, ensure};
use serde_yaml::Value;
use std::{collections::BTreeMap, fs, path::Path};

/// What one Semantic Scholar record says about publication.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scholar {
    pub venue: Option<String>,
    pub short: Option<String>,
    pub year: Option<u64>,
    pub doi: Option<String>,
    pub dblp: Option<String>,
}
/// Venues whose Semantic Scholar record lacks a usable acronym.
const ALIASES: &[(&str, &str)] = &[
    ("Trans. Mach. Learn. Res.", "TMLR"),
    ("Transactions on Machine Learning Research", "TMLR"),
    ("Proceedings of the VLDB Endowment", "PVLDB"),
    ("Neural Information Processing Systems", "NeurIPS"),
];
/// DBLP keys end in a two-digit year, optionally with a letter: YunKLKK21, X0023, X21a.
pub fn dblp_year(key: &str) -> Option<u64> {
    let tail = key
        .rsplit('/')
        .next()?
        .trim_end_matches(|c: char| c.is_ascii_lowercase());
    let yy = tail.get(tail.len().checked_sub(2)?..)?;
    let yy: u64 = yy
        .parse()
        .ok()
        .filter(|_| yy.bytes().all(|b| b.is_ascii_digit()))?;
    Some(if yy <= 50 { 2000 + yy } else { 1900 + yy })
}
fn published_doi(doi: &str) -> Option<String> {
    let doi = doi.trim();
    (doi.starts_with("10.") && !doi.to_ascii_lowercase().starts_with("10.48550/"))
        .then(|| doi.to_owned())
}
/// Interpret /paper/batch records, given in the order of `ids`.
pub fn scholar(
    records: Vec<serde_json::Value>,
    ids: &[String],
) -> Result<BTreeMap<String, Scholar>> {
    ensure!(
        records.len() == ids.len(),
        "Semantic Scholar record count mismatch"
    );
    let mut out = BTreeMap::new();
    for (id, record) in ids.iter().zip(records) {
        if record.is_null() {
            continue;
        }
        let venue = record["venue"]
            .as_str()
            .map(str::trim)
            .filter(|v| {
                !v.is_empty()
                    && !v.eq_ignore_ascii_case("arxiv.org")
                    && !v.eq_ignore_ascii_case("arxiv")
            })
            .map(str::to_owned);
        // Prefer an acronym such as "ICML" from the venue's alternate names.
        let short = venue.as_ref().and_then(|venue| {
            let alias = ALIASES.iter().find(|(long, _)| venue.starts_with(long));
            alias.map(|(_, short)| (*short).to_owned()).or_else(|| {
                record["publicationVenue"]["alternate_names"]
                    .as_array()?
                    .iter()
                    .filter_map(|n| n.as_str())
                    .find(|n| {
                        (2..=10).contains(&n.len())
                            && n.chars()
                                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                    })
                    .map(|n| if n == "NIPS" { "NeurIPS" } else { n }.to_owned())
            })
        });
        let ids = &record["externalIds"];
        let dblp = ids["DBLP"]
            .as_str()
            .filter(|k| !k.starts_with("journals/corr/"))
            .map(str::to_owned);
        out.insert(
            id.clone(),
            Scholar {
                venue,
                short,
                year: record["year"].as_u64(),
                doi: ids["DOI"].as_str().and_then(published_doi),
                dblp,
            },
        );
    }
    Ok(out)
}

fn semantic_scholar(root: &Path, ids: &[String]) -> Result<BTreeMap<String, Scholar>> {
    let requests: Vec<String> = ids.iter().map(|id| format!("arXiv:{id}")).collect();
    let records = scholar::batch(root, &requests, "venue,year,externalIds,publicationVenue")?;
    scholar(records, ids)
}

/// A version label such as "ICML 2023" for `pegma attach --version`. Semantic
/// Scholar's year is often the preprint's, so only DBLP supplies the year.
pub fn label(s: &Scholar) -> Option<String> {
    let name = s.short.clone().or_else(|| s.venue.clone())?;
    Some(match s.dblp.as_deref().and_then(dblp_year) {
        Some(year) => format!("{name} {year}"),
        None => format!("{name} <year>"),
    })
}

pub fn venues(root: &Path, c: &mut Value, dry: bool, ids: Vec<String>) -> Result<()> {
    let explicit = !ids.is_empty();
    let mut papers = Vec::new();
    for key in select(map(&c["papers"])?, ids)? {
        let paper = &c["papers"][&key];
        let Some(id) = paper_id(paper) else {
            if explicit {
                println!("{key}: no arXiv source; skipped");
            }
            continue;
        };
        if explicit || !list::has_published(paper)? {
            papers.push((key, id));
        }
    }
    if papers.is_empty() {
        println!(
            "Every paper with an arXiv source has a published PDF. Name paper IDs to check them anyway."
        );
        return Ok(());
    }
    let arxiv_ids: Vec<String> = papers.iter().map(|(_, id)| id.clone()).collect();
    // Reuse observations made by discovery before asking providers again.
    let cached = crate::update::Cache::read(root)?;
    let keys = papers
        .iter()
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>();
    let counts = crate::metrics::lookup(root, c, &keys, crate::metrics::Mode::Offline);
    let mut from_arxiv = BTreeMap::new();
    let mut from_scholar = BTreeMap::new();
    let mut feeds = Vec::new();
    let mut lookups = Vec::new();
    for id in &arxiv_ids {
        if let Some(entry) = cached.recent_publication(id) {
            from_arxiv.insert(id.clone(), entry);
        } else {
            feeds.push(id.clone());
        }
        if let Some(entry) = counts.recent_publication(&format!("arXiv:{id}")) {
            from_scholar.insert(id.clone(), entry.clone());
        } else {
            lookups.push(id.clone());
        }
    }
    for chunk in feeds.chunks(50) {
        from_arxiv.extend(arxiv::publications(&arxiv::query(root, chunk)?)?);
    }
    if !lookups.is_empty() {
        match semantic_scholar(root, &lookups) {
            Ok(found) => from_scholar.extend(found),
            Err(error) => eprintln!(
                "Semantic Scholar unavailable ({error:#}). Set SEMANTIC_SCHOLAR_API_KEY if rate limited."
            ),
        }
    }
    // OpenReview states the venue exactly, for papers with an OpenReview page.
    let forum = |key: &str| -> Option<(String, String)> {
        map(&c["papers"][key]["sources"])
            .ok()?
            .values()
            .filter_map(Value::as_str)
            .find_map(|u| openreview::forum_id(u).map(|id| (u.to_owned(), id)))
    };
    let client = openreview::Client::from_env(root);
    if client.is_none() && papers.iter().any(|(key, _)| forum(key).is_some()) {
        println!(
            "Some papers have OpenReview pages; set {} to read their venues there.",
            openreview::CREDENTIALS
        );
    }
    let mut next = c.clone();
    let mut recorded = 0;
    for (key, id) in &papers {
        let paper = &c["papers"][key];
        let a = from_arxiv.get(id);
        let s = from_scholar.get(id);
        let mut facts = Vec::new();
        let mut reviewed = None;
        if let (Some(client), Some((_, forum_id))) = (&client, forum(key)) {
            match client.submission(&forum_id) {
                Ok(submission) => {
                    if let Some(venue) = &submission.venue {
                        facts.push(format!("OpenReview {venue}"));
                        reviewed = openreview::venue_label(venue);
                    }
                }
                Err(error) => eprintln!("{key}: OpenReview unavailable ({error:#})"),
            }
        }
        if let Some(s) = s {
            if let Some(venue) = &s.venue {
                facts.push(venue.clone());
            }
            if let Some(dblp) = &s.dblp {
                facts.push(format!("DBLP {dblp}"));
            }
        }
        if let Some(journal) = a.and_then(|a| a.journal_ref.as_deref()) {
            facts.push(format!("arXiv journal reference: {journal}"));
        }
        let doi = a
            .and_then(|a| a.doi.as_deref())
            .and_then(published_doi)
            .or_else(|| s.and_then(|s| s.doi.clone()));
        if let Some(doi) = &doi {
            facts.push(format!("DOI {doi}"));
        }
        if facts.is_empty() {
            println!("{key}: no published version found");
            continue;
        }
        println!("{key}: {}", facts.join("; "));
        let sources = map(&paper["sources"])?;
        let known = |needle: &str| {
            sources.values().filter_map(Value::as_str).any(|u| {
                u.to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase())
            })
        };
        if let Some(doi) = doi.filter(|d| !known(d)) {
            let url = format!("https://doi.org/{doi}");
            let taken = sources.get("published_version").and_then(Value::as_str);
            match taken {
                Some(existing) => println!(
                    "  sources.published_version already records {existing}; {url} not added"
                ),
                None => {
                    next["papers"][key]["sources"]
                        .as_mapping_mut()
                        .context("Expected sources mapping")?
                        .insert("published_version".into(), url.clone().into());
                    recorded += 1;
                    println!(
                        "  {} sources.published_version: {url}",
                        if dry { "Would record" } else { "Recording" }
                    );
                }
            }
        }
        let page = sources
            .values()
            .filter_map(Value::as_str)
            .find(|u| bib::Venue::parse(u).is_some_and(|v| !matches!(v, bib::Venue::Doi(_))))
            .or_else(|| {
                reviewed.as_ref()?;
                sources
                    .values()
                    .filter_map(Value::as_str)
                    .find(|u| openreview::forum_id(u).is_some())
            });
        // OpenReview's label is exact but may lack a year ("TMLR"); DBLP's has one.
        let dated = |l: &String| l.bytes().any(|b| b.is_ascii_digit());
        let dblp = s.and_then(label).filter(|l| !l.contains("<year>"));
        let label = match (reviewed, dblp) {
            (Some(r), Some(d)) if !dated(&r) && dated(&d) => Some(d),
            (Some(r), _) => Some(r),
            (None, _) => s.and_then(label),
        };
        // Only OpenReview- or DBLP-confirmed labels are recorded; `<year>` placeholders are not.
        if let Some(confirmed) = label.as_ref().filter(|l| !l.contains("<year>")) {
            match paper["venue"].as_str() {
                Some(existing) if existing != confirmed => {
                    println!("  venue already records {existing:?}; {confirmed:?} not recorded")
                }
                Some(_) => {}
                None => {
                    next["papers"][key]["venue"] = confirmed.clone().into();
                    recorded += 1;
                    println!(
                        "  {} venue: {confirmed}",
                        if dry { "Would record" } else { "Recording" }
                    );
                }
            }
        }
        match (page, label) {
            (Some(page), _) => println!("  Attach: pegma attach {key} {page}"),
            (None, Some(label)) => println!(
                "  Attach: pegma attach {key} <pdf-or-proceedings-url> --version \"{label}\""
            ),
            (None, None) => {}
        }
    }
    if recorded == 0 || dry {
        return Ok(());
    }
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    validate(root, &next)?;
    save(root, &next)?;
    *c = next;
    println!("Recorded {recorded} change(s). Upgrade citations with: pegma bib --upgrade");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_scholar_records_and_labels() {
        let json = r#"[
          {"externalIds": {"DBLP": "journals/corr/abs-2305-17589", "DOI": "10.48550/arXiv.2305.17589"}, "publicationVenue": {"alternate_names": ["ICML", "Int Conf Mach Learn"]}, "venue": "International Conference on Machine Learning", "year": 2023},
          {"externalIds": {"DBLP": "journals/tmlr/X23", "DOI": "10.1145/1"}, "publicationVenue": null, "venue": "Trans. Mach. Learn. Res.", "year": 2023},
          {"externalIds": {}, "publicationVenue": {"alternate_names": ["ArXiv"]}, "venue": "arXiv.org", "year": 2026},
          null
        ]"#;
        let ids: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let found = scholar(serde_json::from_str(json).unwrap(), &ids).unwrap();
        assert_eq!(label(&found["a"]).unwrap(), "ICML <year>");
        assert_eq!(found["a"].doi, None);
        assert_eq!(found["a"].dblp, None);
        assert_eq!(label(&found["b"]).unwrap(), "TMLR 2023");
        assert_eq!(dblp_year("conf/nips/YunKLKK21"), Some(2021));
        assert_eq!(dblp_year("conf/nips/0012HLSL0T24"), Some(2024));
        assert_eq!(dblp_year("journals/pvldb/YinZ0023"), Some(2023));
        assert_eq!(dblp_year("conf/iclr/X21a"), Some(2021));
        assert_eq!(dblp_year("conf/icml/X"), None);
        assert_eq!(found["b"].doi.as_deref(), Some("10.1145/1"));
        assert_eq!(found["b"].dblp.as_deref(), Some("journals/tmlr/X23"));
        assert_eq!(found["c"].venue, None);
        assert!(label(&found["c"]).is_none());
        assert!(!found.contains_key("d"));
        assert!(scholar(Vec::new(), &ids).is_err());
    }
}
