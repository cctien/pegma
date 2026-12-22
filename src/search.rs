//! `grep`: searching a collection's text (abstracts, saved web
//! pages, TeX sources and linked code) for matches that say where each one is:
//! the papers it belongs to, the kind of text, the file, the line and the
//! section. Paper text is searched here with Rust's regular expressions, and code
//! with `git grep -E`, which reads submodules.
use crate::{
    documents, map, select, seq,
    term::{LINE, Layout, MATCH, PATH, RESET, fit, window},
    tex, text,
};
use anyhow::{Context, Result};
use clap::Args;
use clap_complete::ArgValueCandidates;
use regex::Regex;
use serde_json::json;
use serde_yaml::Value;
use std::{
    cell::OnceCell,
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
    process::Command,
};

#[derive(Args)]
pub struct Grep {
    /// Regular expression (case-insensitive unless --case-sensitive).
    pub pattern: String,
    /// Paper IDs; omitted means all papers.
    #[arg(add = ArgValueCandidates::new(crate::complete::papers))]
    pub ids: Vec<String>,
    /// Also search extracted TeX sources.
    #[arg(long)]
    pub tex: bool,
    /// Also search saved arXiv HTML.
    #[arg(long)]
    pub html: bool,
    /// Also search the text of each paper's PDF: its published PDF, else its
    /// newest arXiv revision.
    #[arg(long)]
    pub pdf: bool,
    /// Also search each paper's text as `pegma text` reads it: its arXiv HTML,
    /// else its TeX source, else its PDF.
    #[arg(long)]
    pub text: bool,
    /// Also search linked code repositories.
    #[arg(long)]
    pub code: bool,
    /// Match case exactly.
    #[arg(long)]
    pub case_sensitive: bool,
    /// Lines of context to print around each match.
    #[arg(long, value_name = "LINES", default_value_t = 0)]
    pub context: usize,
    /// With --tex, also match what TeX does not typeset: comments, `comment`
    /// environments and `\iffalse` blocks.
    #[arg(long, requires = "tex")]
    pub comments: bool,
    /// Print the matches as a JSON array, with paths resolved.
    #[arg(long)]
    pub json: bool,
    /// With --json, print paths relative to the collection root.
    #[arg(long, requires = "json")]
    pub relative: bool,
}

/// The kind of text a match is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Abstract,
    /// A saved web page's article.
    Web,
    Tex,
    /// Saved arXiv HTML.
    Html,
    /// A PDF's extracted text.
    Pdf,
    Code,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Abstract => "abstract",
            Self::Web => "web",
            Self::Tex => "tex",
            Self::Html => "html",
            Self::Pdf => "pdf",
            Self::Code => "code",
        }
    }
}

/// A file or directory to search, and the papers whose text it is.
#[derive(Debug, PartialEq, Eq)]
struct Scope {
    kind: Kind,
    path: String,
    papers: Vec<String>,
    /// For TeX and HTML, the revision's arXiv HTML: its URL, and its saved
    /// Markdown, whose headings name the anchors of a TeX match's section.
    page: Option<(String, Option<String>)>,
}
/// What a scope's matches share, read once and only when something matches.
#[derive(Default)]
struct Shared {
    outline: OnceCell<Option<tex::Outline>>,
    /// The page's section labels, lowercase, and their anchors.
    anchors: OnceCell<Vec<(String, String)>>,
}

/// A line near a match.
#[derive(Debug)]
pub struct Nearby {
    /// Its line in the file, from 1: for a PDF, in its extracted text.
    position: usize,
    pub page: Option<usize>,
    /// From 1: for a PDF, within its page.
    pub line: usize,
    pub text: String,
}
/// A line that matched, and where it is.
#[derive(Debug)]
pub struct Match {
    pub papers: Vec<String>,
    pub kind: Kind,
    /// Relative to the collection root; `None` for an abstract.
    pub path: Option<String>,
    /// From 1; `None` for an abstract. For a PDF, within its page.
    pub line: Option<usize>,
    /// A PDF's page, from 1.
    pub page: Option<usize>,
    /// Its line in the file, which orders matches and their context.
    position: usize,
    /// The first match's byte offset in `text`, from 1.
    pub column: usize,
    /// The heading the line falls under, numbered for TeX.
    pub section: Option<String>,
    /// The section on arXiv's HTML page, for TeX and HTML.
    pub web: Option<String>,
    pub text: String,
    /// Up to `--context` lines before and after `text`.
    pub before: Vec<Nearby>,
    pub after: Vec<Nearby>,
}

