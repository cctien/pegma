//! Resolve papers and select local paths and browser links for reading commands.
use crate::{documents, map, picker, seq, text};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_json::json;
use serde_yaml::Value;
use std::{io::Write, path::Path};

/// What to open.
#[derive(Args, Clone, Debug, Default)]
pub struct What {
    /// Choose among all local PDF versions.
    #[arg(long, group = "what", conflicts_with = "web")]
    pub versions: bool,
    /// Open the newest local arXiv PDF or a specific revision number.
    #[arg(long, group = "what", conflicts_with = "web", num_args = 0..=1, value_name = "N", add = ArgValueCandidates::new(crate::complete::revisions))]
    pub arxiv: Option<Option<std::num::NonZeroU32>>,
    /// Only local OpenReview PDFs.
    #[arg(long, group = "what", conflicts_with = "web")]
    pub openreview: bool,
    /// The preferred PDF, even when HTML is configured.
    #[arg(long, group = "what")]
    pub pdf: bool,
    /// Only its published (non-arXiv) PDFs.
    #[arg(long, group = "what")]
    pub published: bool,
    /// Its linked code.
    #[arg(long, group = "what")]
    pub code: bool,
    /// Edit the main files of its extracted TeX sources.
    #[arg(long, group = "what")]
    pub tex: bool,
    /// Open its arXiv HTML in the browser.
    #[arg(long, group = "what")]
    pub html: bool,
    /// With --html, the section whose number or title starts with this text, as
    /// `3.2` or `method`, which the saved HTML names.
    #[arg(long, requires = "html", value_name = "TEXT", add = ArgValueCandidates::new(crate::complete::sections))]
    pub section: Option<String>,
    /// Online instead of local: the paper's web page, or with --code its repositories.
    #[arg(long, conflicts_with_all = ["pdf", "published", "tex", "html"])]
    pub web: bool,
    /// Search Google Scholar for the paper's quoted title.
    #[arg(long, group = "what", conflicts_with = "web")]
    pub google_scholar: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The command's default: `paths` prints directories, `open` opens a PDF.
    Default,
    Pdf,
    Published,
    Code,
    Tex,
    Html,
    Web,
    GoogleScholar,
    Repositories,
}
impl What {
    pub fn target(&self) -> Target {
        match self {
            What {
                code: true,
                web: true,
                ..
            } => Target::Repositories,
            What {
                google_scholar: true,
                ..
            } => Target::GoogleScholar,
            What { web: true, .. } => Target::Web,
            What { pdf: true, .. }
            | What { versions: true, .. }
            | What { arxiv: Some(_), .. }
            | What {
                openreview: true, ..
            } => Target::Pdf,
            What {
                published: true, ..
            } => Target::Published,
            What { code: true, .. } => Target::Code,
            What { tex: true, .. } => Target::Tex,
            What { html: true, .. } => Target::Html,
            _ => Target::Default,
        }
    }
}

#[derive(Args)]
struct Output {
    /// Paper ID, method name, or text matching one paper. Omit to open the picker.
    #[arg(add = ArgValueCandidates::new(crate::complete::papers))]
    term: Option<String>,
    /// Print bare locations terminated by NUL.
    #[arg(long = "null", conflicts_with = "json")]
    nul: bool,
    /// Print the result as JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct Paths {
    #[command(flatten)]
    output: Output,
    /// Print paths relative to the collection root.
    #[arg(long)]
    relative: bool,
    /// PDF files.
    #[arg(long, group = "local")]
    pdf: bool,
    /// Only published (non-arXiv) PDFs.
    #[arg(long, group = "local")]
    published: bool,
    /// Linked code directories.
    #[arg(long, group = "local")]
    code: bool,
    /// Extracted TeX source directories.
    #[arg(long, group = "local")]
    tex: bool,
}

