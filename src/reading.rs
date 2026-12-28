//! `text`: a paper's text from the best source it has, the Markdown of its arXiv
//! HTML, else its TeX source spliced into one document, else its PDF's extracted
//! text, whole, one section or a page range, or as an outline. `grep --text`
//! searches the same source.
use crate::{documents, locate, map, seq, tex, text};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_json::json;
use serde_yaml::Value;
use std::{
    io::{IsTerminal, Write},
    path::Path,
    process::{Command, Stdio},
};

#[derive(Args)]
pub struct Text {
    /// Paper ID, method name, or text matching one paper; omitted opens the picker.
    #[arg(add = ArgValueCandidates::new(crate::complete::papers))]
    pub term: Option<String>,
    /// Read the saved arXiv HTML.
    #[arg(long, group = "source")]
    pub html: bool,
    /// Read the TeX source, from its main file.
    #[arg(long, group = "source")]
    pub tex: bool,
    /// Read a PDF's text: the paper's published PDF, else its newest arXiv
    /// revision, or the catalogued PDF at PATH.
    #[arg(long, group = "source", value_name = "PATH", num_args = 0..=1, add = ArgValueCandidates::new(crate::complete::pdfs))]
    pub pdf: Option<Option<String>>,
    /// Only the section whose number or label starts with TEXT, else whose title
    /// contains it, ignoring case.
    #[arg(long, value_name = "TEXT", conflicts_with = "page", add = ArgValueCandidates::new(crate::complete::sections))]
    pub section: Option<String>,
    /// Only these pages of the PDF: `4`, `3-5` or `[3, 5]`.
    #[arg(long, value_name = "PAGES", value_parser = pages)]
    pub page: Option<(usize, usize)>,
    /// List the headings instead (for a PDF, each page's first line).
    #[arg(long, conflicts_with_all = ["section", "page"])]
    pub outline: bool,
    /// With TeX, keep what is not typeset: comments, `comment` environments and
    /// `\iffalse` blocks.
    #[arg(long)]
    pub comments: bool,
    /// Print as JSON, with paths resolved.
    #[arg(long)]
    pub json: bool,
}

/// A page range, `4`, `3-5` or `[3, 5]`, both ends included.
fn pages(range: &str) -> Result<(usize, usize), String> {
    let inner = range.trim().trim_start_matches('[').trim_end_matches(']');
    let (first, last) = inner
        .split_once([',', '-'])
        .map_or((inner, inner), |(a, b)| (a, b));
    let number = |n: &str| n.trim().parse::<usize>().ok().filter(|n| *n > 0);
    match (number(first), number(last)) {
        (Some(first), Some(last)) if first <= last => Ok((first, last)),
        _ => Err(format!(
            "{range:?} is not a page or a range of pages, such as 4, 3-5 or [3, 5]"
        )),
    }
}

/// Where a paper's text is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Saved arXiv HTML: its Markdown, and the page.
    Html {
        path: String,
        url: String,
    },
    /// An extracted TeX source's directory, and the arXiv HTML if any.
    Tex {
        directory: String,
        url: Option<String>,
    },
    Pdf {
        path: String,
    },
}
impl Source {
    fn kind(&self) -> &'static str {
        match self {
            Self::Html { .. } => "html",
            Self::Tex { .. } => "tex",
            Self::Pdf { .. } => "pdf",
        }
    }
}