/// What `grep` searches for its papers: saved web pages and
/// with --tex or --code their sources and code. A path several papers share is
/// one scope.
fn scopes(root: &Path, catalogue: &Value, args: &Grep) -> Result<Vec<Scope>> {
    let mut scopes: Vec<Scope> = Vec::new();
    let mut add = |kind, path: &str, id: &str, page: Option<(String, Option<String>)>| match scopes
        .iter_mut()
        .find(|s| s.path == path)
    {
        Some(scope) => {
            if !scope.papers.iter().any(|p| p == id) {
                scope.papers.push(id.to_owned());
            }
        }
        None => scopes.push(Scope {
            kind,
            path: path.to_owned(),
            papers: vec![id.to_owned()],
            page,
        }),
    };
    let page = |d: &Value| {
        d["html"]["url"].as_str().map(|url| {
            (
                url.to_owned(),
                d["html"]["path"].as_str().map(str::to_owned),
            )
        })
    };
    for id in select(map(&catalogue["papers"])?, args.ids.clone())? {
        let paper = &catalogue["papers"][&id];
        // A web page's saved article is its text, as an abstract is a paper's.
        if documents::is_web(paper) {
            for d in seq(&paper["documents"])? {
                add(Kind::Web, text(&d["path"])?, &id, None);
            }
        }
        if args.tex {
            for d in seq(&paper["documents"])? {
                if let Some(path) = d["tex_source"]["path"].as_str() {
                    add(Kind::Tex, path, &id, page(d));
                }
            }
        }
        if args.html {
            for d in seq(&paper["documents"])? {
                if let Some(path) = d["html"]["path"].as_str() {
                    add(Kind::Html, path, &id, page(d));
                }
            }
        }
        if args.pdf
            && let Some(d) = documents::reading_pdf(paper)?
        {
            add(Kind::Pdf, text(&d["path"])?, &id, None);
        }
        if args.text {
            match crate::reading::best(root, paper)? {
                Some(crate::reading::Source::Html { path, url }) => {
                    add(Kind::Html, &path, &id, Some((url, Some(path.clone()))));
                }
                Some(crate::reading::Source::Tex { directory, url }) => {
                    add(Kind::Tex, &directory, &id, url.map(|u| (u, None)));
                }
                Some(crate::reading::Source::Pdf { path }) => add(Kind::Pdf, &path, &id, None),
                None => {}
            }
        }
        if args.code {
            for link in seq(&paper["implementations"])? {
                let repo = text(&link["repository"])?;
                add(
                    Kind::Code,
                    text(&catalogue["repositories"][repo]["path"])?.trim_end_matches('/'),
                    &id,
                    None,
                );
            }
        }
    }
    Ok(scopes)
}

/// The files under `path`, relative to `root` and sorted; `path` itself if it is
/// a file, and nothing if it is missing. Symbolic links are not followed.
fn files(root: &Path, path: &str) -> Result<Vec<String>> {
    let full = root.join(path);
    let Ok(metadata) = fs::symlink_metadata(&full) else {
        return Ok(Vec::new());
    };
    if metadata.is_file() {
        return Ok(vec![path.to_owned()]);
    }
    if !metadata.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = fs::read_dir(&full)
        .with_context(|| format!("Cannot read {path}"))?
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<Vec<_>>>()?;
    entries.sort();
    let mut found = Vec::new();
    for name in entries {
        found.extend(files(
            root,
            &format!("{}/{name}", path.trim_end_matches('/')),
        )?);
    }
    Ok(found)
}

/// The Markdown headings of `lines`, outside fenced code: (line index, level,
/// title).
pub(crate) fn markdown_headings<'a>(
    lines: impl IntoIterator<Item = &'a str>,
) -> Vec<(usize, usize, String)> {
    let mut fenced = false;
    let mut found = Vec::new();
    for (index, line) in lines.into_iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced && let Some(rest) = trimmed.strip_prefix('#') {
            let title = rest.trim_start_matches('#');
            let level = rest.len() - title.len() + 1;
            if title.starts_with(' ') && level <= 6 {
                found.push((
                    index,
                    level,
                    title.trim().trim_end_matches('#').trim().to_owned(),
                ));
            }
        }
    }
    found
}

