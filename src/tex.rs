//! Reading an extracted arXiv TeX source: which file is the paper, what TeX
//! typesets of each line, the document its inclusions splice together, and its
//! numbered headings.
use anyhow::{Context, Result};
use regex::Regex;
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    ops::Range,
    path::{Component, Path, PathBuf},
};

/// The source's main file, relative to its directory: the top-level file arXiv's
/// `00README.json` names, else the one top-level `.tex` file that starts a
/// document, preferring `main.tex` or `ms.tex`, then the largest (a rebuttal or a
/// supplement beside the paper is shorter). `None` when no file starts a document.
pub fn main(directory: &Path) -> Result<Option<PathBuf>> {
    if let Ok(readme) = fs::read_to_string(directory.join("00README.json"))
        && let Ok(readme) = serde_json::from_str::<serde_json::Value>(&readme)
        && let Some(name) = readme["sources"].as_array().and_then(|sources| {
            sources
                .iter()
                .find(|s| s["usage"] == "toplevel")
                .and_then(|s| s["filename"].as_str())
        })
        && directory.join(name).is_file()
    {
        return Ok(Some(PathBuf::from(name)));
    }
    let mut candidates = Vec::new();
    for entry in fs::read_dir(directory)
        .with_context(|| format!("Cannot read TeX source {}", directory.display()))?
    {
        let path = entry?.path();
        if !path.is_file() || path.extension().is_none_or(|e| e != "tex") {
            continue;
        }
        let Ok(body) = fs::read(&path) else { continue };
        if starts_document(&String::from_utf8_lossy(&body)) {
            let name = path.file_name().context("TeX file has no name")?;
            let conventional = name == "main.tex" || name == "ms.tex";
            candidates.push((conventional, body.len(), PathBuf::from(name)));
        }
    }
    Ok(candidates.into_iter().max().map(|(_, _, name)| name))
}

/// Whether TeX text has a `\documentclass` outside comments.
fn starts_document(body: &str) -> bool {
    body.lines()
        .any(|line| uncommented(line).contains("\\documentclass"))
}

/// A line up to its first unescaped `%`.
pub fn uncommented(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'%' => return &line[..i],
            _ => i += 1,
        }
    }
    line
}

/// The conditionals that a `\fi` closes, counted to find the end of an
/// `\iffalse` block; a macro made by `\newif` is not among them.
const CONDITIONALS: [&str; 17] = [
    "if",
    "ifcase",
    "ifcat",
    "ifcsname",
    "ifdefined",
    "ifdim",
    "ifeof",
    "iffalse",
    "ifhmode",
    "ifinner",
    "ifmmode",
    "ifnum",
    "ifodd",
    "iftrue",
    "ifvmode",
    "ifvoid",
    "ifx",
];
#[derive(Clone, Copy)]
enum Reading {
    Live,
    /// Inside `\begin{comment}` … `\end{comment}`.
    Comment,
    /// Inside `\iffalse`, this many conditionals deep.
    False(usize),
}
/// The byte ranges of each line of `body` that TeX typesets: comments, `comment`
/// environments and `\iffalse` … `\fi` blocks are left out.
pub fn live(body: &str) -> Vec<Vec<Range<usize>>> {
    let mut state = Reading::Live;
    let mut lines = Vec::new();
    for line in body.lines() {
        let code = uncommented(line);
        let mut ranges = Vec::new();
        let mut at = 0;
        while at < code.len() {
            let rest = &code[at..];
            match state {
                Reading::Live => {
                    let block = rest
                        .match_indices("\\iffalse")
                        .find(|(i, m)| {
                            !rest[i + m.len()..]
                                .starts_with(|c: char| c.is_ascii_alphabetic() || c == '@')
                        })
                        .map(|(i, m)| (i, m.len(), Reading::False(1)));
                    let comment = rest
                        .find("\\begin{comment}")
                        .map(|i| (i, "\\begin{comment}".len(), Reading::Comment));
                    match [block, comment].into_iter().flatten().min_by_key(|b| b.0) {
                        Some((i, len, next)) => {
                            ranges.push(at..at + i);
                            at += i + len;
                            state = next;
                        }
                        None => {
                            ranges.push(at..code.len());
                            at = code.len();
                        }
                    }
                }
                Reading::Comment => match rest.find("\\end{comment}") {
                    Some(i) => {
                        at += i + "\\end{comment}".len();
                        state = Reading::Live;
                    }
                    None => at = code.len(),
                },
                Reading::False(depth) => {
                    let Some(i) = rest.find('\\') else {
                        at = code.len();
                        continue;
                    };
                    let name: String = rest[i + 1..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphabetic() || *c == '@')
                        .collect();
                    at += i + 1 + name.len().max(1);
                    state = if name == "fi" {
                        if depth == 1 {
                            Reading::Live
                        } else {
                            Reading::False(depth - 1)
                        }
                    } else if CONDITIONALS.contains(&name.as_str()) {
                        Reading::False(depth + 1)
                    } else {
                        state
                    };
                }
            }
        }
        // A step past a multibyte character after `\` can overshoot the line.
        ranges.retain(|r| r.start < r.end && line.is_char_boundary(r.end));
        lines.push(ranges);
    }
    lines
}