/// A paper's arXiv revisions, oldest first.
fn revisions(paper: &Value) -> Result<Vec<&Value>> {
    let mut found = seq(&paper["documents"])?
        .iter()
        .map(|d| {
            Ok(documents::arxiv(paper, d)?
                .and_then(|r| r.version)
                .map(|v| (v, d)))
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    found.sort_by_key(|(v, _)| *v);
    Ok(found.into_iter().map(|(_, d)| d).collect())
}
pub(crate) fn html(paper: &Value) -> Result<Option<Source>> {
    Ok(revisions(paper)?.into_iter().rev().find_map(|d| {
        Some(Source::Html {
            path: d["html"]["path"].as_str()?.to_owned(),
            url: d["html"]["url"].as_str()?.to_owned(),
        })
    }))
}
/// The newest TeX source with a main file.
fn tex_source(root: &Path, paper: &Value) -> Result<Option<Source>> {
    for d in revisions(paper)?.into_iter().rev() {
        let Some(directory) = d["tex_source"]["path"].as_str() else {
            continue;
        };
        let on_disk = root.join(directory);
        if on_disk.is_dir() && tex::main(&on_disk)?.is_some() {
            return Ok(Some(Source::Tex {
                directory: directory.to_owned(),
                url: d["html"]["url"].as_str().map(str::to_owned),
            }));
        }
    }
    Ok(None)
}
fn pdf(paper: &Value) -> Result<Option<Source>> {
    Ok(documents::reading_pdf(paper)?.map(|d| Source::Pdf {
        path: text(&d["path"]).unwrap_or_default().to_owned(),
    }))
}
/// The best source of a paper's text: its saved HTML, else its TeX, else its PDF.
pub fn best(root: &Path, paper: &Value) -> Result<Option<Source>> {
    Ok(match html(paper)? {
        Some(source) => Some(source),
        None => match tex_source(root, paper)? {
            Some(source) => Some(source),
            None => pdf(paper)?,
        },
    })
}
/// The source `args` asks for.
fn chosen(root: &Path, id: &str, paper: &Value, args: &Text) -> Result<Source> {
    if args.html {
        return html(paper)?.with_context(|| {
            format!("{id} has no saved arXiv HTML; `pegma sources {id}` fetches it if arXiv has it")
        });
    }
    if args.tex {
        return tex_source(root, paper)?
            .with_context(|| format!("{id} has no TeX source with a main file"));
    }
    match &args.pdf {
        Some(Some(path)) => {
            let path = Path::new(path);
            let path = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
            ensure!(
                seq(&paper["documents"])?
                    .iter()
                    .any(|d| d["path"].as_str() == Some(&*path)),
                "{path} is not one of {id}'s documents"
            );
            return Ok(Source::Pdf {
                path: path.into_owned(),
            });
        }
        Some(None) => return pdf(paper)?.with_context(|| format!("{id} has no PDF")),
        None if args.page.is_some() => {
            return pdf(paper)?.with_context(|| format!("{id} has no PDF to read pages of"));
        }
        None => {}
    }
    best(root, paper)?
        .with_context(|| format!("{id} has no text: no arXiv HTML, TeX source or PDF"))
}

/// A line of a paper's text, and where it comes from.
#[derive(Debug)]
struct Entry {
    text: String,
    /// For TeX, its file and line there.
    file: Option<(String, usize)>,
    /// For a PDF, its page.
    page: Option<usize>,
}
/// A heading of the text.
#[derive(Debug)]
struct Head {
    /// Into the entries.
    index: usize,
    level: usize,
    label: String,
    /// For HTML, its anchor on the page.
    anchor: Option<String>,
}
/// A paper's text as lines, with its headings.
struct Document {
    entries: Vec<Entry>,
    heads: Vec<Head>,
}

fn read(root: &Path, store: &Path, source: &Source, comments: bool) -> Result<Document> {
    match source {
        Source::Html { path, .. } => {
            let markdown = std::fs::read_to_string(root.join(path))
                .with_context(|| format!("Cannot read {path}"))?;
            let heads = crate::search::markdown_headings(markdown.lines())
                .into_iter()
                .map(|(index, level, heading)| {
                    let (label, anchor) = crate::html::anchor(&heading);
                    Head {
                        index,
                        level,
                        label: label.to_owned(),
                        anchor: anchor.map(str::to_owned),
                    }
                })
                .collect();
            let entries = markdown
                .lines()
                .map(|line| Entry {
                    text: line.to_owned(),
                    file: None,
                    page: None,
                })
                .collect();
            Ok(Document { entries, heads })
        }
        Source::Tex { directory, .. } => {
            let outline = tex::Outline::of(&root.join(directory))?
                .with_context(|| format!("{directory} has no main file"))?;
            let heads = outline
                .headings
                .iter()
                .map(|h| Head {
                    index: h.index,
                    level: h.level,
                    label: h.label(),
                    anchor: None,
                })
                .collect();
            let entries = outline
                .lines
                .into_iter()
                .map(|line| Entry {
                    // A line wholly left out by TeX is dropped below.
                    text: if comments { line.text } else { line.live },
                    file: Some((line.file.display().to_string(), line.number)),
                    page: None,
                })
                .collect();
            Ok(Document { entries, heads })
        }
        Source::Pdf { path } => {
            let text = crate::pdftext::texts(root, store, std::slice::from_ref(path))?
                .into_iter()
                .next()
                .flatten()
                .with_context(|| format!("No text could be extracted from {path}"))?;
            let body = std::fs::read_to_string(&text)?;
            let entries = crate::pdftext::pages(&body)
                .into_iter()
                .map(|(page, line)| Entry {
                    text: line.to_owned(),
                    file: None,
                    page: Some(page),
                })
                .collect();
            Ok(Document {
                entries,
                heads: Vec::new(),
            })
        }
    }
}

/// The lines of `entries` from the heading `wanted` names to the next heading at
/// its level or above.
fn section<'a>(document: &'a Document, wanted: &str) -> Result<(&'a Head, &'a [Entry])> {
    let labels: Vec<String> = document.heads.iter().map(|h| h.label.clone()).collect();
    let at = locate::named(&labels, wanted)
        .with_context(|| format!("No section is named {wanted:?}; `--outline` lists them"))?;
    let head = &document.heads[at];
    let end = document.heads[at + 1..]
        .iter()
        .find(|h| h.level <= head.level)
        .map_or(document.entries.len(), |h| h.index);
    Ok((head, &document.entries[head.index..end]))
}

/// The text of `entries` as printed: TeX with a `% file:line` comment where the
/// file changes and without lines TeX leaves out, a PDF with a line opening each
/// page; blank lines collapsed.
fn render<'a>(entries: impl IntoIterator<Item = &'a Entry>, source: &Source) -> String {
    let mut out = String::new();
    let mut file: Option<&str> = None;
    let mut page = None;
    let mut blank = true;
    for entry in entries {
        if let Some((name, number)) = &entry.file {
            if file != Some(name) {
                out.push_str(&format!("% {name}:{number}\n"));
                file = Some(name);
                blank = false;
            }
            if entry.text.trim().is_empty() && !matches!(source, Source::Html { .. }) {
                if !blank {
                    out.push('\n');
                }
                blank = true;
                continue;
            }
        }
        if entry.page.is_some() && entry.page != page {
            page = entry.page;
            out.push_str(&format!(
                "{}=== page {} ===\n",
                if blank { "" } else { "\n" },
                page.unwrap_or_default()
            ));
            blank = true;
        }
        let empty = entry.text.trim().is_empty();
        if empty && blank {
            continue;
        }
        out.push_str(&entry.text);
        out.push('\n');
        blank = empty;
    }
    out
}

