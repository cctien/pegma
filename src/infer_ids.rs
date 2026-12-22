//! Preview inferred replacements without assigning ambiguous or occupied IDs.
use crate::{add, bib, local, map, text};
use anyhow::{Context, Result, ensure};
use serde_yaml::Value;
use std::{collections::BTreeMap, fs, path::Path};

pub(crate) fn proposed(root: &Path, paper: &Value, require_metadata: bool) -> Result<add::Name> {
    let citation = fs::read_to_string(local(root, text(&paper["citation"])?)?)?;
    let bib = bib::single(&citation, "preferred citation")?;
    let authors: Vec<String> = bib
        .get("author")
        .unwrap_or_default()
        .split(" and ")
        .map(str::to_owned)
        .collect();
    let year = match crate::catalogue::paper_id(paper) {
        Some(arxiv) => {
            let serial = arxiv.rsplit('/').next().context("Missing arXiv serial")?;
            let year: u32 = serial.get(..2).context("Missing arXiv year")?.parse()?;
            Some(
                (if arxiv.contains('/') && year >= 91 {
                    1900 + year
                } else {
                    2000 + year
                })
                .to_string(),
            )
        }
        None => bib
            .get("date")
            .or_else(|| bib.get("year"))
            .and_then(|year| {
                year.get(..4)
                    .filter(|year| year.bytes().all(|b| b.is_ascii_digit()))
                    .map(str::to_owned)
            }),
    };
    if require_metadata {
        ensure!(
            add::first_family(&authors).is_some(),
            "Missing author or usable family name in citation"
        );
        ensure!(year.is_some(), "Missing year in citation");
    }
    add::infer_id(text(&paper["title"])?, &authors, year.as_deref())
}

pub(crate) fn report(root: &Path, catalogue: &Value) -> Result<()> {
    let papers = map(&catalogue["papers"])?;
    let proposals = papers
        .iter()
        .map(|(id, paper)| Ok((text(id)?, proposed(root, paper, true).map(|name| name.id))))
        .collect::<Result<BTreeMap<_, _>>>()?;
    let mut counts = BTreeMap::new();
    for target in proposals.values().filter_map(|result| result.as_ref().ok()) {
        *counts.entry(target).or_insert(0) += 1;
    }
    println!("status\tcurrent\tproposed\tdetail");
    for (id, target) in &proposals {
        let (status, target, detail) = match target {
            Err(error) => ("review", "", error.to_string()),
            Ok(target) if target == id => ("keep", target.as_str(), String::new()),
            Ok(target) => {
                let reason = if counts[target] > 1 {
                    Some("Several entries infer this ID")
                } else if papers.contains_key(target.as_str()) {
                    Some("ID belongs to another entry")
                } else {
                    None
                };
                match reason {
                    Some(reason) => ("review", target.as_str(), reason.to_owned()),
                    None => ("rename", target.as_str(), String::new()),
                }
            }
        };
        println!(
            "{status}\t{id}\t{target}\t{}",
            detail.replace(['\t', '\r', '\n'], " ")
        );
    }
    Ok(())
}