/// Up to `context` lines on each side of the line at `index`, numbered as
/// `numbers` (page, line) numbers each line.
fn around(
    lines: &[&str],
    numbers: &[(Option<usize>, usize)],
    index: usize,
    context: usize,
) -> (Vec<Nearby>, Vec<Nearby>) {
    let side = |range: std::ops::Range<usize>| {
        range
            .map(|i| Nearby {
                position: i + 1,
                page: numbers[i].0,
                line: numbers[i].1,
                text: lines[i].to_owned(),
            })
            .collect()
    };
    (
        side(index.saturating_sub(context)..index),
        side(index + 1..(index + 1 + context).min(lines.len())),
    )
}

/// Figure formats in TeX sources, binary but not always recognizably so.
const FIGURES: [&str; 10] = [
    "pdf", "png", "jpg", "jpeg", "gif", "eps", "ps", "tif", "tiff", "bmp",
];

/// The matches in one paper file. In TeX, only what is typeset matches unless
/// `comments`, and a match's section is its heading in the document when the
/// main file includes the file, else in the file alone.
/// A PDF's text is read from `source`, its extracted text.
fn search_file(
    root: &Path,
    scope: &Scope,
    (path, source): (&str, &Path),
    shared: &Shared,
    pattern: &Regex,
    args: &Grep,
) -> Result<Vec<Match>> {
    let extension = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    if scope.kind != Kind::Pdf && extension.is_some_and(|e| FIGURES.contains(&e.as_str())) {
        return Ok(Vec::new());
    }
    let mut file = fs::File::open(source).with_context(|| format!("Cannot read {path}"))?;
    // Git's test for a binary file: a NUL byte near the start. Figures and PDFs
    // in a source are not read further.
    let mut bytes = Vec::new();
    (&mut file).take(8000).read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok(Vec::new());
    }
    file.read_to_end(&mut bytes)?;
    let body = String::from_utf8_lossy(&bytes);
    // A PDF's lines are numbered within their pages.
    let (lines, numbers): (Vec<&str>, Vec<(Option<usize>, usize)>) = if scope.kind == Kind::Pdf {
        let mut last = (0, 0);
        crate::pdftext::pages(&body)
            .into_iter()
            .map(|(page, line)| {
                last = if last.0 == page {
                    (page, last.1 + 1)
                } else {
                    (page, 1)
                };
                (line, (Some(page), last.1))
            })
            .unzip()
    } else {
        body.lines()
            .enumerate()
            .map(|(i, line)| (line, (None, i + 1)))
            .unzip()
    };
    let is_tex = scope.kind == Kind::Tex && path.ends_with(".tex");
    let live = if is_tex { tex::live(&body) } else { Vec::new() };
    let ranges = |i: usize| match live.get(i) {
        Some(ranges) if !args.comments => ranges.clone(),
        _ => std::iter::once(0..lines[i].len()).collect(),
    };
    let found: Vec<(usize, usize)> = (0..lines.len())
        .filter_map(|i| {
            ranges(i).into_iter().find_map(|r| {
                pattern
                    .find(&lines[i][r.clone()])
                    .map(|m| (i, r.start + m.start()))
            })
        })
        .collect();
    if found.is_empty() {
        return Ok(Vec::new());
    }
    if is_tex && shared.outline.get().is_none() {
        let directory = root.join(&scope.path);
        let document = if directory.is_dir() {
            tex::Outline::of(&directory)?
        } else {
            None
        };
        shared.outline.set(document).ok();
    }
    let outline = shared.outline.get().and_then(Option::as_ref);
    if scope.kind == Kind::Tex
        && shared.anchors.get().is_none()
        && let Some((_, Some(markdown))) = &scope.page
    {
        let markdown = fs::read_to_string(root.join(markdown)).unwrap_or_default();
        let anchors = markdown_headings(markdown.lines())
            .into_iter()
            .filter_map(|(_, _, heading)| {
                let (label, anchor) = crate::html::anchor(&heading);
                Some((label.to_lowercase(), anchor?.to_owned()))
            })
            .collect();
        shared.anchors.set(anchors).ok();
    }
    // A TeX section's anchor is the page's heading with its label, else its number.
    let anchor_of = |label: &str| -> Option<String> {
        let label = label.to_lowercase();
        let number = label.split_whitespace().next()?;
        let anchors = shared.anchors.get()?;
        anchors
            .iter()
            .find(|(l, _)| *l == label)
            .or_else(|| {
                anchors
                    .iter()
                    .find(|(l, _)| l.split_whitespace().next() == Some(number))
            })
            .map(|(_, anchor)| anchor.clone())
    };
    let section: Box<dyn Fn(usize) -> Option<String>> = if is_tex {
        let file = Path::new(path)
            .strip_prefix(&scope.path)
            .unwrap_or(Path::new(path))
            .to_owned();
        let typeset: Vec<String> = live
            .iter()
            .zip(&lines)
            .map(|(ranges, line)| ranges.iter().map(|r| &line[r.clone()]).collect())
            .collect();
        let alone = tex::headings(typeset.iter().map(String::as_str));
        Box::new(
            move |i| match outline.and_then(|o| o.section(&file, i + 1)) {
                Some(heading) => heading.map(tex::Heading::label),
                None => alone
                    .iter()
                    .take_while(|h| h.index <= i)
                    .last()
                    .map(|h| h.title.clone()),
            },
        )
    } else if matches!(scope.kind, Kind::Tex | Kind::Pdf) {
        Box::new(|_| None)
    } else {
        let headings = markdown_headings(lines.iter().copied());
        Box::new(move |i| {
            headings
                .iter()
                .take_while(|(at, ..)| *at <= i)
                .last()
                .map(|(.., title)| title.clone())
        })
    };
    // The page's own headings end in their anchors.
    let located = |i: usize| -> (Option<String>, Option<String>) {
        let section = section(i);
        let (section, anchor) = match (scope.kind, section) {
            (Kind::Html, Some(heading)) => {
                let (label, anchor) = crate::html::anchor(&heading);
                (Some(label.to_owned()), anchor.map(str::to_owned))
            }
            (Kind::Tex, Some(label)) => {
                let anchor = anchor_of(&label);
                (Some(label), anchor)
            }
            (_, section) => (section, None),
        };
        let web = scope.page.as_ref().map(|(url, _)| match anchor {
            Some(anchor) => format!("{url}#{anchor}"),
            None => url.clone(),
        });
        (section, web)
    };
    Ok(found
        .into_iter()
        .map(|(i, at)| {
            let (before, after) = around(&lines, &numbers, i, args.context);
            let (section, web) = located(i);
            Match {
                papers: scope.papers.clone(),
                kind: scope.kind,
                path: Some(path.to_owned()),
                line: Some(numbers[i].1),
                page: numbers[i].0,
                position: i + 1,
                column: at + 1,
                section,
                web,
                text: lines[i].to_owned(),
                before,
                after,
            }
        })
        .collect())
}

