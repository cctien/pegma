//! Select papers and documents with skim and open the chosen files or URLs.
use super::{
    local,
    locate::{self, Target, What},
    map, seq,
    show::plain as display,
    text,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde_yaml::Value;
use skim::{
    Skim, SkimItem,
    prelude::{SkimOptionsBuilder, unbounded},
};
use std::{borrow::Cow, io::IsTerminal, path::Path, process::Command, sync::Arc};

#[derive(Clone)]
struct Candidate {
    id: String,
    path: String,
    label: String,
    /// The PDF's arXiv HTML, if recorded.
    html: Option<String>,
}

impl SkimItem for Candidate {
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.label)
    }

    fn output(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.path)
    }
}

fn paper_label(id: &str, paper: &Value) -> Result<String> {
    let mut fields = vec![display(id)];
    let methods = seq(&paper["methods"])?
        .iter()
        .map(text)
        .collect::<Result<Vec<_>>>()?
        .join(" / ");
    if !methods.is_empty() && methods != id {
        fields.push(display(&methods));
    }
    fields.push(display(text(&paper["title"])?));
    if let Some(venue) = paper["venue"].as_str() {
        fields.push(display(venue));
    }
    Ok(fields.join(" | "))
}

/// Select one preferred PDF per matching work unless a version filter is explicit.
fn pdf_candidates(
    root: &Path,
    catalogue: &Value,
    what: &What,
    keep: impl Fn(&str) -> bool,
) -> Result<Vec<Candidate>> {
    let mut result = Vec::new();
    for (id, paper) in map(&catalogue["papers"])? {
        if !keep(text(id)?) {
            continue;
        }
        let preferred =
            if what.versions || what.published || what.openreview || what.arxiv.is_some() {
                None
            } else {
                crate::documents::reading_pdf(paper)?
            };
        let revision = if let Some(requested) = what.arxiv {
            Some(match requested {
                Some(n) => n.get(),
                None => seq(&paper["documents"])?
                    .iter()
                    .map(|d| crate::documents::arxiv(paper, d))
                    .collect::<Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.version)
                    .max()
                    .unwrap_or(0),
            })
        } else {
            None
        };
        for doc in seq(&paper["documents"])? {
            let path = text(&doc["path"])?;
            if !path.to_ascii_lowercase().ends_with(".pdf") {
                continue;
            }
            let reference = crate::documents::arxiv(paper, doc)?;
            let selected = if let Some(n) = revision {
                reference.as_ref().and_then(|r| r.version) == Some(n)
            } else if what.published {
                reference.is_none()
            } else if what.openreview {
                crate::update::review_source(doc).is_some()
            } else {
                what.versions || preferred.is_some_and(|d| std::ptr::eq(d, doc))
            };
            if !selected {
                continue;
            }
            ensure!(local(root, path)?.is_file(), "PDF is not a file: {path}");
            let html = doc["html"]["url"].as_str().map(str::to_owned);
            result.push(Candidate {
                id: text(id)?.into(),
                path: path.into(),
                label: format!(
                    "{} | {} | {}{}",
                    paper_label(text(id)?, paper)?,
                    display(&crate::show::version_label(doc)?),
                    display(path),
                    if html.is_some() { " | HTML" } else { "" }
                ),
                html,
            });
        }
    }
    Ok(result)
}