#[derive(Args)]
pub struct Links {
    #[command(flatten)]
    output: Output,
    /// Preferred web page for the paper.
    #[arg(long, group = "online")]
    paper: bool,
    /// Linked repositories.
    #[arg(long, group = "online")]
    code: bool,
    /// Search Google Scholar for the quoted title.
    #[arg(long, group = "online")]
    google_scholar: bool,
    /// arXiv HTML pages.
    #[arg(long, group = "online")]
    html: bool,
    /// With --html, find a section by number or title prefix in the saved HTML.
    #[arg(long, requires = "html", value_name = "TEXT", add = ArgValueCandidates::new(crate::complete::sections))]
    section: Option<String>,
    /// Online PDF downloads, preserving arXiv revisions.
    #[arg(long, group = "online")]
    pdf: bool,
    /// arXiv abstract page.
    #[arg(long, group = "online")]
    arxiv: bool,
    /// Publisher DOI link.
    #[arg(long, group = "online")]
    doi: bool,
}

/// Papers a term names: an exact ID, else an exact method, else text in IDs,
/// titles and methods (all case-insensitive).
pub(crate) fn matches(catalogue: &Value, term: &str) -> Result<Vec<String>> {
    let papers = map(&catalogue["papers"])?;
    if papers.contains_key(Value::String(term.into())) {
        return Ok(vec![term.into()]);
    }
    let term = term.to_lowercase();
    let (mut methods, mut texts) = (Vec::new(), Vec::new());
    for (id, paper) in papers {
        let id = text(id)?;
        let names = seq(&paper["methods"])?
            .iter()
            .map(|m| text(m).map(str::to_lowercase))
            .collect::<Result<Vec<_>>>()?;
        if names.contains(&term) {
            methods.push(id.to_owned());
        } else if id.to_lowercase().contains(&term)
            || text(&paper["title"])?.to_lowercase().contains(&term)
            || names.iter().any(|m| m.contains(&term))
        {
            texts.push(id.to_owned());
        }
    }
    Ok(if methods.is_empty() { texts } else { methods })
}

/// The one paper a term names; several start the picker at a terminal and fail
/// elsewhere (status 2). A cancelled picker returns status 130.
pub(crate) fn resolve(catalogue: &Value, term: Option<&str>) -> Result<(i32, Option<String>)> {
    let Some(term) = term else {
        return picker::choose_paper(catalogue, None, None);
    };
    resolve_term(catalogue, term, picker::interactive())
}

/// Pick an ID with no term, or require an unambiguous match for an explicit term.
pub(crate) fn resolve_id(catalogue: &Value, term: Option<&str>) -> Result<(i32, Option<String>)> {
    match term {
        Some(term) => resolve_term(catalogue, term, false),
        None => resolve(catalogue, None),
    }
}

fn resolve_term(
    catalogue: &Value,
    term: &str,
    allow_picker: bool,
) -> Result<(i32, Option<String>)> {
    let found = matches(catalogue, term)?;
    match found.as_slice() {
        [] if allow_picker => picker::choose_paper(catalogue, None, Some(term)),
        [] => bail!(
            "No paper matches {term:?}{}",
            crate::catalogue::suggest(map(&catalogue["papers"])?, term)
        ),
        [id] => Ok((0, Some(id.clone()))),
        _ if allow_picker => picker::choose_paper(catalogue, Some(&found), Some(term)),
        _ => {
            eprintln!("{term:?} matches several papers; name one:");
            for id in &found {
                eprintln!("  {id}  {}", text(&catalogue["papers"][id]["title"])?);
            }
            Ok((2, None))
        }
    }
}