/// A line of the document as TeX reads it from its files.
pub struct Line {
    /// The file, relative to the source directory.
    pub file: PathBuf,
    /// Its number in the file, from 1.
    pub number: usize,
    pub text: String,
    /// The parts TeX typesets (see `live`), joined by spaces.
    pub live: String,
}

/// The document from `main`, relative to `directory`: each file that `\input`,
/// `\include` or `\subfile` names is spliced in after the line that names it,
/// once, so a file that includes itself does not loop.
pub fn splice(directory: &Path, main: &Path) -> Result<Vec<Line>> {
    let mut lines = Vec::new();
    let mut seen = BTreeSet::new();
    splice_file(directory, main, &mut lines, &mut seen)?;
    Ok(lines)
}
fn splice_file(
    directory: &Path,
    file: &Path,
    lines: &mut Vec<Line>,
    seen: &mut BTreeSet<PathBuf>,
) -> Result<()> {
    if !seen.insert(file.to_owned()) {
        return Ok(());
    }
    let body = fs::read(directory.join(file))
        .with_context(|| format!("Cannot read TeX file {}", file.display()))?;
    let body = String::from_utf8_lossy(&body);
    let inclusion = Regex::new(r"\\(?:input|include|subfile)(?:\s*\{([^}]*)\}|\s+([^\s{}\\%]+))")
        .expect("valid regular expression");
    for ((number, text), ranges) in body.lines().enumerate().zip(live(&body)) {
        let live: Vec<&str> = ranges.into_iter().map(|r| &text[r]).collect();
        let live = live.join(" ");
        let included: Vec<PathBuf> = inclusion
            .captures_iter(&live)
            .filter_map(|c| c.get(1).or_else(|| c.get(2)))
            .filter_map(|name| included(directory, name.as_str().trim()))
            .collect();
        lines.push(Line {
            file: file.to_owned(),
            number: number + 1,
            text: text.to_owned(),
            live,
        });
        for name in included {
            splice_file(directory, &name, lines, seen)?;
        }
    }
    Ok(())
}
/// The file an inclusion names, as LaTeX finds it: with `.tex` added, else as
/// given; only a file inside the source directory.
fn included(directory: &Path, name: &str) -> Option<PathBuf> {
    let name = Path::new(name);
    if !name
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    [
        PathBuf::from(format!("{}.tex", name.display())),
        name.to_owned(),
    ]
    .into_iter()
    .find(|n| directory.join(n).is_file())
}