/// The outline: headings, or for a PDF each page's first line.
fn outline(document: &Document) -> Vec<serde_json::Value> {
    if document.heads.is_empty() && document.entries.iter().any(|e| e.page.is_some()) {
        let mut seen = None;
        return document
            .entries
            .iter()
            .filter(|e| !e.text.trim().is_empty())
            .filter(|e| {
                let first = e.page != seen;
                seen = e.page;
                first
            })
            .map(|e| json!({"page": e.page, "label": e.text.trim()}))
            .collect();
    }
    document
        .heads
        .iter()
        .map(|h| {
            let entry = &document.entries[h.index];
            json!({
                "level": h.level,
                "label": h.label,
                "anchor": h.anchor,
                "file": entry.file.as_ref().map(|(f, _)| f),
                "line": entry.file.as_ref().map_or(h.index + 1, |(_, n)| *n),
            })
        })
        .collect()
}

/// Print through `$PAGER` (`less -FRX` if unset) on a terminal, else as is.
fn page_out(output: &str) -> Result<()> {
    let stdout = std::io::stdout();
    let pager = std::env::var("PAGER").unwrap_or_else(|_| "less -FRX".into());
    if stdout.is_terminal() && !pager.trim().is_empty() && pager.trim() != "cat" {
        // The pager is the user's own shell text.
        if let Ok(mut child) = Command::new("sh")
            .args(["-c", &pager])
            .stdin(Stdio::piped())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                match stdin.write_all(output.as_bytes()) {
                    Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => return Err(e.into()),
                    _ => {}
                }
            }
            child.wait()?;
            return Ok(());
        }
    }
    let mut out = stdout.lock();
    match out.write_all(output.as_bytes()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        other => Ok(other?),
    }
}