/// Everything about a paper, with its paths resolved (absolute unless `relative`):
/// what `show --json` prints and `paths` draws from.
pub fn record(
    root: &Path,
    catalogue: &Value,
    id: &str,
    relative: bool,
) -> Result<serde_json::Value> {
    let papers = map(&catalogue["papers"])?;
    crate::catalogue::require(papers, "paper", id)?;
    let paper = &papers[id];
    let path = |file: &Value| -> Result<String> {
        let file = text(file)?;
        Ok(if relative {
            file.to_owned()
        } else {
            root.join(file)
                .to_str()
                .context("Non-UTF8 path")?
                .to_owned()
        })
    };
    let mut pdfs = Vec::new();
    for doc in seq(&paper["documents"])? {
        if !text(&doc["path"])?.to_ascii_lowercase().ends_with(".pdf") {
            continue;
        }
        let mut entry = json!({"path": path(&doc["path"])?, "version": doc["version"].as_str()});
        if let Some(directory) = doc["tex_source"]["path"].as_str() {
            // A source missing from disk still has its path; only its main file is unknown.
            let on_disk = root.join(directory);
            let main = on_disk
                .is_dir()
                .then(|| crate::tex::main(&on_disk))
                .transpose()?
                .flatten()
                .map(|main| path(&Value::String(format!("{directory}/{}", main.display()))))
                .transpose()?;
            entry["tex"] = json!({"directory": path(&doc["tex_source"]["path"])?, "main": main});
        }
        if let Some(url) = doc["html"]["url"].as_str() {
            let markdown = doc["html"]["path"]
                .as_str()
                .map(|p| path(&Value::String(p.into())));
            entry["html"] = json!({"url": url, "path": markdown.transpose()?});
        }
        if let Some(reference) = documents::arxiv(paper, doc)? {
            entry["arxiv"] = reference.identifier().into();
        } else if let Some(venue) = doc["venue"].as_str() {
            entry["venue"] = venue.into();
        }
        pdfs.push(entry);
    }
    let mut code: Vec<serde_json::Value> = Vec::new();
    for link in seq(&paper["implementations"])? {
        let repo_id = text(&link["repository"])?;
        let repo = map(&catalogue["repositories"])?
            .get(Value::String(repo_id.into()))
            .with_context(|| format!("Unknown repository: {repo_id}"))?;
        if code.iter().any(|c| c["id"] == repo_id) {
            continue;
        }
        code.push(json!({
            "id": repo_id,
            "role": link["role"].as_str(),
            "path": path(&repo["path"])?,
            "url": picker::browse_url(text(&repo["url"])?),
        }));
    }
    let mut related = Vec::new();
    for other in seq(&paper["related"])? {
        let other = text(other)?;
        related.push(json!({"id": other, "title": catalogue["papers"][other]["title"].as_str()}));
    }
    Ok(json!({
        "id": id,
        "title": text(&paper["title"])?,
        "methods": serde_json::to_value(&paper["methods"])?,
        "venue": paper["venue"].as_str(),
        "web": picker::web_url(paper),
        "directory": path(&paper["directory"])?,
        "abstract": paper["abstract"].as_str(),
        "citation": path(&paper["citation"])?,
        "pdfs": pdfs,
        "code": code,
        "related": related,
        "sources": serde_json::to_value(&paper["sources"])?,
        "arxiv": crate::paper_id(paper),
        "record": serde_json::to_value(paper)?,
    }))
}

/// Whether any of a paper's revisions has recorded arXiv HTML.
pub fn has_html(record: &serde_json::Value) -> bool {
    record["pdfs"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|e| e["html"]["url"].is_string())
}

