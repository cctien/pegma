//! Offline consistency warnings beyond catalogue validation.
use crate::{bib, local, map, paper_id, seq, text};
use anyhow::Result;
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

fn citations(root: &Path, c: &Value, out: &mut Vec<String>) -> Result<()> {
    let mut keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, paper) in map(&c["papers"])? {
        let id = text(id)?;
        let path = text(&paper["citation"])?;
        if let Err(error) = crate::citations::History::load(root, paper) {
            out.push(format!("{id}: invalid citation history: {error:#}"));
        }
        let entries = match fs::read_to_string(local(root, path)?)
            .map_err(anyhow::Error::from)
            .and_then(|b| bib::entries(&b))
        {
            Ok(entries) => entries,
            Err(error) => {
                out.push(format!("{path}: cannot parse BibTeX: {error:#}"));
                continue;
            }
        };
        if entries.len() != 1 {
            out.push(format!(
                "{path}: {} BibTeX entries; expected one",
                entries.len()
            ));
        }
        for entry in &entries {
            keys.entry(entry.key.to_lowercase())
                .or_default()
                .push(id.to_owned());
            let (Some(eprint), Some(arxiv)) = (entry.get("eprint"), paper_id(paper)) else {
                continue;
            };
            let eprint = eprint.trim_start_matches("arXiv:");
            let base = eprint
                .rsplit_once('v')
                .filter(|(_, v)| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                .map_or(eprint, |(base, _)| base);
            if base != arxiv {
                out.push(format!(
                    "{path}: eprint {eprint} differs from the catalogue's arXiv {arxiv}"
                ));
            }
        }
    }
    for (key, ids) in keys {
        if ids.len() > 1 {
            out.push(format!("Citation key {key} is used by {}", ids.join(", ")));
        }
    }
    Ok(())
}

fn pdfs(dir: &Path, skip: &BTreeSet<PathBuf>, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            // Author source bundles contain figure PDFs.
            if !skip.contains(&path) && entry.file_name() != "source" {
                pdfs(&path, skip, out)?;
            }
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            out.push(path);
        }
    }
    Ok(())
}

fn files(root: &Path, c: &Value, out: &mut Vec<String>) -> Result<()> {
    let mut documents = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut directories = BTreeSet::new();
    for paper in map(&c["papers"])?.values() {
        directories.insert(local(root, text(&paper["directory"])?)?);
        for d in seq(&paper["documents"])? {
            documents.insert(local(root, text(&d["path"])?)?);
            if let Some(path) = d["html"]["path"].as_str() {
                documents.insert(local(root, path)?);
            }
            if let Some(path) = d["tex_source"]["path"].as_str() {
                sources.insert(local(root, path)?);
            }
        }
    }
    // A catalogued directory, such as an unpacked source, owns the PDFs inside it.
    let skip: BTreeSet<PathBuf> = sources.union(&documents).cloned().collect();
    for dir in &directories {
        let mut found = Vec::new();
        pdfs(dir, &skip, &mut found)?;
        // Group stray PDFs by folder so an extracted figure directory is one warning.
        let mut stray: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for pdf in found.into_iter().filter(|p| !documents.contains(p)) {
            let parent = pdf.parent().unwrap_or(root).to_path_buf();
            stray.entry(parent).or_default().push(pdf);
        }
        for (parent, mut pdfs) in stray {
            pdfs.sort();
            if pdfs.len() >= 3 {
                out.push(format!(
                    "{} uncatalogued PDFs in {}/",
                    pdfs.len(),
                    parent.strip_prefix(root)?.display()
                ));
            } else {
                for pdf in pdfs {
                    out.push(format!(
                        "Uncatalogued PDF: {}",
                        pdf.strip_prefix(root)?.display()
                    ));
                }
            }
        }
    }
    let papers = root.join("papers");
    if papers.is_dir() {
        let mut orphans = Vec::new();
        for entry in fs::read_dir(&papers)? {
            let path = entry?.path();
            if path.is_dir() && !directories.iter().any(|d| d.starts_with(&path)) {
                orphans.push(path);
            }
        }
        orphans.sort();
        for path in orphans {
            out.push(format!(
                "Directory not used by any paper: {}",
                path.strip_prefix(root)?.display()
            ));
        }
    }
    Ok(())
}

