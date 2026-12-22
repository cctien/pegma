//! Citation links within the collection, from Semantic Scholar reference lists.
use crate::{bib, map, paper_id, save, scholar, select, text, validate};
use anyhow::{Context, Result, ensure};
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Args)]
pub struct Graph {
    /// Paper IDs to report; omitted means all papers.
    #[arg(add = ArgValueCandidates::new(crate::complete::papers))]
    pub ids: Vec<String>,
    /// Add each cited collection paper to the citing paper's related list.
    #[arg(long, conflicts_with = "dot")]
    pub relate: bool,
    /// Print the citation graph in Graphviz DOT format.
    #[arg(long)]
    pub dot: bool,
    /// How many uncollected papers cited by several collection papers to list.
    #[arg(long, default_value_t = 10)]
    pub missing: usize,
}

/// A reference outside the collection.
#[derive(Debug, Default)]
pub struct External {
    pub title: String,
    pub year: Option<u64>,
    pub arxiv: Option<String>,
    pub doi: Option<String>,
    pub citers: BTreeSet<String>,
}

#[derive(Debug, Default)]
pub struct Citations {
    /// (citing, cited) collection paper IDs.
    pub edges: BTreeSet<(String, String)>,
    /// Semantic Scholar paper ID → uncollected reference.
    pub external: BTreeMap<String, External>,
    /// Papers Semantic Scholar does not know or that have no identifier.
    pub unknown: Vec<String>,
}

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

/// Match reference records to collection papers by arXiv ID or DOI.
pub fn resolve(catalogue: &Value, records: &[(String, serde_json::Value)]) -> Result<Citations> {
    let mut by_id = BTreeMap::new();
    for (key, paper) in map(&catalogue["papers"])? {
        let key = text(key)?.to_owned();
        if let Some(id) = paper_id(paper) {
            by_id.insert(format!("arxiv:{}", id.to_lowercase()), key.clone());
        }
        for url in map(&paper["sources"])?.values().filter_map(Value::as_str) {
            if let Some(bib::Venue::Doi(doi)) = bib::Venue::parse(url) {
                by_id.insert(format!("doi:{}", doi.to_lowercase()), key.clone());
            }
        }
    }
    // Semantic Scholar's own IDs and exact titles catch references without arXiv IDs.
    for (key, record) in records {
        if let Some(id) = record["paperId"].as_str() {
            by_id.insert(format!("s2:{id}"), key.clone());
        }
    }
    for (key, paper) in map(&catalogue["papers"])? {
        if let Some(title) = paper["title"].as_str() {
            by_id.insert(
                format!("title:{}", bib::comparable(title)),
                text(key)?.to_owned(),
            );
        }
    }
    let mut out = Citations::default();
    for (citer, record) in records {
        if record.is_null() {
            out.unknown.push(citer.clone());
            continue;
        }
        for reference in record["references"].as_array().into_iter().flatten() {
            let ids = &reference["externalIds"];
            let arxiv = ids["ArXiv"].as_str().map(str::to_owned);
            let doi = ids["DOI"].as_str().map(str::to_owned);
            let found = arxiv
                .iter()
                .map(|a| format!("arxiv:{}", a.to_lowercase()))
                .chain(doi.iter().map(|d| format!("doi:{}", d.to_lowercase())))
                .chain(reference["paperId"].as_str().map(|id| format!("s2:{id}")))
                .chain(
                    reference["title"]
                        .as_str()
                        .map(|t| format!("title:{}", bib::comparable(t))),
                )
                .find_map(|k| by_id.get(&k));
            match found {
                Some(cited) if cited != citer => {
                    out.edges.insert((citer.clone(), cited.clone()));
                }
                Some(_) => {}
                None => {
                    let Some(paper_id) = reference["paperId"].as_str() else {
                        continue;
                    };
                    let entry = out.external.entry(paper_id.to_owned()).or_default();
                    entry.title = reference["title"].as_str().unwrap_or("Untitled").to_owned();
                    entry.year = reference["year"].as_u64();
                    entry.arxiv = arxiv;
                    entry.doi = doi.filter(|d| !d.to_ascii_lowercase().starts_with("10.48550/"));
                    entry.citers.insert(citer.clone());
                }
            }
        }
    }
    Ok(out)
}