/// The locations for a target, or what the paper lacks.
pub fn lines(record: &serde_json::Value, target: Target) -> Result<Vec<String>> {
    let each = |list: &str, field: &str, only_published: bool| -> Vec<String> {
        record[list]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| !only_published || e["arxiv"].is_null())
            .filter_map(|e| e[field].as_str().map(str::to_owned))
            .collect()
    };
    let one = |field: &str| {
        record[field]
            .as_str()
            .map(str::to_owned)
            .into_iter()
            .collect()
    };
    let (lines, what): (Vec<String>, &str) = match target {
        Target::Default => {
            let mut lines: Vec<String> = one("directory");
            lines.extend(each("code", "path", false));
            (lines, "directory")
        }
        Target::Pdf => (each("pdfs", "path", false), "PDFs"),
        Target::Published => (each("pdfs", "path", true), "published PDFs"),
        Target::Code => (each("code", "path", false), "linked code"),
        Target::Tex => (
            record["pdfs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["tex"]["directory"].as_str().map(str::to_owned))
                .collect(),
            "TeX source",
        ),
        // Without recorded HTML, arXiv's page for its latest revision, if any.
        Target::Html => {
            let recorded: Vec<_> = html_revisions(record)
                .into_iter()
                .filter_map(|e| e["html"]["url"].as_str().map(str::to_owned))
                .collect();
            let latest = record["arxiv"]
                .as_str()
                .filter(|_| recorded.is_empty())
                .map(crate::urls::latest_html);
            (recorded.into_iter().chain(latest).collect(), "arXiv HTML")
        }
        Target::GoogleScholar => {
            let title = record["title"].as_str().context("Missing paper title")?;
            return Ok(vec![crate::urls::google_scholar(title)?]);
        }
        Target::Web => (one("web"), "web page"),
        Target::Repositories => (each("code", "url", false), "linked code"),
    };
    ensure!(
        !lines.is_empty(),
        "{} has no {what}",
        record["id"].as_str().unwrap_or_default()
    );
    Ok(lines)
}