/// The matches `git grep` finds in code, its exit status aside; `submodules`
/// recurses into them, and otherwise untracked and ignored files are searched,
/// as a shelf's copies are.
fn search_code(
    root: &Path,
    scopes: &[&Scope],
    submodules: bool,
    args: &Grep,
) -> Result<(Vec<Match>, i32)> {
    if scopes.is_empty() {
        return Ok((Vec::new(), 1));
    }
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args(["--no-pager", "grep"])
        .args(if submodules {
            &["--recurse-submodules"][..]
        } else {
            &["--untracked", "--no-exclude-standard"][..]
        })
        .args(["-z", "-n", "--column", "-I", "-E", "--color=never"]);
    if !args.case_sensitive {
        command.arg("-i");
    }
    if args.context > 0 {
        command.arg(format!("-C{}", args.context));
    }
    command
        .arg("-e")
        .arg(&args.pattern)
        .arg("--")
        .args(scopes.iter().map(|s| &s.path));
    let output = command
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("Cannot run git grep")?;
    let status = output.status.code().unwrap_or(2);
    // A match has a column and a context line does not.
    let mut lines: BTreeMap<String, BTreeMap<usize, String>> = BTreeMap::new();
    let mut found = Vec::new();
    for record in String::from_utf8_lossy(&output.stdout).lines() {
        let fields: Vec<&str> = record.splitn(4, '\0').collect();
        let (path, number, column, line) = match fields[..] {
            [path, number, column, line] => (path, number, Some(column), line),
            [path, number, line] => (path, number, None, line),
            _ => continue,
        };
        let Ok(number) = number.parse::<usize>() else {
            continue;
        };
        lines
            .entry(path.to_owned())
            .or_default()
            .insert(number, line.to_owned());
        if let Some(column) = column {
            found.push((path.to_owned(), number, column.parse().unwrap_or(1)));
        }
    }
    let matches = found
        .into_iter()
        .map(|(path, number, column)| {
            let file = &lines[&path];
            let side = |range: Vec<usize>| -> Vec<Nearby> {
                range
                    .into_iter()
                    .filter_map(|n| {
                        Some(Nearby {
                            position: n,
                            page: None,
                            line: n,
                            text: file.get(&n)?.clone(),
                        })
                    })
                    .collect()
            };
            let papers = scopes
                .iter()
                .filter(|s| path == s.path || path.starts_with(&format!("{}/", s.path)))
                .flat_map(|s| s.papers.clone())
                .collect();
            Match {
                papers,
                kind: Kind::Code,
                line: Some(number),
                page: None,
                position: number,
                column,
                section: None,
                web: None,
                text: file[&number].clone(),
                before: side((number.saturating_sub(args.context).max(1)..number).collect()),
                after: side((number + 1..=number + args.context).collect()),
                path: Some(path),
            }
        })
        .collect();
    Ok((matches, status))
}