fn related(catalogue: &Value, a: &str, b: &str) -> bool {
    let lists = |x: &str, y: &str| {
        catalogue["papers"][x]["related"]
            .as_sequence()
            .is_some_and(|r| r.iter().any(|v| v.as_str() == Some(y)))
    };
    lists(a, b) || lists(b, a)
}

fn abbreviated(ids: &[String]) -> String {
    if ids.len() > 6 {
        format!("{}, … (+{})", ids[..6].join(", "), ids.len() - 6)
    } else {
        ids.join(", ")
    }
}

pub fn dot(citations: &Citations) -> String {
    let mut out = String::from("digraph citations {\n  rankdir=LR;\n");
    for (citing, cited) in &citations.edges {
        out.push_str(&format!("  {citing:?} -> {cited:?};\n"));
    }
    out.push_str("}\n");
    out
}

pub fn graph(root: &Path, c: &mut Value, args: Graph) -> Result<()> {
    let selected: BTreeSet<String> = select(map(&c["papers"])?, args.ids.clone())?
        .into_iter()
        .collect();
    let mut keys = Vec::new();
    let mut requests = Vec::new();
    let mut unidentified = Vec::new();
    for (key, paper) in map(&c["papers"])? {
        match identity(paper) {
            Some(id) => {
                keys.push(text(key)?.to_owned());
                requests.push(id);
            }
            None => unidentified.push(text(key)?.to_owned()),
        }
    }
    // Every paper's references are needed to know who cites the selected ones.
    let records = scholar::batch(
        root,
        &requests,
        "paperId,references.paperId,references.externalIds,references.title,references.year",
    )
    .context("Semantic Scholar lookup failed; set SEMANTIC_SCHOLAR_API_KEY if rate limited")?;
    let mut citations = resolve(c, &keys.into_iter().zip(records).collect::<Vec<_>>())?;
    citations.unknown.extend(unidentified);
    citations
        .edges
        .retain(|(a, b)| selected.contains(a) || selected.contains(b));
    if args.dot {
        print!("{}", dot(&citations));
        return Ok(());
    }
    let mut suggestions: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for key in &selected {
        let title = text(&c["papers"][key]["title"])?;
        let cites: Vec<_> = citations
            .edges
            .iter()
            .filter(|(a, _)| a == key)
            .map(|(_, b)| b.as_str())
            .collect();
        let cited_by: Vec<_> = citations
            .edges
            .iter()
            .filter(|(_, b)| b == key)
            .map(|(a, _)| a.as_str())
            .collect();
        if citations.unknown.contains(key) {
            println!("{key}: {title}\n  not found on Semantic Scholar");
            continue;
        }
        println!("{key}: {title}");
        if cites.is_empty() && cited_by.is_empty() {
            println!("  no citations within the collection");
        }
        if !cites.is_empty() {
            println!("  cites: {}", cites.join(", "));
        }
        if !cited_by.is_empty() {
            println!("  cited by: {}", cited_by.join(", "));
        }
    }
    for (citing, cited) in &citations.edges {
        if !related(c, citing, cited) {
            suggestions
                .entry(citing.clone())
                .or_default()
                .push(cited.clone());
        }
    }
    let mut missing: Vec<_> = citations
        .external
        .values()
        .filter(|e| e.citers.len() >= 2 && e.citers.iter().any(|k| selected.contains(k)))
        .collect();
    missing.sort_by(|a, b| {
        b.citers
            .len()
            .cmp(&a.citers.len())
            .then(a.title.cmp(&b.title))
    });
    if args.missing > 0 && !missing.is_empty() {
        println!("\nCited by several collection papers but not collected:");
        for e in missing.into_iter().take(args.missing) {
            let year = e.year.map(|y| format!(" ({y})")).unwrap_or_default();
            let action = match (&e.arxiv, &e.doi) {
                (Some(a), _) => format!("pegma add https://arxiv.org/abs/{a}"),
                (None, Some(d)) => format!("https://doi.org/{d}"),
                (None, None) => String::new(),
            };
            println!(
                "  {}× {}{year}\n     cited by {}{}",
                e.citers.len(),
                e.title,
                abbreviated(&e.citers.iter().cloned().collect::<Vec<_>>()),
                if action.is_empty() {
                    String::new()
                } else {
                    format!("\n     {action}")
                }
            );
        }
    }
    if suggestions.is_empty() {
        return Ok(());
    }
    if !args.relate {
        println!("\nCitations not yet in related lists (apply with --relate):");
        for (citing, cited) in &suggestions {
            println!("  pegma relate {citing} {}", cited.join(" "));
        }
        return Ok(());
    }
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    let mut next = c.clone();
    let mut added = 0;
    for (citing, cited) in &suggestions {
        let list = next["papers"][citing]["related"]
            .as_sequence_mut()
            .context("Expected related list")?;
        for id in cited {
            list.push(id.clone().into());
            added += 1;
        }
    }
    validate(root, &next)?;
    save(root, &next)?;
    *c = next;
    println!("\nAdded {added} related link(s) from citations.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_citations_by_arxiv_and_doi_and_collects_external_references() {
        let c: Value = serde_yaml::from_str(r#"{papers: {
            a: {title: "Title of A", sources: {arxiv: "https://arxiv.org/abs/2309.00976"}, related: []},
            b: {sources: {arxiv: "https://arxiv.org/abs/2305.17310"}, related: [a]},
            k: {sources: {published_version: "https://doi.org/10.1145/X"}, related: []}}}"#).unwrap();
        assert_eq!(identity(&c["papers"]["a"]).unwrap(), "arXiv:2309.00976");
        assert_eq!(identity(&c["papers"]["k"]).unwrap(), "DOI:10.1145/X");
        let refs = |items: &[(&str, &str, Option<&str>)]| {
            serde_json::json!({"references": items.iter().map(|(pid, title, arxiv)| serde_json::json!({
                "paperId": pid, "title": title, "year": 2021,
                "externalIds": {"ArXiv": arxiv, "DOI": if *pid == "doi" { Some("10.1145/x") } else { None }},
            })).collect::<Vec<_>>()})
        };
        let records = vec![
            (
                "a".to_owned(),
                refs(&[
                    ("p1", "B", Some("2305.17310")),
                    ("doi", "K", None),
                    ("x", "Shared", Some("2101.00001")),
                ]),
            ),
            (
                "b".to_owned(),
                refs(&[
                    ("x", "Shared", Some("2101.00001")),
                    ("self", "B", Some("2305.17310")),
                    ("dup", "Title  of A!", None),
                ]),
            ),
            ("k".to_owned(), serde_json::Value::Null),
        ];
        let found = resolve(&c, &records).unwrap();
        assert_eq!(
            found.edges.iter().cloned().collect::<Vec<_>>(),
            [
                ("a".into(), "b".into()),
                ("a".into(), "k".into()),
                ("b".into(), "a".into())
            ]
        );
        assert_eq!(found.unknown, ["k"]);
        let shared = &found.external["x"];
        assert_eq!(shared.citers.len(), 2);
        assert_eq!(shared.arxiv.as_deref(), Some("2101.00001"));
        assert!(related(&c, "a", "b"));
        assert!(!related(&c, "a", "k"));
        assert!(dot(&found).starts_with("digraph citations {\n  rankdir=LR;\n  \"a\" -> \"b\";\n"));
    }
}