/// The heading `wanted` names among `labels` ("3.2 Method"): the first that
/// starts with it, else the first that contains it, ignoring case.
pub fn named(labels: &[String], wanted: &str) -> Option<usize> {
    let wanted = wanted.trim().to_lowercase();
    let labels: Vec<String> = labels.iter().map(|l| l.to_lowercase()).collect();
    labels
        .iter()
        .position(|label| label.starts_with(&wanted))
        .or_else(|| labels.iter().position(|label| label.contains(&wanted)))
}
/// The anchor on the page of the section of `markdown`, saved arXiv HTML, that
/// `wanted` names.
pub fn section_anchor(markdown: &str, wanted: &str) -> Option<String> {
    let (labels, anchors): (Vec<String>, Vec<String>) =
        crate::search::markdown_headings(markdown.lines())
            .into_iter()
            .filter_map(|(_, _, heading)| {
                let (label, anchor) = crate::html::anchor(&heading);
                Some((label.to_owned(), anchor?.to_owned()))
            })
            .unzip();
    named(&labels, wanted).map(|at| anchors[at].clone())
}
fn html_revisions(record: &serde_json::Value) -> Vec<&serde_json::Value> {
    let mut docs = record["pdfs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["html"]["url"].is_string())
        .collect::<Vec<_>>();
    docs.sort_by_key(|doc| {
        doc["arxiv"]
            .as_str()
            .and_then(|id| id.rsplit_once('v'))
            .and_then(|(_, v)| v.parse::<u32>().ok())
            .unwrap_or_default()
    });
    docs
}
/// The arXiv HTML URL of a section, from the newest revision whose HTML is saved.
pub fn section_url(root: &Path, record: &serde_json::Value, section: &str) -> Result<String> {
    let id = record["id"].as_str().unwrap_or_default();
    let html = html_revisions(record)
        .into_iter()
        .rev()
        .find_map(|e| Some((e["html"]["url"].as_str()?, e["html"]["path"].as_str()?)));
    let (url, path) = html.with_context(|| {
        format!("{id} has no saved arXiv HTML to find sections in; `pegma sources {id}` fetches it")
    })?;
    let markdown =
        std::fs::read_to_string(root.join(path)).with_context(|| format!("Cannot read {path}"))?;
    let anchor = section_anchor(&markdown, section)
        .with_context(|| format!("No section of {id} is named {section:?}"))?;
    Ok(format!("{url}#{anchor}"))
}

pub fn paths(root: &Path, catalogue: &Value, args: Paths) -> Result<i32> {
    let (status, id) = resolve(catalogue, args.output.term.as_deref())?;
    let Some(id) = id.filter(|_| status == 0) else {
        return Ok(status);
    };
    let target = if args.pdf {
        Target::Pdf
    } else if args.published {
        Target::Published
    } else if args.code {
        Target::Code
    } else if args.tex {
        Target::Tex
    } else {
        Target::Default
    };
    let record = record(root, catalogue, &id, args.relative)?;
    args.output.print(&id, lines(&record, target))
}

pub fn links(root: &Path, catalogue: &Value, args: Links) -> Result<i32> {
    let (status, id) = resolve(catalogue, args.output.term.as_deref())?;
    let Some(id) = id.filter(|_| status == 0) else {
        return Ok(status);
    };
    let paper = &catalogue["papers"][&id];
    if args.pdf || args.doi || args.arxiv {
        let urls = if args.pdf {
            crate::urls::pdfs(paper)?
        } else {
            crate::urls::identifiers(paper, args.arxiv)
        };
        let what = if args.pdf {
            "online PDF"
        } else if args.arxiv {
            "arXiv page"
        } else {
            "publisher DOI"
        };
        let found = (!urls.is_empty())
            .then_some(urls)
            .with_context(|| format!("{id} has no {what}"));
        return args.output.print(&id, found);
    }
    let target = if args.paper {
        Target::Web
    } else if args.code {
        Target::Repositories
    } else if args.google_scholar {
        Target::GoogleScholar
    } else if args.html {
        Target::Html
    } else {
        return crate::urls::print(catalogue, &id, args.output.json, args.output.nul);
    };
    let record = record(root, catalogue, &id, false)?;
    let found = match &args.section {
        Some(section) => section_url(root, &record, section).map(|url| vec![url]),
        None => lines(&record, target),
    };
    let found = found.and_then(|urls| {
        ensure!(
            urls.iter().all(|url| crate::urls::web_url(url).is_some()),
            "{id} has an invalid web link"
        );
        Ok(urls)
    });
    if found.is_ok() && target == Target::Html && !has_html(&record) {
        eprintln!(
            "{id}: no HTML recorded for its revisions; this is arXiv's latest, if it has one"
        );
    }
    args.output.print(&id, found)
}

impl Output {
    fn print(&self, id: &str, found: Result<Vec<String>>) -> Result<i32> {
        let lines = match found {
            Ok(lines) => lines,
            Err(error) => {
                eprintln!("{error}");
                return Ok(1);
            }
        };
        let mut out = std::io::stdout().lock();
        if self.json {
            serde_json::to_writer_pretty(&mut out, &json!({ "id": id, "locations": lines }))?;
            out.write_all(b"\n")?;
        } else {
            for line in lines {
                out.write_all(line.as_bytes())?;
                out.write_all(if self.nul { b"\0" } else { b"\n" })?;
            }
        }
        out.flush()?;
        Ok(0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terms_match_ids_then_methods_then_text() {
        let c: Value = serde_yaml::from_str(
            "{papers: {
              mplp: {title: Pure Message Passing, methods: [MPLP, MPLP+]},
              sketch: {title: Subgraph Sketching, methods: [BUDDY, ELPH]},
              buddy-v2: {title: Message Passing Again, methods: []}}}",
        )
        .unwrap();
        let m = |t| matches(&c, t).unwrap();
        assert_eq!(m("mplp"), ["mplp"]);
        // An exact method wins over an ID that merely contains the term.
        assert_eq!(m("buddy"), ["sketch"]);
        assert_eq!(m("mplp+"), ["mplp"]);
        assert_eq!(m("sketching"), ["sketch"]);
        assert_eq!(m("message passing"), ["mplp", "buddy-v2"]);
        assert!(m("nothing").is_empty());
    }
    #[test]
    fn targets_select_lines_from_the_record() {
        let c: Value = serde_yaml::from_str(
            r#"{repositories: {R: {path: code/R, url: "git@github.com:o/r.git"}},
              papers: {p: {title: T, methods: [], directory: papers/p,
                citation: papers/p/citation.bib, sources: {arxiv: "https://arxiv.org/abs/2305.17310"},
                documents: [{path: papers/p/pre.pdf, version: v1, arxiv: {id: "2305.17310", version: 1}},
                            {path: papers/p/pub.pdf, version: ICML, venue: ICML 2023}],
                implementations: [{repository: R, role: official}, {repository: R, role: reference}],
                related: []}}}"#,
        )
        .unwrap();
        let r = record(Path::new("/c"), &c, "p", true).unwrap();
        let l = |t| lines(&r, t).unwrap();
        assert_eq!(l(Target::Default), ["papers/p", "code/R"]);
        assert_eq!(l(Target::Pdf), ["papers/p/pre.pdf", "papers/p/pub.pdf"]);
        assert_eq!(l(Target::Published), ["papers/p/pub.pdf"]);
        assert_eq!(l(Target::Web), ["https://arxiv.org/abs/2305.17310"]);
        assert_eq!(l(Target::Repositories), ["https://github.com/o/r"]);
        assert_eq!(r["pdfs"][1]["venue"], "ICML 2023");
        let absolute = record(Path::new("/c"), &c, "p", false).unwrap();
        assert_eq!(absolute["directory"], "/c/papers/p");
        assert!(lines(&r, Target::Tex).is_err());
        // Without recorded HTML, arXiv's latest page.
        assert_eq!(l(Target::Html), ["https://arxiv.org/html/2305.17310"]);
        assert!(!has_html(&r));
    }
    #[test]
    fn sections_are_named_by_number_or_title() {
        let markdown = "# Title\n\n## 1 Introduction {#S1}\n\n## 3 Method {#S3}\n\n### 3.2 Constant keys {#S3.SS2}\n\n```\n## 4 Not {#X}\n```\n## A Proofs {#A1}\n";
        let anchor = |wanted| section_anchor(markdown, wanted);
        assert_eq!(anchor("3.2").as_deref(), Some("S3.SS2"));
        assert_eq!(anchor("3").as_deref(), Some("S3"));
        assert_eq!(anchor("method").as_deref(), Some("S3"));
        assert_eq!(anchor("KEYS").as_deref(), Some("S3.SS2"));
        assert_eq!(anchor("a proofs").as_deref(), Some("A1"));
        assert_eq!(anchor("4"), None);
        assert_eq!(anchor("title"), None);
    }
    #[test]
    fn tex_sources_resolve_with_their_main_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("papers/p/source/arxiv-2305.17310v1");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("paper.tex"), "\\documentclass{article}\n").unwrap();
        let c: Value = serde_yaml::from_str(
            r#"{repositories: {}, papers: {p: {title: T, methods: [], directory: papers/p,
                citation: papers/p/citation.bib, sources: {},
                documents: [{path: papers/p/pre.pdf, version: v1, arxiv: {id: "2305.17310", version: 1},
                  tex_source: {path: papers/p/source/arxiv-2305.17310v1}},
                  {path: papers/p/old.pdf, version: v0, tex_source: {path: papers/p/source/gone}}],
                implementations: [], related: []}}}"#,
        )
        .unwrap();
        let r = record(dir.path(), &c, "p", true).unwrap();
        assert_eq!(
            r["pdfs"][0]["tex"],
            json!({"directory": "papers/p/source/arxiv-2305.17310v1",
                   "main": "papers/p/source/arxiv-2305.17310v1/paper.tex"})
        );
        assert!(r["pdfs"][1]["tex"]["main"].is_null());
        assert_eq!(
            lines(&r, Target::Tex).unwrap(),
            ["papers/p/source/arxiv-2305.17310v1", "papers/p/source/gone"]
        );
    }
}
