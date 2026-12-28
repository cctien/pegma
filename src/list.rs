//! Filter papers by catalogue metadata.
use crate::{
    bib, documents, local, map, select, seq,
    term::{DIM, Layout, fit},
    text,
};
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_yaml::Value;
use std::{fs, path::Path};

#[derive(Args, Default)]
pub struct List {
    /// Case-insensitive text matched against paper IDs, titles, methods and venues.
    #[arg(add = ArgValueCandidates::new(crate::complete::papers))]
    pub query: Option<String>,
    /// Sort by cached Semantic Scholar counts, highest first, without network access.
    #[arg(long, value_name = "ORDER")]
    pub sort: Option<crate::metrics::Order>,
    /// Venue text (case-insensitive), e.g. "ICML" or "NeurIPS 2024".
    #[arg(long, add = ArgValueCandidates::new(crate::complete::venues))]
    pub venue: Option<String>,
    /// Method name (case-insensitive); repeat to match any of several.
    #[arg(long, add = ArgValueCandidates::new(crate::complete::methods))]
    pub method: Vec<String>,
    /// Papers related to this paper, in either direction.
    #[arg(long, value_name = "PAPER", add = ArgValueCandidates::new(crate::complete::papers))]
    pub related_to: Option<String>,
    /// Papers linked to this repository.
    #[arg(long, value_name = "REPOSITORY", add = ArgValueCandidates::new(crate::complete::repositories))]
    pub repository: Option<String>,
    /// Only papers with linked code.
    #[arg(long, conflicts_with = "no_code")]
    pub code: bool,
    /// Only papers without linked code.
    #[arg(long)]
    pub no_code: bool,
    /// Only papers with a local PDF.
    #[arg(long, conflicts_with = "no_pdf")]
    pub pdf: bool,
    /// Only papers without a local PDF.
    #[arg(long)]
    pub no_pdf: bool,
    /// Only papers with a published (non-arXiv) PDF.
    #[arg(long, conflicts_with = "no_published")]
    pub published: bool,
    /// Only papers without a published (non-arXiv) PDF.
    #[arg(long)]
    pub no_published: bool,
    /// Only papers whose citation still cites an arXiv preprint.
    #[arg(long)]
    pub preprint_citation: bool,
    /// Only papers with a provisional ID, which Pegma chose.
    #[arg(long)]
    pub provisional: bool,
    /// Print only paper IDs, one per line.
    #[arg(long, conflicts_with = "json")]
    pub ids: bool,
    /// Print matching catalogue records as JSON.
    #[arg(long)]
    pub json: bool,
}