/// A heading of the document: `\chapter` (level 0) to `\subsubsection` (level 3).
#[derive(Debug, PartialEq, Eq)]
pub struct Heading {
    /// The line it is on, an index into what it was found in.
    pub index: usize,
    pub level: usize,
    /// Its number as the PDF prints it, unless starred; appendix sections are lettered.
    pub number: Option<String>,
    pub title: String,
}
impl Heading {
    /// "3.2 Method", or the title alone when unnumbered.
    pub fn label(&self) -> String {
        match &self.number {
            Some(number) => format!("{number} {}", self.title),
            None => self.title.clone(),
        }
    }
}
/// The headings in lines of live TeX, numbered as LaTeX numbers them.
pub fn headings<'a>(live: impl IntoIterator<Item = &'a str>) -> Vec<Heading> {
    let command = Regex::new(
        r"\\(chapter|section|subsection|subsubsection)(\*?)\s*(?:\[[^\]]*\])?\s*\{|\\appendix(?:[^a-zA-Z@]|$)",
    )
    .expect("valid regular expression");
    let mut found = Vec::new();
    for (index, line) in live.into_iter().enumerate() {
        for c in command.captures_iter(line) {
            let Some(kind) = c.get(1) else {
                found.push((index, None));
                continue;
            };
            let level = ["chapter", "section", "subsection", "subsubsection"]
                .iter()
                .position(|k| *k == kind.as_str())
                .expect("the pattern names these commands");
            let title = braced(&line[c.get(0).map_or(0, |m| m.end())..]);
            found.push((
                index,
                Some((level, c.get(2).is_some_and(|s| !s.is_empty()), title)),
            ));
        }
    }
    let top = usize::from(!found.iter().any(|(_, h)| matches!(h, Some((0, ..)))));
    let mut counters = [0usize; 4];
    let mut appendix = false;
    let mut headings = Vec::new();
    for (index, heading) in found {
        let Some((level, starred, title)) = heading else {
            appendix = true;
            counters = [0; 4];
            continue;
        };
        let number = (!starred && level >= top).then(|| {
            counters[level] += 1;
            counters[level + 1..].fill(0);
            counters[top..=level]
                .iter()
                .enumerate()
                .map(|(i, n)| match (i, appendix) {
                    (0, true) => char::from_u32(u32::try_from(*n).unwrap_or(0) + 64)
                        .filter(char::is_ascii_uppercase)
                        .map_or_else(|| n.to_string(), String::from),
                    _ => n.to_string(),
                })
                .collect::<Vec<_>>()
                .join(".")
        });
        headings.push(Heading {
            index,
            level,
            number,
            title,
        });
    }
    headings
}
/// A source's document: its spliced lines and their headings.
pub struct Outline {
    pub lines: Vec<Line>,
    /// Indexed into `lines`.
    pub headings: Vec<Heading>,
    /// Where each line of each spliced file is in `lines`.
    position: HashMap<(PathBuf, usize), usize>,
}
impl Outline {
    /// The document of the source in `directory`; `None` when it has no main file.
    pub fn of(directory: &Path) -> Result<Option<Self>> {
        let Some(main) = main(directory)? else {
            return Ok(None);
        };
        let lines = splice(directory, &main)?;
        let headings = headings(lines.iter().map(|l| l.live.as_str()));
        let position = lines
            .iter()
            .enumerate()
            .map(|(i, l)| ((l.file.clone(), l.number), i))
            .collect();
        Ok(Some(Self {
            lines,
            headings,
            position,
        }))
    }
    /// The heading a line of a file falls under, if the document includes the file.
    pub fn section(&self, file: &Path, number: usize) -> Option<Option<&Heading>> {
        let at = *self.position.get(&(file.to_owned(), number))?;
        Some(self.headings.iter().take_while(|h| h.index <= at).last())
    }
}