/// Every match, abstracts first, and the exit status of `git grep` for code, if
/// it failed.
/// `store` holds the cache of PDF text.
pub fn matches(
    root: &Path,
    store: &Path,
    catalogue: &Value,
    args: &Grep,
) -> Result<(Vec<Match>, Option<i32>)> {
    let pattern = regex::RegexBuilder::new(&args.pattern)
        .case_insensitive(!args.case_sensitive)
        .build()
        .with_context(|| format!("{:?} is not a regular expression", args.pattern))?;
    let mut found = Vec::new();
    for id in select(map(&catalogue["papers"])?, args.ids.clone())? {
        let Some(summary) = catalogue["papers"][&id]["abstract"].as_str() else {
            continue;
        };
        if let Some(at) = pattern.find(summary) {
            found.push(Match {
                papers: vec![id],
                kind: Kind::Abstract,
                path: None,
                line: None,
                page: None,
                position: 0,
                column: at.start() + 1,
                section: None,
                web: None,
                text: summary.to_owned(),
                before: Vec::new(),
                after: Vec::new(),
            });
        }
    }
    let scopes = scopes(root, catalogue, args)?;
    let pdfs: Vec<String> = scopes
        .iter()
        .filter(|s| s.kind == Kind::Pdf)
        .map(|s| s.path.clone())
        .collect();
    let mut texts = crate::pdftext::texts(root, store, &pdfs)?.into_iter();
    for scope in scopes.iter().filter(|s| s.kind != Kind::Code) {
        let shared = Shared::default();
        if scope.kind == Kind::Pdf {
            // A PDF without text, such as a scan, has nothing to match.
            if let Some(text) = texts.next().flatten() {
                found.extend(search_file(
                    root,
                    scope,
                    (&scope.path, &text),
                    &shared,
                    &pattern,
                    args,
                )?);
            }
            continue;
        }
        for path in files(root, &scope.path)? {
            found.extend(search_file(
                root,
                scope,
                (&path, &root.join(&path)),
                &shared,
                &pattern,
                args,
            )?);
        }
    }
    // A store's code is in submodules; a shelf's code is ignored copies.
    let mut in_submodules = Vec::new();
    let mut copies = Vec::new();
    for scope in scopes.iter().filter(|s| s.kind == Kind::Code) {
        if crate::submodule::pinned(root, &scope.path)?.is_some() {
            in_submodules.push(scope);
        } else {
            copies.push(scope);
        }
    }
    let mut failed = None;
    for (code, submodules) in [(copies, false), (in_submodules, true)] {
        let (code, status) = search_code(root, &code, submodules, args)?;
        found.extend(code);
        if status > 1 {
            failed = Some(status);
        }
    }
    Ok((found, failed))
}

