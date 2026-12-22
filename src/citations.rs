//! Lossless citation records; citation.bib remains the preferred, compatible view.
use crate::{arxiv, atomic_write, bib, local, map, seq, text};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as Json, json};
use serde_yaml::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub(crate) struct Record {
    pub bib: String,
    pub source: Option<String>,
    pub sources: Vec<String>,
    pub documents: Vec<String>,
}
pub(crate) struct History {
    pub preferred: String,
    pub records: BTreeMap<String, Record>,
}

pub(crate) fn history_path(root: &Path, paper: &Value) -> Result<PathBuf> {
    Ok(local(root, text(&paper["citation"])?)?.with_extension("versions.yaml"))
}
fn equivalent(a: &str, b: &str) -> Result<bool> {
    let mut a = bib::single(a, "citation record")?;
    let mut b = bib::single(b, "citation record")?;
    a.key.clear();
    b.key.clear();
    let fields = |e: &bib::Entry| -> BTreeMap<String, String> {
        e.fields
            .iter()
            .map(|(name, _)| (name.clone(), e.get(name).unwrap_or_default()))
            .collect()
    };
    Ok(a.kind.eq_ignore_ascii_case(&b.kind) && fields(&a) == fields(&b))
}
fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}
fn identity(entry: &bib::Entry, source: Option<&str>) -> String {
    // A metadata-only OpenReview reference may be @misc. Its forum, rather
    // than BibTeX type or an inherited eprint, identifies this version.
    if let Some(forum) = source.and_then(crate::openreview::forum_id) {
        return format!("openreview-{}", slug(&forum));
    }
    if entry.cites_preprint() {
        if let Some(reference) = entry
            .get("url")
            .as_deref()
            .and_then(|u| arxiv::Reference::parse(u).ok())
        {
            return format!(
                "arxiv-{}{}",
                slug(&reference.id),
                reference
                    .version
                    .map(|v| format!("v{v}"))
                    .unwrap_or_default()
            );
        }
        if let Some(eprint) = entry.get("eprint") {
            return format!("arxiv-{}", slug(eprint.trim_start_matches("arXiv:")));
        }
    }
    if let Some(url) = source {
        if let Some(bib::Venue::Pmlr(page)) = bib::Venue::parse(url) {
            let parts: Vec<_> = page.trim_end_matches(".html").rsplit('/').take(2).collect();
            return format!("pmlr-{}-{}", parts[1], parts[0]);
        }
        if let Some(forum) = crate::openreview::forum_id(url) {
            return format!("openreview-{}", slug(&forum));
        }
    }
    if let Some(doi) = entry.get("doi") {
        return format!("doi-{}", slug(&doi));
    }
    if let Some(venue) = entry.get("booktitle").or_else(|| entry.get("journal")) {
        let label = slug(&format!(
            "{venue}-{}",
            entry.get("year").unwrap_or_default()
        ));
        if !label.is_empty() {
            return label;
        }
    }
    if entry.cites_preprint() {
        "preprint".into()
    } else {
        "published".into()
    }
}
fn source_of(entry: &bib::Entry, paper: &Value) -> Option<String> {
    if entry.cites_preprint() {
        return entry.get("url").or_else(|| {
            entry
                .get("eprint")
                .map(|e| format!("https://arxiv.org/abs/{e}"))
        });
    }
    entry
        .get("doi")
        .map(|doi| format!("https://doi.org/{doi}"))
        .or_else(|| entry.get("url"))
        .or_else(|| {
            paper["sources"]["proceedings"]
                .as_str()
                .or(paper["sources"]["openreview"].as_str())
                .map(str::to_owned)
        })
}
fn document_sources(
    entry: &bib::Entry,
    source: Option<&str>,
    paper: &Value,
) -> Result<Vec<String>> {
    let arxiv = if entry.cites_preprint() {
        entry
            .get("url")
            .and_then(|u| arxiv::Reference::parse(&u).ok())
    } else {
        None
    };
    let pdf = entry.get("pdf");
    let url = entry.get("url");
    // Proceedings BibTeX URLs identify the same record as the landing page,
    // whose track suffix identifies the exact downloadable paper PDF.
    let proceedings_pdf = paper["sources"]["proceedings"].as_str().and_then(|page| {
        let venue = bib::Venue::parse(page)?;
        if source.and_then(bib::Venue::parse).as_ref() == Some(&venue) {
            crate::attach::resolve(page).ok()?.pdf
        } else {
            None
        }
    });
    Ok(seq(&paper["documents"])?
        .iter()
        .filter_map(|d| {
            let s = d["source"].as_str()?;
            let reviewed = source
                .and_then(crate::openreview::forum_id)
                .is_some_and(|id| crate::openreview::forum_id(s).as_deref() == Some(id.as_str()));
            let exact = reviewed
                || source == Some(s)
                || pdf.as_deref() == Some(s)
                || url.as_deref() == Some(s)
                || proceedings_pdf.as_deref() == Some(s);
            let revision = arxiv.as_ref().is_some_and(|a| {
                arxiv::Reference::parse(s).is_ok_and(|b| a.id == b.id && a.version == b.version)
            });
            (exact || revision).then(|| s.to_owned())
        })
        .collect())
}
impl History {
    pub fn load(root: &Path, paper: &Value) -> Result<Self> {
        let path = history_path(root, paper)?;
        let mut history = Self {
            preferred: String::new(),
            records: BTreeMap::new(),
        };
        if path.exists() {
            let raw: Json = serde_yaml::from_str(&fs::read_to_string(&path)?)
                .with_context(|| format!("Cannot parse {}", path.display()))?;
            ensure!(
                raw["schema"] == 1,
                "Unsupported citation history schema in {}",
                path.display()
            );
            history.preferred = raw["preferred"]
                .as_str()
                .context("Citation history has no preferred version")?
                .into();
            for (id, record) in raw["records"]
                .as_object()
                .context("Citation history records must be a mapping")?
            {
                let body = record["bib"]
                    .as_str()
                    .context("Citation record has no BibTeX")?;
                bib::single(body, id)?;
                ensure!(
                    !id.is_empty() && slug(id) == *id,
                    "Invalid citation version ID: {id}"
                );
                let source = match &record["source"] {
                    Json::Null => None,
                    Json::String(s) => Some(s.clone()),
                    Json::Bool(_) | Json::Number(_) | Json::Array(_) | Json::Object(_) => {
                        anyhow::bail!("Citation source must be a string or null")
                    }
                };
                let sources = if let Some(values) = record["sources"].as_array() {
                    values
                        .iter()
                        .map(|s| {
                            s.as_str()
                                .map(str::to_owned)
                                .context("Citation source must be a string")
                        })
                        .collect::<Result<Vec<_>>>()?
                } else if record["sources"].is_null() {
                    source.iter().cloned().collect()
                } else {
                    anyhow::bail!("Citation sources must be an array");
                };
                let documents = record["documents"]
                    .as_array()
                    .context("Citation documents must be an array")?
                    .iter()
                    .map(|s| {
                        s.as_str()
                            .map(str::to_owned)
                            .context("Citation document source must be a string")
                    })
                    .collect::<Result<_>>()?;
                history.records.insert(
                    id.clone(),
                    Record {
                        bib: body.into(),
                        source,
                        sources,
                        documents,
                    },
                );
            }
            ensure!(
                history.records.contains_key(&history.preferred),
                "Unknown preferred citation version: {}",
                history.preferred
            );
        }
        // Legacy files migrate lazily. A hand-edited preferred citation also gets
        // its own snapshot; existing archived records are never overwritten.
        let body = fs::read_to_string(local(root, text(&paper["citation"])?)?)?;
        let entry = bib::single(&body, "preferred citation")?;
        let source = source_of(&entry, paper);
        history.preferred = history.add(&body, source.as_deref(), paper)?;
        for record in history.records.values_mut() {
            let entry = bib::single(&record.bib, "citation record")?;
            for source in document_sources(&entry, record.source.as_deref(), paper)? {
                if !record.documents.contains(&source) {
                    record.documents.push(source);
                }
            }
        }
        Ok(history)
    }
    pub fn add(&mut self, body: &str, source: Option<&str>, paper: &Value) -> Result<String> {
        let entry = bib::single(body, "citation version")?;
        let documents = document_sources(&entry, source, paper)?;
        for (id, record) in &mut self.records {
            if equivalent(body, &record.bib)? {
                if let Some(source) = source {
                    if !record.sources.iter().any(|s| s == source) {
                        record.sources.push(source.into());
                    }
                    if record.source.is_none() {
                        record.source = Some(source.into());
                    }
                }
                for s in &documents {
                    if !record.documents.contains(s) {
                        record.documents.push(s.clone());
                    }
                }
                return Ok(id.clone());
            }
        }
        let base = identity(&entry, source);
        let mut id = base.clone();
        let mut n = 2;
        while self.records.contains_key(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.records.insert(
            id.clone(),
            Record {
                bib: body.into(),
                source: source.map(str::to_owned),
                sources: source.into_iter().map(str::to_owned).collect(),
                documents,
            },
        );
        Ok(id)
    }
    pub fn absorb(&mut self, other: &History) -> Result<()> {
        for (id, incoming) in &other.records {
            let same = self.records.iter().find_map(|(key, r)| {
                equivalent(&r.bib, &incoming.bib)
                    .ok()
                    .filter(|same| *same)
                    .map(|_| key.clone())
            });
            if let Some(key) = same {
                let record = self
                    .records
                    .get_mut(&key)
                    .expect("the key was found among the records");
                for source in &incoming.sources {
                    if !record.sources.contains(source) {
                        record.sources.push(source.clone());
                    }
                }
                for source in &incoming.documents {
                    if !record.documents.contains(source) {
                        record.documents.push(source.clone());
                    }
                }
                continue;
            }
            let mut key = id.clone();
            let mut n = 2;
            while self.records.contains_key(&key) {
                key = format!("{id}-{n}");
                n += 1;
            }
            self.records.insert(key, incoming.clone());
        }
        Ok(())
    }
    pub fn render(&self) -> Result<Vec<u8>> {
        let records: BTreeMap<_, _> = self
            .records
            .iter()
            .map(|(id, r)| {
                (
                    id,
                    json!({"bib":r.bib,"source":r.source,"sources":r.sources,"documents":r.documents}),
                )
            })
            .collect();
        Ok(format!(
            "{}\n",
            serde_json::to_string_pretty(
                &json!({"schema":1,"preferred":self.preferred,"records":records})
            )?
        )
        .into_bytes())
    }
    pub fn selected(&self, version: &str) -> Result<&Record> {
        self.records.get(version).with_context(|| {
            format!(
                "Unknown citation version {version}; available: {}",
                self.records.keys().cloned().collect::<Vec<_>>().join(", ")
            )
        })
    }
}

// Atomic replacement also supports a new history file; existing modes are kept.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.exists() {
        return atomic_write(path, bytes);
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("No parent")?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)?;
    Ok(())
}
pub(crate) fn restore(path: &Path, before: Option<&[u8]>) -> Result<()> {
    match before {
        Some(bytes) => replace(path, bytes),
        None if path.exists() => fs::remove_file(path).map_err(Into::into),
        None => Ok(()),
    }
}
pub(crate) fn initialize(root: &Path, paper: &Value) -> Result<()> {
    let history = History::load(root, paper)?;
    replace(&history_path(root, paper)?, &history.render()?)
}
pub(crate) fn install(root: &Path, paper: &Value, history: &History, body: &str) -> Result<()> {
    let path = local(root, text(&paper["citation"])?)?;
    let archive = history_path(root, paper)?;
    let before = if archive.exists() {
        Some(fs::read(&archive)?)
    } else {
        None
    };
    replace(&archive, &history.render()?)?;
    if let Err(error) = atomic_write(&path, body.as_bytes()) {
        restore(&archive, before.as_deref())?;
        return Err(error);
    }
    Ok(())
}
pub(crate) fn promote(root: &Path, paper: &Value, entry: &bib::Entry, source: &str) -> Result<()> {
    let mut history = History::load(root, paper)?;
    let body = entry.render();
    history.preferred = history.add(&body, Some(source), paper)?;
    install(root, paper, &history, &body)
}
pub(crate) fn clean(root: &Path, paper: &Value) -> Result<()> {
    let citation = text(&paper["citation"])?;
    let archive = history_path(root, paper)?;
    let archive = archive
        .strip_prefix(root)?
        .to_str()
        .context("Non-UTF8 path")?;
    ensure!(
        crate::run(
            root,
            &["git", "status", "--porcelain", "--", citation, archive]
        )?
        .is_empty(),
        "{citation} or its citation history has uncommitted changes; commit or stash them first"
    );
    Ok(())
}
pub(crate) fn prefer(
    root: &Path,
    catalogue: &Value,
    id: &str,
    version: &str,
    dry: bool,
) -> Result<()> {
    let paper = paper(catalogue, id)?;
    let mut history = History::load(root, paper)?;
    let old = bib::single(
        &fs::read_to_string(local(root, text(&paper["citation"])?)?)?,
        "preferred citation",
    )?;
    let mut entry = bib::single(&history.selected(version)?.bib, version)?;
    entry.key = old.key;
    history.preferred = version.into();
    if !dry {
        clean(root, paper)?;
        install(root, paper, &history, &entry.render())?;
    }
    println!(
        "{id}: preferred citation {version}{}",
        if dry { " (preview)" } else { "" }
    );
    Ok(())
}
pub(crate) fn paper<'a>(catalogue: &'a Value, id: &str) -> Result<&'a Value> {
    let papers = map(&catalogue["papers"])?;
    crate::catalogue::require(papers, "paper", id)?;
    Ok(&papers[id])
}
pub(crate) fn list(root: &Path, catalogue: &Value, ids: Vec<String>) -> Result<()> {
    for id in crate::select(map(&catalogue["papers"])?, ids)? {
        let history = History::load(root, paper(catalogue, &id)?)?;
        for (version, r) in &history.records {
            println!(
                "{id}  {version}{}  {}",
                if *version == history.preferred {
                    " (preferred)"
                } else {
                    ""
                },
                r.source.as_deref().unwrap_or("local citation")
            );
        }
    }
    Ok(())
}
pub(crate) fn selected(root: &Path, paper: &Value, version: &str) -> Result<String> {
    let history = History::load(root, paper)?;
    let mut entry = bib::single(&history.selected(version)?.bib, version)?;
    let preferred = bib::single(
        &fs::read_to_string(local(root, text(&paper["citation"])?)?)?,
        "preferred citation",
    )?;
    entry.key = format!("{}-{version}", preferred.key);
    Ok(entry.render())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Value) {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("paper")).unwrap();
        fs::write(root.path().join("paper/citation.bib"), "@misc{p, title={Example}, eprint={2510.03511}, url={https://arxiv.org/abs/2510.03511v3}}\n").unwrap();
        let paper = serde_yaml::from_str("{citation: paper/citation.bib, documents: [{source: 'https://arxiv.org/pdf/2510.03511v3'}], sources: {}}").unwrap();
        (root, paper)
    }
    #[test]
    fn equivalent_metadata_reuses_record_and_retains_source_aliases() {
        let (root, paper) = fixture();
        let mut history = History::load(root.path(), &paper).unwrap();
        let published = "@inproceedings{p, title={Example}, booktitle={ICML}, year={2026}}";
        let first = history
            .add(published, Some("https://example.org/published"), &paper)
            .unwrap();
        let second = history
            .add(
                "@InProceedings{another, year=\"2026\", booktitle=\"ICML\", title=\"Example\"}",
                Some("https://example.org/mirror"),
                &paper,
            )
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(history.records.len(), 2);
        assert_eq!(history.records[&first].sources.len(), 2);
        assert_eq!(history.records[&first].bib, published);
        let changed = history
            .add(
                "@inproceedings{p, title={Example}, booktitle={ICML}, year={2026}, pages={1--20}}",
                Some("https://example.org/published"),
                &paper,
            )
            .unwrap();
        assert_ne!(changed, first);
        assert_eq!(history.records[&first].bib, published);
        assert_eq!(history.records.len(), 3);
    }

    #[test]
    fn neurips_bibtex_record_links_to_the_papers_exact_pdf_track() {
        let paper: Value = serde_yaml::from_str("{sources: {proceedings: 'https://proceedings.neurips.cc/paper_files/paper/2023/hash/6f6dd92b03ff9be7468a6104611c9187-Abstract-Conference.html'}, documents: [{source: 'https://proceedings.neurips.cc/paper_files/paper/2023/file/6f6dd92b03ff9be7468a6104611c9187-Paper-Conference.pdf'}]}").unwrap();
        let entry = bib::single("@inproceedings{gatr, title={Geometric Algebra Transformer}, booktitle={NeurIPS}, year={2023}}", "test").unwrap();
        let linked = document_sources(&entry, Some("https://proceedings.neurips.cc/paper_files/paper/2023/file/6f6dd92b03ff9be7468a6104611c9187-Bibtex.bib"), &paper).unwrap();
        assert_eq!(
            linked,
            [
                "https://proceedings.neurips.cc/paper_files/paper/2023/file/6f6dd92b03ff9be7468a6104611c9187-Paper-Conference.pdf"
            ]
        );
    }

    #[test]
    fn history_roundtrip_and_preferred_changes_keep_original_bytes() {
        let (root, paper) = fixture();
        let original = fs::read_to_string(root.path().join("paper/citation.bib")).unwrap();
        initialize(root.path(), &paper).unwrap();
        let published = bib::single(
            "@inproceedings{p, title={Example}, booktitle={ICML}, year={2026}}",
            "published",
        )
        .unwrap();
        promote(
            root.path(),
            &paper,
            &published,
            "https://proceedings.mlr.press/v306/islam26a.html",
        )
        .unwrap();
        let history = History::load(root.path(), &paper).unwrap();
        assert_eq!(history.preferred, "pmlr-v306-islam26a");
        assert_eq!(history.records["arxiv-2510.03511v3"].bib, original);
        assert_eq!(
            history.records["arxiv-2510.03511v3"].documents,
            ["https://arxiv.org/pdf/2510.03511v3"]
        );
    }
}