/// `store` holds the cache of PDF text.
pub fn text_command(root: &Path, store: &Path, catalogue: &Value, args: Text) -> Result<i32> {
    let (status, id) = locate::resolve(catalogue, args.term.as_deref())?;
    let Some(id) = id.filter(|_| status == 0) else {
        return Ok(status);
    };
    let papers = map(&catalogue["papers"])?;
    let paper = &papers[id.as_str()];
    let source = chosen(root, &id, paper, &args)?;
    if args.page.is_some() {
        ensure!(
            matches!(source, Source::Pdf { .. }),
            "Pages are a PDF's; read the PDF with --pdf"
        );
    }
    if args.section.is_some() && matches!(source, Source::Pdf { .. }) {
        bail!("A PDF's text has no sections; read pages with --page, or the HTML or TeX");
    }
    let document = read(root, store, &source, args.comments)?;
    let (shown, anchor): (Vec<&Entry>, Option<&str>) = match (&args.section, args.page) {
        (Some(wanted), _) => {
            let (head, entries) = section(&document, wanted)?;
            (entries.iter().collect(), head.anchor.as_deref())
        }
        (None, Some((first, last))) => {
            let entries: Vec<&Entry> = document
                .entries
                .iter()
                .filter(|e| e.page.is_some_and(|p| (first..=last).contains(&p)))
                .collect();
            ensure!(
                !entries.is_empty(),
                "The PDF has no text on pages [{first}, {last}]"
            );
            (entries, None)
        }
        (None, None) => (document.entries.iter().collect(), None),
    };
    let rendered = render(shown, &source);
    let (path, url) = match &source {
        Source::Html { path, url } => (path.clone(), Some(url.clone())),
        Source::Tex { directory, url } => {
            let main = tex::main(&root.join(directory))?.context("No main file")?;
            (format!("{directory}/{}", main.display()), url.clone())
        }
        Source::Pdf { path } => (path.clone(), None),
    };
    if args.json {
        let resolved = root.join(&path);
        let record = json!({
            "id": id,
            "kind": source.kind(),
            "path": resolved.to_str().context("Non-UTF8 path")?,
            "web": url.map(|u| match anchor {
                Some(anchor) => format!("{u}#{anchor}"),
                None => u,
            }),
            "outline": outline(&document),
            "text": (!args.outline).then_some(rendered),
        });
        println!("{}", serde_json::to_string_pretty(&record)?);
        return Ok(0);
    }
    if args.outline {
        let lines: Vec<String> = outline(&document)
            .iter()
            .map(|h| match h["page"].as_u64() {
                Some(page) => format!("p{page}  {}", h["label"].as_str().unwrap_or_default()),
                None => {
                    let level = h["level"].as_u64().unwrap_or(1) as usize;
                    let place = match (h["file"].as_str(), h["anchor"].as_str()) {
                        (Some(file), _) => format!("{file}:{}", h["line"]),
                        (None, Some(anchor)) => format!("#{anchor}"),
                        (None, None) => format!("line {}", h["line"]),
                    };
                    format!(
                        "{}{}  {place}",
                        "  ".repeat(level.saturating_sub(1)),
                        h["label"].as_str().unwrap_or_default()
                    )
                }
            })
            .collect();
        ensure!(
            !lines.is_empty(),
            "{id}'s {} has no headings",
            source.kind()
        );
        page_out(&format!("{}\n", lines.join("\n")))?;
        return Ok(0);
    }
    page_out(&rendered)?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_ranges() {
        assert_eq!(pages("4"), Ok((4, 4)));
        assert_eq!(pages("3-5"), Ok((3, 5)));
        assert_eq!(pages("[3, 5]"), Ok((3, 5)));
        assert!(pages("5-3").is_err());
        assert!(pages("0").is_err());
        assert!(pages("x").is_err());
    }
    fn entry(text: &str, file: Option<(&str, usize)>, page: Option<usize>) -> Entry {
        Entry {
            text: text.into(),
            file: file.map(|(f, n)| (f.into(), n)),
            page,
        }
    }
    #[test]
    fn tex_marks_files_and_drops_what_is_not_typeset() {
        let entries = [
            entry("\\section{Intro}", Some(("main.tex", 1)), None),
            entry("", Some(("main.tex", 2)), None),
            entry("", Some(("main.tex", 3)), None),
            entry("Text.", Some(("sections/a.tex", 1)), None),
            entry("More.", Some(("main.tex", 5)), None),
        ];
        let tex = Source::Tex {
            directory: "s".into(),
            url: None,
        };
        assert_eq!(
            render(&entries, &tex),
            "% main.tex:1\n\\section{Intro}\n\n% sections/a.tex:1\nText.\n% main.tex:5\nMore.\n"
        );
        let pages = [
            entry("Title", None, Some(1)),
            entry("", None, Some(1)),
            entry("Body", None, Some(2)),
        ];
        let pdf = Source::Pdf {
            path: "p.pdf".into(),
        };
        assert_eq!(
            render(&pages, &pdf),
            "=== page 1 ===\nTitle\n\n=== page 2 ===\nBody\n"
        );
    }
    #[test]
    fn sections_run_to_the_next_heading_at_their_level() {
        let lines = [
            "# T",
            "## 1 Intro {#S1}",
            "a",
            "## 2 Method {#S2}",
            "b",
            "### 2.1 Keys {#S2.SS1}",
            "c",
            "## 3 End {#S3}",
            "d",
        ];
        let heads = crate::search::markdown_headings(lines)
            .into_iter()
            .map(|(index, level, heading)| {
                let (label, anchor) = crate::html::anchor(&heading);
                Head {
                    index,
                    level,
                    label: label.into(),
                    anchor: anchor.map(Into::into),
                }
            })
            .collect();
        let document = Document {
            entries: lines.iter().map(|l| entry(l, None, None)).collect(),
            heads,
        };
        let (head, entries) = section(&document, "method").unwrap();
        assert_eq!(head.anchor.as_deref(), Some("S2"));
        let texts: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            ["## 2 Method {#S2}", "b", "### 2.1 Keys {#S2.SS1}", "c"]
        );
        assert!(section(&document, "results").is_err());
        assert_eq!(outline(&document)[3]["anchor"], "S2.SS1");
    }
}