/// The text up to the brace that closes one already open, without `\label`s and
/// with whitespace collapsed; the rest of the line if it does not close.
fn braced(rest: &str) -> String {
    let mut depth = 1usize;
    let mut end = rest.len();
    let mut escaped = false;
    for (i, c) in rest.char_indices() {
        match (escaped, c) {
            (true, _) => escaped = false,
            (false, '\\') => escaped = true,
            (false, '{') => depth += 1,
            (false, '}') => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            (false, _) => {}
        }
    }
    let label = Regex::new(r"\\label\{[^}]*\}").expect("valid regular expression");
    label
        .replace_all(&rest[..end], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn main_file_follows_readme_then_top_level_documents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(main(root).unwrap(), None);
        fs::write(root.join("rebuttal.tex"), "\\documentclass{article}\n").unwrap();
        fs::write(
            root.join("paper.tex"),
            "\\documentclass{article}\n\\begin{document}\nLonger text.\n",
        )
        .unwrap();
        fs::write(
            root.join("old.tex"),
            "% \\documentclass{article}\n".repeat(9),
        )
        .unwrap();
        fs::create_dir(root.join("icml")).unwrap();
        fs::write(root.join("icml/main.tex"), "\\documentclass{article}\n").unwrap();
        assert_eq!(main(root).unwrap(), Some("paper.tex".into()));
        fs::write(root.join("main.tex"), "\\documentclass{article}\n").unwrap();
        assert_eq!(main(root).unwrap(), Some("main.tex".into()));
        fs::write(
            root.join("00README.json"),
            r#"{"sources": [{"usage": "ignore", "filename": "main.tex"}, {"usage": "toplevel", "filename": "rebuttal.tex"}]}"#,
        )
        .unwrap();
        assert_eq!(main(root).unwrap(), Some("rebuttal.tex".into()));
    }
    #[test]
    fn comments_end_at_an_unescaped_percent() {
        assert_eq!(uncommented("a 50\\% rise % note"), "a 50\\% rise ");
        assert_eq!(uncommented("% all"), "");
        assert_eq!(uncommented("none"), "none");
        assert_eq!(uncommented("\\\\% after a line break"), "\\\\");
    }
    fn kept(body: &str) -> Vec<String> {
        body.lines()
            .zip(live(body))
            .map(|(line, ranges)| ranges.into_iter().map(|r| &line[r]).collect())
            .collect()
    }
    #[test]
    fn live_text_leaves_out_comments_and_false_blocks() {
        let body = "kept % note\nbefore \\iffalse hidden \\ifx a b \\fi still\nhidden \\fi after\n\\begin{comment}\nnot this\n\\end{comment} back\n\\iffalsetoo stays";
        assert_eq!(
            kept(body),
            [
                "kept ",
                "before ",
                " after",
                "",
                "",
                " back",
                "\\iffalsetoo stays"
            ]
        );
    }
    #[test]
    fn splicing_follows_inclusions_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sections")).unwrap();
        fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input{sections/intro}\n% \\input{sections/old}\n\\include{main}\n\\includegraphics{x}\n\\input ../escape\nend\n",
        )
        .unwrap();
        fs::write(root.join("sections/intro.tex"), "\\section{Intro}\nhello\n").unwrap();
        fs::write(root.join("sections/old.tex"), "old\n").unwrap();
        let lines = splice(root, Path::new("main.tex")).unwrap();
        let read: Vec<(String, usize)> = lines
            .iter()
            .map(|l| (l.file.display().to_string(), l.number))
            .collect();
        assert_eq!(
            read,
            [
                ("main.tex".into(), 1),
                ("main.tex".into(), 2),
                ("sections/intro.tex".into(), 1),
                ("sections/intro.tex".into(), 2),
                ("main.tex".into(), 3),
                ("main.tex".into(), 4),
                ("main.tex".into(), 5),
                ("main.tex".into(), 6),
                ("main.tex".into(), 7),
            ]
        );
    }
    #[test]
    fn headings_are_numbered_as_latex_numbers_them() {
        let lines = [
            "\\section{Introduction}\\label{sec:intro}",
            "\\section*{Notation}",
            "\\section[short]{Method {with} braces}",
            "\\subsection{Model}",
            "\\subsubsection{Detail}",
            "\\subsection{Training}",
            "\\appendix",
            "\\section{Proofs}",
            "\\subsection{Lemma",
        ];
        let labels: Vec<String> = headings(lines).iter().map(Heading::label).collect();
        assert_eq!(
            labels,
            [
                "1 Introduction",
                "Notation",
                "2 Method {with} braces",
                "2.1 Model",
                "2.1.1 Detail",
                "2.2 Training",
                "A Proofs",
                "A.1 Lemma",
            ]
        );
    }
}