/// One printed line, `path:number:text` for a match and `path-number-text` for
/// context. On a terminal, a match is cut around its first match to fit, with
/// the matches of `highlight` colored, and context is cut at the end.
fn render(
    (path, number): (&str, &str),
    line: &str,
    column: Option<usize>,
    highlight: &Regex,
    layout: Layout,
) -> String {
    let separator = if column.is_some() { ":" } else { "-" };
    let Some(columns) = layout.width else {
        return format!("{path}{separator}{number}{separator}{line}");
    };
    let room = columns.saturating_sub(path.chars().count() + number.len() + 4);
    let (start, end) = match column {
        Some(column) if room >= 20 => window(line, column.saturating_sub(1), room),
        None if room >= 20 => (0, fit(line, room).trim_end_matches('…').len()),
        Some(_) | None => (0, line.len()),
    };
    let shown = &line[start..end];
    let shown = match column.filter(|_| layout.color) {
        Some(_) => highlight
            .replace_all(shown, |m: &regex::Captures| {
                format!("{MATCH}{}{RESET}", &m[0])
            })
            .into_owned(),
        None => shown.to_owned(),
    };
    format!(
        "{}{separator}{}{separator}{}{shown}{}",
        layout.paint(PATH, path),
        layout.paint(LINE, number),
        if start > 0 { "…" } else { "" },
        if end < line.len() { "…" } else { "" }
    )
}

type Printed<'a> = BTreeMap<usize, (String, &'a str, Option<usize>)>;
/// The matches as `grep` prints them: each file's lines in order, a match's
/// context once even where two overlap, and `--` between separate stretches.
fn human(found: &[Match], context: usize, highlight: &Regex, layout: Layout) -> Vec<String> {
    let mut out = Vec::new();
    // Each file's lines to print: text, and a match's column.
    let mut files: Vec<(&str, Printed)> = Vec::new();
    // A line's number as printed: `p4:12` for a PDF's page and line.
    let number = |page: Option<usize>, line: usize| match page {
        Some(page) => format!("p{page}:{line}"),
        None => line.to_string(),
    };
    for m in found {
        let (Some(path), Some(line)) = (&m.path, m.line) else {
            out.push(render(
                (&m.papers.join(","), m.kind.name()),
                &m.text,
                Some(m.column),
                highlight,
                layout,
            ));
            continue;
        };
        if files.last().is_none_or(|(p, _)| p != path) {
            files.push((path, BTreeMap::new()));
        }
        let (_, lines) = files.last_mut().expect("pushed above");
        for c in m.before.iter().chain(&m.after) {
            lines
                .entry(c.position)
                .or_insert((number(c.page, c.line), &c.text, None));
        }
        lines.insert(m.position, (number(m.page, line), &m.text, Some(m.column)));
    }
    let mut last = None;
    for (path, lines) in files {
        for (position, (number, text, column)) in lines {
            if context > 0 && last.is_some_and(|(p, n)| p != path || n + 1 != position) {
                out.push("--".to_owned());
            }
            out.push(render((path, &number), text, column, highlight, layout));
            last = Some((path, position));
        }
    }
    out
}

/// The matches as JSON, with paths resolved unless `relative`.
fn records(root: &Path, found: &[Match], relative: bool) -> Result<serde_json::Value> {
    let resolve = |path: &str| -> Result<String> {
        Ok(if relative {
            path.to_owned()
        } else {
            root.join(path)
                .to_str()
                .context("Non-UTF8 path")?
                .to_owned()
        })
    };
    Ok(serde_json::Value::Array(
        found
            .iter()
            .map(|m| {
                Ok(json!({
                    "papers": m.papers,
                    "kind": m.kind.name(),
                    "path": m.path.as_deref().map(resolve).transpose()?,
                    "line": m.line,
                    "page": m.page,
                    "column": m.column,
                    "section": m.section,
                    "web": m.web,
                    "text": m.text,
                    "before": m.before.iter().map(|c| &c.text).collect::<Vec<_>>(),
                    "after": m.after.iter().map(|c| &c.text).collect::<Vec<_>>(),
                }))
            })
            .collect::<Result<_>>()?,
    ))
}