pub(crate) fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// The key that opens a picked PDF's arXiv HTML instead.
const HTML_KEY: &str = "alt-h";
/// Pick candidates: the status (0 picked, 1 none, 130 cancelled), the picked
/// outputs, and whether `HTML_KEY` picked them.
fn choose(
    candidates: &[Candidate],
    query: Option<&str>,
    filter: Option<&str>,
) -> Result<(i32, Vec<String>, bool)> {
    if candidates.is_empty() {
        return Ok((1, Vec::new(), false));
    }
    ensure!(
        filter.is_some() || interactive(),
        "The paper picker needs a terminal. Supply a paper term to select directly."
    );
    let html = candidates.iter().any(|c| c.html.is_some());
    // Build library options directly; shell picker defaults are not imported.
    let mut builder = SkimOptionsBuilder::default();
    builder
        .multi(false)
        .reverse(true)
        .prompt("Paper> ")
        .header(if html {
            "Enter: select PDF | Alt-H: its HTML | Esc: cancel"
        } else {
            "Enter: select | Esc: cancel"
        });
    if html {
        builder.bind(vec![format!("{HTML_KEY}:accept(html)")]);
    }
    if let Some(query) = query {
        builder.query(query);
    }
    if let Some(filter) = filter {
        builder.filter(filter);
    }
    let options = builder.build()?;
    let (sender, receiver) = unbounded();
    sender.send(
        candidates
            .iter()
            .cloned()
            .map(|item| Arc::new(item) as Arc<dyn SkimItem>)
            .collect(),
    )?;
    // Close the finite source before running skim so filter mode can finish.
    drop(sender);
    let output = Skim::run_with(options, Some(receiver))
        .map_err(|error| anyhow!("Paper picker failed: {error:#}"))?;
    if output.is_abort {
        return Ok((130, Vec::new(), false));
    }
    let by_key = matches!(
        &output.final_event,
        skim::prelude::Event::Action(skim::tui::event::Action::Accept(Some(key))) if key == "html"
    );
    let selected = output
        .selected_items
        .iter()
        .map(|item| item.item.output().into_owned())
        .collect::<Vec<_>>();
    Ok((if selected.is_empty() { 1 } else { 0 }, selected, by_key))
}

/// What `open` opens of a paper by default, as `open` in the user configuration
/// says: its PDF, or arXiv's HTML of it where that is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opening {
    Pdf,
    Html,
}
fn opening() -> Result<Opening> {
    let Some(file) = crate::store::config_file() else {
        return Ok(Opening::Pdf);
    };
    let Ok(config) = std::fs::read_to_string(&file) else {
        return Ok(Opening::Pdf);
    };
    opening_in(&config).with_context(|| format!("Invalid {}", file.display()))
}
fn opening_in(config: &str) -> Result<Opening> {
    let config: toml::Table = config.parse()?;
    match config.get("open").map(toml::Value::as_str) {
        None | Some(Some("pdf")) => Ok(Opening::Pdf),
        Some(Some("html")) => Ok(Opening::Html),
        Some(_) => anyhow::bail!("`open` is \"pdf\" or \"html\""),
    }
}

fn xdg_open(arg: &std::ffi::OsStr) -> Result<()> {
    let status = Command::new("xdg-open")
        .arg(arg)
        .status()
        .context("Cannot launch xdg-open; install xdg-utils and make it available on PATH")?;
    ensure!(status.success(), "xdg-open failed: {status}");
    Ok(())
}

/// An exact catalogue ID bypasses the picker.
/// `only` restricts the candidates displayed in the picker.
pub(crate) fn choose_paper(
    catalogue: &Value,
    only: Option<&[String]>,
    query: Option<&str>,
) -> Result<(i32, Option<String>)> {
    let papers = map(&catalogue["papers"])?;
    if let Some(q) = query.filter(|q| papers.contains_key(Value::String((*q).into()))) {
        return Ok((0, Some(q.to_owned())));
    }
    let mut candidates = Vec::new();
    for (id, paper) in papers {
        if only.is_some_and(|only| !only.iter().any(|o| Some(o.as_str()) == id.as_str())) {
            continue;
        }
        candidates.push(Candidate {
            id: text(id)?.into(),
            html: None,
            path: text(id)?.to_owned(),
            label: paper_label(text(id)?, paper)?,
        });
    }
    let (status, selected, _) = choose(&candidates, query, None)?;
    Ok((status, selected.into_iter().next()))
}

/// The page to read a paper online: venue pages before arXiv.
pub fn web_url(paper: &Value) -> Option<String> {
    let sources = paper["sources"].as_mapping()?;
    for kind in [
        "web",
        "proceedings",
        "published_version",
        "openreview",
        "arxiv",
        "paper_record",
    ] {
        if let Some(url) = sources.get(kind).and_then(Value::as_str) {
            return Some(url.to_owned());
        }
    }
    sources
        .iter()
        .filter(|(k, _)| !k.as_str().is_some_and(|k| k.starts_with("code")))
        .find_map(|(_, v)| v.as_str().map(str::to_owned))
}

/// Convert a GitHub SSH remote such as `git@github.com:o/r.git` to <https://github.com/o/r>.
pub fn browse_url(remote: &str) -> String {
    let url = remote
        .strip_prefix("git@github.com:")
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))
        .map(|path| format!("https://github.com/{path}"))
        .unwrap_or_else(|| remote.to_owned());
    url.trim_end_matches(".git").to_owned()
}