struct Facts {
    pdfs: usize,
    published: bool,
    code: usize,
}
fn facts(paper: &Value) -> Result<Facts> {
    let mut pdfs = 0;
    let mut published = false;
    for d in seq(&paper["documents"])? {
        if text(&d["path"])?.to_ascii_lowercase().ends_with(".pdf") {
            pdfs += 1;
            published |= documents::arxiv(paper, d)?.is_none();
        }
    }
    Ok(Facts {
        pdfs,
        published,
        code: seq(&paper["implementations"])?.len(),
    })
}
/// Whether a paper has a PDF that is not an arXiv revision.
pub fn has_published(paper: &Value) -> Result<bool> {
    Ok(facts(paper)?.published)
}
fn strings(value: &Value) -> Vec<String> {
    value
        .as_sequence()
        .map(|s| {
            s.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn matching(root: &Path, catalogue: &Value, args: &List) -> Result<Vec<String>> {
    let papers = map(&catalogue["papers"])?;
    for id in args.related_to.iter() {
        select(papers, vec![id.clone()])?;
    }
    if let Some(repo) = &args.repository {
        select(map(&catalogue["repositories"])?, vec![repo.clone()])?;
    }
    let query = args.query.as_deref().map(pegma::Query::new);
    let methods: Vec<_> = args.method.iter().map(|m| m.to_lowercase()).collect();
    let venue = args.venue.as_deref().map(str::to_lowercase);
    let mut out = Vec::new();
    for (key, paper) in papers {
        let id = text(key)?;
        let paper_methods = strings(&paper["methods"]);
        if let Some(q) = &query
            && !q.matches(
                id,
                text(&paper["title"])?,
                &paper_methods,
                paper["venue"].as_str(),
            )
        {
            continue;
        }
        if let Some(v) = &venue
            && !paper["venue"]
                .as_str()
                .is_some_and(|p| p.to_lowercase().contains(v))
        {
            continue;
        }
        if !methods.is_empty()
            && !paper_methods
                .iter()
                .any(|m| methods.contains(&m.to_lowercase()))
        {
            continue;
        }
        if let Some(other) = &args.related_to {
            let forward = strings(&paper["related"]).contains(other);
            let backward = strings(&catalogue["papers"][other]["related"])
                .iter()
                .any(|r| r == id);
            if id == other || !(forward || backward) {
                continue;
            }
        }
        if let Some(repo) = &args.repository {
            let linked = seq(&paper["implementations"])?
                .iter()
                .any(|l| l["repository"].as_str() == Some(repo));
            if !linked {
                continue;
            }
        }
        let f = facts(paper)?;
        if (args.code && f.code == 0)
            || (args.no_code && f.code > 0)
            || (args.pdf && f.pdfs == 0)
            || (args.no_pdf && f.pdfs > 0)
            || (args.published && !f.published)
            || (args.no_published && f.published)
            || (args.provisional && paper["provisional"].as_bool() != Some(true))
        {
            continue;
        }
        if args.preprint_citation {
            let bib = fs::read_to_string(local(root, text(&paper["citation"])?)?)?;
            if !bib::entries(&bib)?.iter().any(bib::Entry::cites_preprint) {
                continue;
            }
        }
        out.push(id.to_owned());
    }
    Ok(out)
}

pub fn list(
    root: &Path,
    store: &Path,
    catalogue: &Value,
    args: List,
    layout: Layout,
) -> Result<String> {
    let mut ids = matching(root, catalogue, &args)?;
    if let Some(crate::metrics::Order::Citations) = args.sort {
        let counts = crate::metrics::lookup(store, catalogue, &ids, crate::metrics::Mode::Offline);
        counts.sort(catalogue, &mut ids);
        counts.finish(true)?;
    }
    if args.ids {
        return Ok(ids.iter().map(|id| format!("{id}\n")).collect());
    }
    let notices = crate::discovery::cached(store, catalogue, &ids);
    if args.json {
        let records = ids
            .iter()
            .map(|id| {
                Ok(serde_json::json!({
                    "id": id,
                    "updates":notices.paper(id),
                    "paper": serde_json::to_value(&catalogue["papers"][id])?,
                }))
            })
            .collect::<Result<Vec<_>>>()?;
        return Ok(format!("{}\n", serde_json::to_string_pretty(&records)?));
    }
    let width = ids.iter().map(|id| id.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for id in &ids {
        let paper = &catalogue["papers"][id];
        let f = facts(paper)?;
        let methods = strings(&paper["methods"]);
        // A method named like the ID would only repeat the first column.
        let methods = if methods == [id.as_str()] {
            String::new()
        } else {
            methods.join(", ")
        };
        let mut tags: Vec<String> = paper["venue"]
            .as_str()
            .map(str::to_owned)
            .into_iter()
            .collect();
        tags.push(match f.pdfs {
            0 => "no PDF".to_owned(),
            1 => "1 PDF".to_owned(),
            n => format!("{n} PDFs"),
        });
        if f.published {
            tags.push("published".into());
        }
        tags.push(if f.code == 0 {
            "no code".into()
        } else {
            "code".into()
        });
        let mut title = crate::show::plain(text(&paper["title"])?);
        if !methods.is_empty() {
            title.push_str(&format!(" ({})", crate::show::plain(&methods)));
        }
        if !notices.paper(id).is_empty() {
            tags.push("updates".into());
        }
        let tags = format!("[{}]", tags.join(", "));
        // On a terminal, the title gives way so each paper keeps to one line.
        if let Some(columns) = layout.width {
            let room = columns.saturating_sub(width + 4 + tags.chars().count());
            if room >= 12 {
                title = fit(&title, room);
            }
        }
        out.push_str(&format!(
            "{id:<width$}  {title}  {}\n",
            layout.paint(DIM, &tags)
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Value) {
        let dir = tempfile::tempdir().unwrap();
        for (path, body) in [
            ("a.bib", "@misc{a, title={A}, eprint={1}}"),
            ("b.bib", "@inproceedings{b, title={B}, booktitle={ICML}}"),
            ("c.bib", "@article{c, title={C}, journal={arXiv preprint}}"),
        ] {
            fs::write(dir.path().join(path), body).unwrap();
        }
        let c: Value = serde_yaml::from_str(r#"{repositories: {R: {path: code/R}}, papers: {
            a: {title: "Link prediction", methods: [NCN], citation: a.bib, documents: [{path: a.pdf, version: "arXiv v1", arxiv: {id: "2305.17310", version: 1}}], implementations: [{repository: R, role: official}], related: [b], sources: {arxiv: "https://arxiv.org/abs/2305.17310"}},
            b: {title: "Graph transformers", venue: "ICML 2023", methods: [GRIT], citation: b.bib, documents: [{path: b.pdf, version: "ICML 2023"}], implementations: [], related: [], sources: {}},
            c: {title: "Other", methods: [], citation: c.bib, documents: [], implementations: [], related: [], sources: {}}}}"#).unwrap();
        (dir, c)
    }
    fn ids(args: List) -> Vec<String> {
        let (dir, c) = fixture();
        matching(dir.path(), &c, &args).unwrap()
    }
    #[test]
    fn lines_leave_out_a_method_that_repeats_the_id() {
        let (dir, mut c) = fixture();
        c["papers"]["c"]["methods"] = serde_yaml::from_str("[c]").unwrap();
        assert_eq!(
            list(
                dir.path(),
                dir.path(),
                &c,
                List::default(),
                Layout::default()
            )
            .unwrap(),
            "a  Link prediction (NCN)  [1 PDF, code]\n\
             b  Graph transformers (GRIT)  [ICML 2023, 1 PDF, published, no code]\n\
             c  Other  [no PDF, no code]\n"
        );
    }
    #[test]
    fn filters_combine() {
        assert_eq!(ids(List::default()), ["a", "b", "c"]);
        assert_eq!(
            ids(List {
                query: Some("LINK".into()),
                ..Default::default()
            }),
            ["a"]
        );
        assert_eq!(
            ids(List {
                method: vec!["grit".into()],
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            ids(List {
                venue: Some("icml".into()),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            ids(List {
                query: Some("ICML 2023".into()),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            ids(List {
                related_to: Some("b".into()),
                ..Default::default()
            }),
            ["a"]
        );
        assert_eq!(
            ids(List {
                related_to: Some("a".into()),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            ids(List {
                repository: Some("R".into()),
                ..Default::default()
            }),
            ["a"]
        );
        assert_eq!(
            ids(List {
                no_code: true,
                pdf: true,
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            ids(List {
                no_pdf: true,
                ..Default::default()
            }),
            ["c"]
        );
        assert_eq!(
            ids(List {
                published: true,
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            ids(List {
                no_published: true,
                ..Default::default()
            }),
            ["a", "c"]
        );
        assert_eq!(
            ids(List {
                preprint_citation: true,
                ..Default::default()
            }),
            ["a", "c"]
        );
        let (dir, c) = fixture();
        assert!(
            matching(
                dir.path(),
                &c,
                &List {
                    related_to: Some("zz".into()),
                    ..Default::default()
                }
            )
            .is_err()
        );
        let table = list(
            dir.path(),
            dir.path(),
            &c,
            List::default(),
            Layout::default(),
        )
        .unwrap();
        assert!(table.contains("a  Link prediction (NCN)  [1 PDF, code]"));
        assert!(
            table.contains("b  Graph transformers (GRIT)  [ICML 2023, 1 PDF, published, no code]")
        );
        let json: serde_json::Value = serde_json::from_str(
            &list(
                dir.path(),
                dir.path(),
                &c,
                List {
                    json: true,
                    method: vec!["NCN".into()],
                    ..Default::default()
                },
                Layout::default(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(json[0]["id"], "a");
        assert_eq!(json[0]["paper"]["methods"][0], "NCN");
    }
}