/// Print the matches; the exit status is 0 if there were any, else 1, or that of
/// a `git grep` that failed.
pub fn grep(
    root: &Path,
    store: &Path,
    catalogue: &Value,
    args: Grep,
    layout: Layout,
) -> Result<i32> {
    let (found, failed) = matches(root, store, catalogue, &args)?;
    let lines = if args.json {
        vec![serde_json::to_string_pretty(&records(
            root,
            &found,
            args.relative,
        )?)?]
    } else {
        let highlight = regex::RegexBuilder::new(&args.pattern)
            .case_insensitive(!args.case_sensitive)
            .build()?;
        human(&found, args.context, &highlight, layout)
    };
    let mut out = std::io::stdout().lock();
    for line in lines {
        // A reader that stops early, such as `head`, has what it wanted.
        match writeln!(out, "{line}") {
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => break,
            other => other?,
        }
    }
    Ok(match failed {
        Some(status) => status,
        None if found.is_empty() => 1,
        None => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paths(scopes: &[Scope]) -> Vec<&str> {
        scopes.iter().map(|s| s.path.as_str()).collect()
    }
    fn fixture() -> (tempfile::TempDir, Value) {
        let dir = tempfile::tempdir().unwrap();
        let c: Value = serde_yaml::from_str(
            r#"{repositories: {R: {path: code/R}}, papers: {
            a: {title: A, abstract: "About link prediction.", documents: [{path: a.pdf, version: v1, tex_source: {path: src/a}}], implementations: [{repository: R, role: official}]},
            b: {title: B, documents: [], implementations: [{repository: R, role: reference}]}}}"#,
        )
        .unwrap();
        (dir, c)
    }
    fn args(pattern: &str, tex: bool, code: bool) -> Grep {
        Grep {
            pattern: pattern.into(),
            ids: Vec::new(),
            tex,
            html: false,
            pdf: false,
            text: false,
            code,
            case_sensitive: false,
            context: 0,
            comments: false,
            json: false,
            relative: false,
        }
    }
    #[test]
    fn scopes_follow_flags_and_share_paths() {
        let (dir, c) = fixture();
        let root = dir.path();
        assert!(
            scopes(root, &c, &args("x", false, false))
                .unwrap()
                .is_empty()
        );
        let all = scopes(root, &c, &args("x", true, true)).unwrap();
        assert_eq!(paths(&all), ["src/a", "code/R"]);
        assert_eq!(all[1].papers, ["a", "b"]);
    }
    #[test]
    fn tex_matches_skip_comments_and_know_their_sections() {
        let (dir, c) = fixture();
        let root = dir.path();
        fs::create_dir_all(root.join("src/a/sections")).unwrap();
        fs::write(
            root.join("src/a/main.tex"),
            "\\documentclass{article}\n\\section{Introduction}\n\\input{sections/method}\n",
        )
        .unwrap();
        fs::write(
            root.join("src/a/sections/method.tex"),
            "\\section{Method}\n% constant key, withdrawn\nA constant key.\n\\subsection{Keys}\nconstant keys again\n",
        )
        .unwrap();
        fs::write(
            root.join("src/a/alone.tex"),
            "\\section{Draft}\nconstant key\n",
        )
        .unwrap();
        let (found, failed) = matches(root, root, &c, &args("constant key", true, false)).unwrap();
        assert_eq!(failed, None);
        let summary: Vec<(String, usize, Option<String>)> = found
            .iter()
            .map(|m| (m.path.clone().unwrap(), m.line.unwrap(), m.section.clone()))
            .collect();
        assert_eq!(
            summary,
            [
                ("src/a/alone.tex".into(), 2, Some("Draft".into())),
                (
                    "src/a/sections/method.tex".into(),
                    3,
                    Some("2 Method".into())
                ),
                (
                    "src/a/sections/method.tex".into(),
                    5,
                    Some("2.1 Keys".into())
                ),
            ]
        );
        assert_eq!(found[1].papers, ["a"]);
        assert_eq!(found[1].column, 3);
        assert_eq!(found[1].web, None);
        // With the revision's HTML saved, a TeX match links to its section there,
        // by label or else by number, and the HTML is searched too.
        let mut c = c;
        c["papers"]["a"]["documents"][0]["html"] =
            serde_yaml::from_str("{url: 'https://arxiv.org/html/1v1', path: src/a.md}").unwrap();
        fs::write(
            root.join("src/a.md"),
            "# A\n\n## 2 Method {#S2}\n\n### 2.1 Keys, renamed {#S2.SS1}\n\nA constant key.\n",
        )
        .unwrap();
        let both = Grep {
            html: true,
            ..args("constant key", true, false)
        };
        let found = matches(root, root, &c, &both).unwrap().0;
        let webs: Vec<_> = found.iter().map(|m| m.web.as_deref()).collect();
        assert_eq!(
            webs,
            [
                Some("https://arxiv.org/html/1v1"),
                Some("https://arxiv.org/html/1v1#S2"),
                Some("https://arxiv.org/html/1v1#S2.SS1"),
                Some("https://arxiv.org/html/1v1#S2.SS1"),
            ]
        );
        assert_eq!(found[3].kind, Kind::Html);
        assert_eq!(found[3].section.as_deref(), Some("2.1 Keys, renamed"));
        let with_comments = Grep {
            comments: true,
            ..args("withdrawn", true, false)
        };
        assert_eq!(matches(root, root, &c, &with_comments).unwrap().0.len(), 1);
        assert!(
            matches(root, root, &c, &args("withdrawn", true, false))
                .unwrap()
                .0
                .is_empty()
        );
        // The abstract matches too, first.
        let (found, _) = matches(root, root, &c, &args("LINK", true, false)).unwrap();
        assert_eq!(found[0].kind, Kind::Abstract);
        assert!(matches(root, root, &c, &args("(", false, false)).is_err());
    }
    #[test]
    fn context_is_printed_once_with_separators() {
        let (dir, mut c) = fixture();
        let root = dir.path();
        fs::create_dir_all(root.join("src/a")).unwrap();
        fs::write(root.join("src/a/n.tex"), "1\nhit\n3\nhit\n5\n6\n7\nhit\n").unwrap();
        c["papers"]["a"]["abstract"] = Value::Null;
        let found = matches(
            root,
            root,
            &c,
            &Grep {
                context: 1,
                ..args("hit", true, false)
            },
        )
        .unwrap()
        .0;
        let highlight = Regex::new("hit").unwrap();
        assert_eq!(
            human(&found, 1, &highlight, Layout::default()),
            [
                "src/a/n.tex-1-1",
                "src/a/n.tex:2:hit",
                "src/a/n.tex-3-3",
                "src/a/n.tex:4:hit",
                "src/a/n.tex-5-5",
                "--",
                "src/a/n.tex-7-7",
                "src/a/n.tex:8:hit",
            ]
        );
        let json = records(root, &found, true).unwrap();
        assert_eq!(json[0]["path"], "src/a/n.tex");
        assert_eq!(json[0]["before"], json!(["1"]));
        assert_eq!(json[0]["after"], json!(["3"]));
        assert_eq!(json[2]["after"], json!([]));
    }
    #[test]
    fn markdown_headings_skip_code_fences() {
        let lines = [
            "# Title",
            "text",
            "```",
            "# not a heading",
            "```",
            "## Part ##",
            "#tag",
        ];
        assert_eq!(
            markdown_headings(lines),
            [(0, 1, "Title".to_owned()), (5, 2, "Part".to_owned())]
        );
    }
    #[test]
    fn lines_fit_around_their_first_match() {
        let line = "An abstract that runs long before it reaches the term, and goes on after it.";
        let term = Regex::new("term").unwrap();
        let plain = Layout {
            width: Some(60),
            color: false,
        };
        assert_eq!(
            render(("notes.md", "12"), line, Some(51), &term, plain),
            "notes.md:12:…ore it reaches the term, and goes on after it."
        );
        assert_eq!(
            render(("notes.md", "12"), line, None, &term, plain),
            "notes.md-12-An abstract that runs long before it reaches …"
        );
        let colored = Layout {
            width: Some(200),
            color: true,
        };
        assert!(
            render(("notes.md", "12"), line, Some(51), &term, colored)
                .contains(&format!("{MATCH}term{RESET}"))
        );
    }
}