pub(super) fn open(
    root: &Path,
    store: &Path,
    catalogue: &Value,
    query: Option<String>,
    what: What,
) -> Result<i32> {
    let target = what.target();
    if let Target::Default | Target::Pdf | Target::Published = target {
        let published = target == Target::Published;
        // A term narrows the choice to the PDFs of the papers it names, so several
        // matching papers still take one pick.
        let only = match query.as_deref() {
            Some(term) => {
                let ids = locate::matches(catalogue, term)?;
                if ids.is_empty() && interactive() {
                    // Start with the typed fuzzy query. Even one PDF needs confirmation.
                    None
                } else {
                    ensure!(!ids.is_empty(), "No paper matches {term:?}");
                    Some(ids)
                }
            }
            None => None,
        };
        let mut candidates = pdf_candidates(root, catalogue, &what, |id| {
            only.as_ref().is_none_or(|o| o.iter().any(|o| o == id))
        })?;
        if candidates.is_empty() {
            eprintln!(
                "No {}PDFs{}.",
                if published { "published " } else { "" },
                only.as_ref()
                    .map(|o| format!(" for {}", o.join(", ")))
                    .unwrap_or_default()
            );
            return Ok(1);
        }
        let ids = only.clone().unwrap_or_else(|| {
            candidates
                .iter()
                .map(|item| item.id.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        });
        let notices = crate::discovery::cached(store, catalogue, &ids);
        for item in &mut candidates {
            if let Some(first) = notices.paper(&item.id).first() {
                item.label.push_str(&format!(" | {}", display(first)));
            }
        }
        let preferred = target == Target::Default && opening()? == Opening::Html;
        let (path, by_key) = if candidates.len() == 1 && only.is_some() {
            (candidates[0].path.clone(), false)
        } else {
            let (status, selected, by_key) = choose(
                &candidates,
                query.as_deref().filter(|_| only.is_none()),
                None,
            )?;
            if status != 0 {
                return Ok(status);
            }
            (
                selected.into_iter().next().context("No PDF selected")?,
                by_key,
            )
        };
        let chosen = candidates
            .iter()
            .find(|c| c.path == path)
            .context("No matching PDF")?;
        for note in notices.paper(&chosen.id) {
            eprintln!("{}: {}", display(&chosen.id), display(note));
        }
        let paper = &catalogue["papers"][&chosen.id];
        if let Some(doc) = seq(&paper["documents"])?
            .iter()
            .find(|d| d["path"].as_str() == Some(path.as_str()))
            && let Some(reference) = crate::documents::arxiv(paper, doc)?
            && let Some(version) = reference.version
        {
            let latest = crate::papers::local_version(paper, &reference.id)?;
            if version < latest {
                eprintln!(
                    "{}: opening arXiv v{version}. Local v{latest} is also available.",
                    display(&chosen.id)
                );
            }
        }
        let html = chosen.html.as_deref();
        match html {
            Some(url) if by_key || preferred => xdg_open(url.as_ref())?,
            Some(_) | None => {
                if by_key {
                    eprintln!("No HTML recorded for {path}; opening the PDF.");
                }
                xdg_open(local(root, &path)?.as_os_str())?;
            }
        }
        return Ok(0);
    }
    let (status, id) = locate::resolve(catalogue, query.as_deref())?;
    let Some(id) = id.filter(|_| status == 0) else {
        return Ok(status);
    };
    for note in crate::discovery::cached(store, catalogue, std::slice::from_ref(&id)).paper(&id) {
        eprintln!("{}: {}", display(&id), display(note));
    }
    let record = locate::record(root, catalogue, &id, false)?;
    let lines = match &what.section {
        Some(section) => vec![locate::section_url(root, &record, section)?],
        None => locate::lines(&record, target)?,
    };
    match target {
        Target::Tex => {
            let mains: Vec<_> = record["pdfs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["tex"]["main"].as_str().map(std::path::PathBuf::from))
                .collect();
            ensure!(!mains.is_empty(), "{id}'s TeX source has no main file");
            crate::edit::launch_editor(&mains)?;
        }
        Target::Code => {
            let paths: Vec<_> = lines.iter().map(std::path::PathBuf::from).collect();
            crate::edit::launch_editor(&paths)?;
        }
        // The newest revision's page.
        Target::Html => {
            if !locate::has_html(&record) {
                eprintln!(
                    "{id}: no HTML recorded for its revisions; opening arXiv's latest, if it has one"
                );
            }
            xdg_open(lines.last().context("No HTML")?.as_ref())?;
        }
        Target::Default
        | Target::Pdf
        | Target::Published
        | Target::Web
        | Target::GoogleScholar
        | Target::Repositories => {
            for url in lines {
                xdg_open(url.as_ref())?;
            }
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn web_and_code_urls() {
        let p: Value = serde_yaml::from_str(r#"{sources: {code_archive: "https://zenodo.org/x", arxiv: "https://arxiv.org/abs/1", proceedings: "https://proceedings.mlr.press/v1/a.html"}}"#).unwrap();
        assert_eq!(
            web_url(&p).unwrap(),
            "https://proceedings.mlr.press/v1/a.html"
        );
        let p: Value = serde_yaml::from_str(
            r#"{sources: {code_archive: "https://zenodo.org/x", project: "https://example.org"}}"#,
        )
        .unwrap();
        assert_eq!(web_url(&p).unwrap(), "https://example.org");
        assert_eq!(
            browse_url("git@github.com:o/r.git"),
            "https://github.com/o/r"
        );
        assert_eq!(
            browse_url("https://github.com/o/r.git"),
            "https://github.com/o/r"
        );
        let c: Value = serde_yaml::from_str("{papers: {pencil: {title: P, methods: []}}}").unwrap();
        assert_eq!(
            choose_paper(&c, None, Some("pencil")).unwrap(),
            (0, Some("pencil".into()))
        );
    }
    #[test]
    fn the_configuration_chooses_what_opens() {
        assert_eq!(opening_in("store = \"~/s\"").unwrap(), Opening::Pdf);
        assert_eq!(opening_in("open = \"pdf\"").unwrap(), Opening::Pdf);
        assert_eq!(opening_in("open = \"html\"").unwrap(), Opening::Html);
        assert!(opening_in("open = \"web\"").is_err());
        assert!(opening_in("open = 1").is_err());
    }
    #[test]
    fn only_catalogued_pdfs_are_candidates() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("paper with spaces.pdf"), "test").unwrap();
        let c: Value = serde_yaml::from_str(r#"{papers: {test: {title: 'A title', venue: 'NeurIPS 2024', methods: [TEST], documents: [{path: 'paper with spaces.pdf', version: published}, {path: figures, version: source}]}, missing: {title: Other, methods: [], documents: []}}}"#).unwrap();
        let entries = pdf_candidates(root.path(), &c, &What::default(), |_| true).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "paper with spaces.pdf");
        assert!(entries[0].label.contains("A title"));
        assert_eq!(
            choose(&entries, None, Some("nrps 24")).unwrap().1,
            vec!["paper with spaces.pdf"]
        );
        assert_eq!(display("a\tb\nc"), "a b c");
        assert_eq!(
            choose(&entries, None, Some("title")).unwrap(),
            (0, vec!["paper with spaces.pdf".into()], false)
        );
    }
    #[test]
    fn fuzzy_filter_selects_by_title_method_and_path() {
        let entries = vec![
            Candidate {
                id: String::new(),
                html: None,
                path: "papers/fakeedge/published.pdf".into(),
                label: "FakeEdge | Dataset Shift | published | papers/fakeedge/published.pdf"
                    .into(),
            },
            Candidate {
                id: String::new(),
                html: Some("https://arxiv.org/html/2602.01553v3".into()),
                path: "papers/pencil/preprint-v3.pdf".into(),
                label: "PENCIL | Plain Transformers | arXiv v3 | papers/pencil/preprint-v3.pdf"
                    .into(),
            },
        ];
        for (query, expected) in [("dtst shft", 0), ("pncl", 1), ("preprint-v3", 1)] {
            let (status, selected, _) = choose(&entries, None, Some(query)).unwrap();
            assert_eq!(status, 0);
            assert_eq!(selected, vec![entries[expected].path.clone()]);
        }
        assert_eq!(
            choose(&entries, None, Some("no-such-paper-zzzzz")).unwrap(),
            (1, vec![], false)
        );
        assert_eq!(choose(&[], None, Some("")).unwrap(), (1, vec![], false));
        let (status, mut selected, _) = choose(&entries, None, Some("")).unwrap();
        selected.sort();
        assert_eq!(status, 0);
        assert_eq!(
            selected,
            entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            choose(&entries, None, Some("'fakeedge 'published")).unwrap(),
            (0, vec![entries[0].path.clone()], false)
        );
    }
}