/// Papers catalogued twice: two records sharing an identifier (see `identity`),
/// or with the same or similar titles unless their identifiers or editions show
/// they are distinct works.
fn duplicates(c: &Value, out: &mut Vec<String>) -> Result<()> {
    let mut papers = Vec::new();
    for (key, paper) in map(&c["papers"])? {
        papers.push((text(key)?, paper, crate::identity::of(paper)));
    }
    for (i, (a, paper_a, ids_a)) in papers.iter().enumerate() {
        for (b, paper_b, ids_b) in &papers[i + 1..] {
            if let Some(id) = ids_a.iter().find(|id| ids_b.contains(id)) {
                out.push(format!(
                    "{a} and {b} both hold {id}, so they are one work catalogued twice; run pegma merge {a} {b}"
                ));
                continue;
            }
            let (Some(title_a), Some(title_b)) = (
                paper_a["title"].as_str().filter(|t| !t.trim().is_empty()),
                paper_b["title"].as_str().filter(|t| !t.trim().is_empty()),
            ) else {
                continue;
            };
            let edition_b = paper_b["venue"].as_str().and_then(crate::identity::edition);
            if crate::identity::differs(paper_a, ids_b, edition_b).is_some() {
                continue;
            }
            let why = if crate::bib::comparable(title_a) == crate::bib::comparable(title_b) {
                "same title"
            } else if crate::bib::title_similarity(title_a, title_b) >= crate::bib::SIMILAR {
                "similar titles"
            } else {
                continue;
            };
            out.push(format!(
                "{a} and {b} may be one paper ({why}); if so, run pegma merge {a} {b}"
            ));
        }
    }
    Ok(())
}
pub fn warnings(root: &Path, c: &Value) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for (path, size) in crate::git::large_outside_lfs(root, false)? {
        out.push(format!(
            "{path} is {} MiB and not in Git LFS",
            size / (1024 * 1024)
        ));
    }
    duplicates(c, &mut out)?;
    citations(root, c, &mut out)?;
    files(root, c, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_file_warning_reports_binary_units_at_the_tracking_threshold() {
        let dir = tempfile::tempdir().unwrap();
        crate::submodule::tests::init(dir.path());
        fs::File::create(dir.path().join("book.pdf"))
            .unwrap()
            .set_len(crate::git::LARGE)
            .unwrap();
        let catalogue: Value = serde_yaml::from_str("{papers: {}, repositories: {}}").unwrap();
        let report = warnings(dir.path(), &catalogue).unwrap();
        assert!(
            report
                .iter()
                .any(|line| line == "book.pdf is 50 MiB and not in Git LFS")
        );
    }

    #[test]
    fn likely_duplicates_by_identity_and_title() {
        let c: Value = serde_yaml::from_str(
            r#"{papers: {
              a: {title: "Graph Transformers for Link Prediction", sources: {published_version: "https://doi.org/10.1/X"}},
              b: {title: "Something Else Entirely", sources: {doi: "https://doi.org/10.1/x"}},
              c: {title: "Graph Transformers for Link Prediction at Scale", sources: {}},
              d: {title: "Unrelated Work on Proteins", sources: {}},
              e: {title: "Reinforcement Learning", type: book, venue: "MIT Press 1998", sources: {}},
              f: {title: "Reinforcement Learning", type: book, venue: "2nd edition, MIT Press 2018", sources: {}},
              g: {title: "Reinforcement Learning", type: book, venue: "1st edition, MIT Press 1998", sources: {}}}}"#,
        )
        .unwrap();
        let mut out = Vec::new();
        duplicates(&c, &mut out).unwrap();
        assert_eq!(
            out,
            [
                "a and b both hold DOI 10.1/x, so they are one work catalogued twice; run pegma merge a b",
                "a and c may be one paper (similar titles); if so, run pegma merge a c",
                "e and f may be one paper (same title); if so, run pegma merge e f",
                "e and g may be one paper (same title); if so, run pegma merge e g",
            ]
        );
    }
    #[test]
    fn reports_citation_file_and_link_problems() {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        crate::run(r, &["git", "init", "-q"]).unwrap();
        for dir in [
            "papers/a/source/arxiv-1/figs",
            "papers/a/extra",
            "papers/a/unpacked/figs",
            "papers/b",
            "papers/stray",
        ] {
            fs::create_dir_all(r.join(dir)).unwrap();
        }
        for (path, body) in [
            (
                "papers/a/citation.bib",
                "@misc{same, eprint={2305.17311v2}}",
            ),
            (
                "papers/a/README.md",
                "[ok](a.pdf) [gone](missing.pdf#page=1) [web](https://x.org/y) [top](#x)",
            ),
            ("papers/a/a.pdf", ""),
            ("papers/a/extra/loose.pdf", ""),
            ("papers/a/source/arxiv-1/figs/fig.pdf", ""),
            ("papers/a/unpacked/figs/fig.pdf", ""),
            (
                "papers/a/unpacked/README.md",
                "[author](someone@example.org)",
            ),
            (
                "papers/a/source/arxiv-1/README.md",
                "[author](someone@example.org)",
            ),
            ("papers/b/citation.bib", "@misc{Same, title={B}}"),
            ("papers/b/README.md", "[a](../a/README.md)"),
        ] {
            fs::write(r.join(path), body).unwrap();
        }
        let c: Value = serde_yaml::from_str(r#"{repositories: {}, papers: {
            a: {directory: papers/a, citation: papers/a/citation.bib, sources: {arxiv: "https://arxiv.org/abs/2305.17310"}, documents: [{path: papers/a/a.pdf}, {path: papers/a/unpacked}]},
            b: {directory: papers/b, citation: papers/b/citation.bib, sources: {}, documents: []}}}"#).unwrap();
        let found = warnings(r, &c).unwrap();
        assert_eq!(
            found,
            [
                "papers/a/citation.bib: eprint 2305.17311v2 differs from the catalogue's arXiv 2305.17310",
                "Citation key same is used by a, b",
                "Uncatalogued PDF: papers/a/extra/loose.pdf",
                "Directory not used by any paper: papers/stray",
            ]
        );
    }
}
