//! BibTeX export, and upgrades from arXiv preprint citations to venue records.
use crate::{curl_with, local, map, select, text};
use anyhow::{Context, Result, bail, ensure};
use serde_yaml::Value;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: String,
    pub key: String,
    /// Lowercase field names with their exact source value, e.g. `{Title}` or `aug`.
    pub fields: Vec<(String, String)>,
}
/// Missing or unreadable BibTeX must not hide the rest of the paper.
#[derive(Default)]
pub struct Metadata {
    pub authors: Vec<String>,
    pub year: Option<u16>,
}

impl Metadata {
    pub fn read(root: &Path, paper: &Value) -> Self {
        let Some(entry) = preferred(root, paper) else {
            return Self::default();
        };
        let year = entry
            .get("year")
            .or_else(|| entry.get("date"))
            .and_then(|date| date.get(..4)?.parse().ok());
        Self {
            authors: entry.authors(),
            year,
        }
    }
}

/// Best-effort metadata for display and matching. Mutating operations validate separately.
pub(crate) fn preferred(root: &Path, paper: &Value) -> Option<Entry> {
    let path = local(root, paper["citation"].as_str()?).ok()?;
    entries(&fs::read_to_string(path).ok()?)
        .ok()?
        .into_iter()
        .next()
}

impl Entry {
    pub(crate) fn authors(&self) -> Vec<String> {
        self.get("author")
            .unwrap_or_default()
            .split(" and ")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| unwrap_value(v))
    }
    pub fn render(&self) -> String {
        let mut out = format!("@{}{{{},\n", self.kind, self.key);
        for (name, value) in &self.fields {
            out.push_str(&format!("  {name} = {value},\n"));
        }
        out.push_str("}\n");
        out
    }
    /// A citation of an arXiv preprint rather than a proceedings or journal version.
    pub fn cites_preprint(&self) -> bool {
        if self.get("booktitle").is_some() {
            return false;
        }
        let kind = self.kind.to_ascii_lowercase();
        match self.get("journal") {
            _ if matches!(
                kind.as_str(),
                "misc" | "unpublished" | "online" | "preprint"
            ) =>
            {
                true
            }
            None => true,
            Some(journal) => {
                let journal = journal.to_ascii_lowercase();
                journal.contains("arxiv") || journal.contains("corr")
            }
        }
    }
}
fn unwrap_value(raw: &str) -> String {
    let raw = raw.trim();
    let inner = raw
        .strip_prefix('{')
        .and_then(|r| r.strip_suffix('}'))
        .or_else(|| raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
        .unwrap_or(raw);
    inner.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
}
impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s[self.i..].chars().next()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        Some(c)
    }
    fn ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }
    fn word(&mut self) -> &str {
        let start = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_alphanumeric() || "_-:.+/'".contains(c))
        {
            self.bump();
        }
        &self.s[start..self.i]
    }
    fn delimited(&mut self, close: char) -> Result<()> {
        let mut depth = 0usize;
        loop {
            match self.bump().context("Unterminated BibTeX value")? {
                '\\' => {
                    self.bump();
                }
                '{' => depth += 1,
                '}' if depth == 0 && close == '}' => return Ok(()),
                '}' => {
                    depth = depth.checked_sub(1).context("Unbalanced BibTeX braces")?;
                }
                c if c == close && depth == 0 => return Ok(()),
                _ => {}
            }
        }
    }
    fn value(&mut self) -> Result<String> {
        let start = self.i;
        loop {
            self.ws();
            match self.peek().context("Missing BibTeX value")? {
                '{' => {
                    self.bump();
                    self.delimited('}')?;
                }
                '"' => {
                    self.bump();
                    self.delimited('"')?;
                }
                _ => {
                    ensure!(!self.word().is_empty(), "Invalid BibTeX value");
                }
            }
            self.ws();
            if self.peek() == Some('#') {
                self.bump();
            } else {
                return Ok(self.s[start..self.i].trim().to_owned());
            }
        }
    }
    fn entry(&mut self) -> Result<Option<Entry>> {
        let Some(at) = self.s[self.i..].find('@') else {
            return Ok(None);
        };
        self.i += at + 1;
        let kind = self.word().to_owned();
        ensure!(!kind.is_empty(), "BibTeX entry has no type");
        self.ws();
        let close = match self.bump() {
            Some('{') => '}',
            Some('(') => ')',
            _ => bail!("Expected {{ after @{kind}"),
        };
        if matches!(
            kind.to_ascii_lowercase().as_str(),
            "comment" | "preamble" | "string"
        ) {
            self.delimited(close)?;
            return self.entry();
        }
        self.ws();
        let start = self.i;
        while self.peek().is_some_and(|c| c != ',' && c != close) {
            self.bump();
        }
        let key = self.s[start..self.i].trim().to_owned();
        ensure!(
            !key.is_empty() && !key.contains(char::is_whitespace),
            "BibTeX entry has no valid key"
        );
        let mut fields = Vec::new();
        loop {
            self.ws();
            match self.peek().context("Unterminated BibTeX entry")? {
                ',' => {
                    self.bump();
                }
                c if c == close => {
                    self.bump();
                    break;
                }
                _ => {
                    let name = self.word().to_ascii_lowercase();
                    ensure!(!name.is_empty(), "Invalid BibTeX field in {key}");
                    self.ws();
                    ensure!(self.bump() == Some('='), "Expected = after {name} in {key}");
                    fields.push((name, self.value()?));
                }
            }
        }
        Ok(Some(Entry { kind, key, fields }))
    }
}
pub fn entries(bib: &str) -> Result<Vec<Entry>> {
    let mut parser = Parser { s: bib, i: 0 };
    let mut out = Vec::new();
    while let Some(entry) = parser.entry()? {
        out.push(entry);
    }
    Ok(out)
}
pub(crate) fn single(bib: &str, what: &str) -> Result<Entry> {
    let mut all = entries(bib).with_context(|| format!("Cannot parse {what}"))?;
    ensure!(
        all.len() == 1,
        "{what} has {} BibTeX entries; expected one",
        all.len()
    );
    Ok(all.remove(0))
}

/// Print the selected papers' citation files as one bibliography.
pub fn export(root: &Path, catalogue: &Value, ids: Vec<String>) -> Result<String> {
    let selected = select(map(&catalogue["papers"])?, ids)?;
    warn_provisional(catalogue, &selected);
    export_selected(root, catalogue, selected, None)
}

pub(crate) fn export_shelf(root: &Path, catalogue: &Value) -> Result<String> {
    let selected = select(map(&catalogue["papers"])?, Vec::new())?;
    export_selected(root, catalogue, selected, None)
}

pub(crate) fn export_version(
    root: &Path,
    catalogue: &Value,
    ids: Vec<String>,
    version: &str,
) -> Result<String> {
    let selected = select(map(&catalogue["papers"])?, ids)?;
    warn_provisional(catalogue, &selected);
    export_selected(root, catalogue, selected, Some(version))
}
/// Warn when an export uses papers whose directory names can still change.
fn warn_provisional(catalogue: &Value, ids: &[String]) {
    let provisional: Vec<&str> = ids
        .iter()
        .filter(|id| catalogue["papers"][id.as_str()]["provisional"].as_bool() == Some(true))
        .map(String::as_str)
        .collect();
    if !provisional.is_empty() {
        eprintln!(
            "Warning: provisional IDs, whose directories may move: {}; keep them with `pegma name {}`, or review the title, author, and year before running `pegma mv <id>`",
            provisional.join(", "),
            provisional.join(" ")
        );
    }
}
fn export_selected(
    root: &Path,
    catalogue: &Value,
    selected: Vec<String>,
    version: Option<&str>,
) -> Result<String> {
    let mut out = String::new();
    let mut keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in selected {
        let path = text(&catalogue["papers"][&id]["citation"])?;
        let paper = &catalogue["papers"][&id];
        let bib = if let Some(version) = version {
            crate::citations::selected(root, paper, version)?
        } else {
            fs::read_to_string(local(root, path)?)?
        };
        for entry in entries(&bib).with_context(|| format!("Cannot parse {path}"))? {
            keys.entry(entry.key.to_lowercase())
                .or_default()
                .push(id.clone());
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(bib.trim_end());
        out.push('\n');
    }
    let duplicates: Vec<_> = keys
        .iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(key, ids)| format!("{key} ({})", ids.join(", ")))
        .collect();
    ensure!(
        duplicates.is_empty(),
        "Duplicate citation keys: {}",
        duplicates.join("; ")
    );
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Venue {
    /// A NeurIPS or ICLR proceedings BibTeX file.
    Bibtex(String),
    /// A PMLR abstract page, whose BibTeX is embedded in the HTML.
    Pmlr(String),
    /// An OpenReview submission, whose citation needs a signed-in session.
    OpenReview(String),
    /// A DOI resolved with content negotiation.
    Doi(String),
}
impl Venue {
    pub fn parse(url: &str) -> Option<Self> {
        let rest = url.trim().strip_prefix("https://")?;
        let (host, path) = rest.split_once('/')?;
        let path = path.split(['?', '#']).next()?;
        let segments: Vec<_> = path.split('/').collect();
        match host {
            "proceedings.neurips.cc"
            | "papers.neurips.cc"
            | "papers.nips.cc"
            | "proceedings.iclr.cc" => {
                let index = segments
                    .iter()
                    .position(|s| matches!(*s, "hash" | "file"))?;
                let year = segments.get(index.checked_sub(1)?)?;
                let hash = segments.get(index + 1)?.split('-').next()?;
                (year.len() == 4
                    && year.bytes().all(|b| b.is_ascii_digit())
                    && hash.len() == 32
                    && hash.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| {
                    Self::Bibtex(format!(
                        "https://{host}/paper_files/paper/{year}/file/{hash}-Bibtex.bib"
                    ))
                })
            }
            "proceedings.mlr.press" => {
                let volume = segments.first()?;
                let name = segments.get(1)?.trim_end_matches(".html");
                let ok = |s: &str| {
                    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                };
                (volume.starts_with('v') && ok(volume) && ok(name)).then(|| {
                    Self::Pmlr(format!(
                        "https://proceedings.mlr.press/{volume}/{name}.html"
                    ))
                })
            }
            "drops.dagstuhl.de" => crate::dagstuhl::paper_doi(url).map(Self::Doi),
            "doi.org" | "dx.doi.org" => {
                let doi = path;
                // arXiv, Zenodo and figshare DOIs name preprints, software or data.
                let archive = ["10.48550/", "10.5281/", "10.6084/"]
                    .iter()
                    .any(|prefix| doi.to_ascii_lowercase().starts_with(prefix));
                (doi.starts_with("10.") && doi.contains('/') && !archive)
                    .then(|| Self::Doi(doi.to_owned()))
            }
            _ => crate::openreview::forum_id(url).map(Self::OpenReview),
        }
    }
    fn rank(&self) -> u8 {
        match self {
            Self::Bibtex(_) | Self::Pmlr(_) => 0,
            Self::OpenReview(_) => 1,
            Self::Doi(_) => 2,
        }
    }
    pub fn url(&self) -> String {
        match self {
            Self::Bibtex(url) | Self::Pmlr(url) => url.clone(),
            Self::OpenReview(id) => crate::openreview::forum_url(id),
            Self::Doi(doi) => format!("https://doi.org/{doi}"),
        }
    }
}
fn html_text(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}
fn pmlr_bibtex(html: &str) -> Result<String> {
    let start = html
        .find(r#"id="bibtex">"#)
        .context("PMLR page has no BibTeX block")?
        + r#"id="bibtex">"#.len();
    let end = html[start..]
        .find("</code>")
        .context("PMLR BibTeX block is unterminated")?;
    Ok(html_text(&html[start..start + end]))
}
/// Share a lazily initialized OpenReview client across citation lookups.
pub(crate) type Session = std::cell::OnceCell<Option<crate::openreview::Client>>;
pub(crate) fn fetch(root: &Path, venue: &Venue, session: &Session) -> Result<Entry> {
    let body = match venue {
        Venue::OpenReview(id) => {
            let client = session
                .get_or_init(|| crate::openreview::Client::from_env(root))
                .as_ref()
                .with_context(|| {
                    format!(
                        "OpenReview requires signing in: set {}",
                        crate::openreview::CREDENTIALS
                    )
                })?;
            let submission = client.submission(id)?;
            let venue = submission.venue.as_deref().unwrap_or("no venue");
            ensure!(
                crate::openreview::venue_label(venue).is_some(),
                "OpenReview lists this as {venue:?}, not an accepted paper"
            );
            match submission.citation("openreview") {
                Some(body) => body,
                None => {
                    println!(
                        "OpenReview provides no BibTeX; retaining a reference from its submission metadata"
                    );
                    crate::add::reviewed_bibtex("openreview", &submission, venue)
                }
            }
        }
        Venue::Bibtex(url) => curl_with(root, url, None, &[])?,
        Venue::Pmlr(url) => pmlr_bibtex(&curl_with(root, url, None, &[])?)?,
        Venue::Doi(_) => curl_with(
            root,
            &venue.url(),
            None,
            &["--header", "Accept: application/x-bibtex; charset=utf-8"],
        )?,
    };
    let mut entry = single(&body, &venue.url())?;
    ensure!(
        entry.get("title").is_some() && entry.get("author").is_some(),
        "{} returned BibTeX without a title or authors",
        venue.url()
    );
    entry.fields.retain(|(name, _)| name != "abstract");
    Ok(entry)
}
/// Titles sharing this fraction of their words may name one paper, retitled.
pub const SIMILAR: f64 = 0.6;
/// The fraction of distinct words two titles share.
pub fn title_similarity(a: &str, b: &str) -> f64 {
    let words = |t: &str| -> std::collections::BTreeSet<String> {
        t.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (a, b) = (words(a), words(b));
    a.intersection(&b).count() as f64 / a.union(&b).count().max(1) as f64
}
pub fn comparable(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
/// Keep the existing cite key and the arXiv identity so documents keep compiling.
pub fn upgraded(old: &Entry, mut new: Entry) -> Entry {
    new.key = old.key.clone();
    for name in ["eprint", "archiveprefix", "primaryclass"] {
        if new.get(name).is_none()
            && let Some((_, value)) = old.fields.iter().find(|(n, _)| n == name)
        {
            new.fields.push((name.into(), value.clone()));
        }
    }
    new
}

/// The venue record `--upgrade` would use: proceedings sources before DOIs, then a
/// DOI in the citation itself. Code archives such as sources.code_archive are skipped.
pub fn recorded_venue(paper: &Value, citation: &Entry) -> Result<Option<Venue>> {
    let mut venues = Vec::new();
    for (kind, url) in map(&paper["sources"])? {
        if text(kind)?.starts_with("code") {
            continue;
        }
        venues.extend(url.as_str().and_then(Venue::parse));
    }
    venues.extend(
        citation
            .get("doi")
            .map(|doi| doi.replace('\\', ""))
            .and_then(|doi| Venue::parse(&format!("https://doi.org/{doi}"))),
    );
    venues.sort_by_key(Venue::rank);
    Ok(venues.into_iter().next())
}
/// A citation that still cites arXiv although a venue record is known.
pub fn upgradeable(root: &Path, paper: &Value) -> Result<bool> {
    let path = text(&paper["citation"])?;
    let Ok(citation) = single(&fs::read_to_string(local(root, path)?)?, path) else {
        return Ok(false);
    };
    Ok(citation.cites_preprint() && recorded_venue(paper, &citation)?.is_some())
}
pub fn upgrade(
    root: &Path,
    catalogue: &Value,
    dry: bool,
    from: Option<String>,
    ids: Vec<String>,
) -> Result<()> {
    let explicit = match &from {
        Some(url) => {
            ensure!(ids.len() == 1, "--from applies to exactly one paper ID");
            Some(Venue::parse(url).context(
                "--from expects a NeurIPS or ICLR proceedings URL, a PMLR page, an OpenReview page, or a doi.org URL",
            )?)
        }
        None => None,
    };
    let named = !ids.is_empty();
    let session = Session::new();
    for id in select(map(&catalogue["papers"])?, ids)? {
        let paper = &catalogue["papers"][&id];
        let path = text(&paper["citation"])?;
        let old = single(&fs::read_to_string(local(root, path)?)?, path)?;
        if explicit.is_none() && !old.cites_preprint() {
            if named {
                println!("{id}: already cites a published version; skipped");
            }
            continue;
        }
        let venue = match &explicit {
            Some(v) => v.clone(),
            None => {
                let Some(v) = recorded_venue(paper, &old)? else {
                    println!(
                        "{id}: no NeurIPS, ICLR, PMLR, OpenReview or DOI source recorded; skipped"
                    );
                    continue;
                };
                v
            }
        };
        if matches!(venue, Venue::OpenReview(_))
            && session
                .get_or_init(|| crate::openreview::Client::from_env(root))
                .is_none()
        {
            println!(
                "{id}: its citation would come from OpenReview; set {} to sign in; skipped",
                crate::openreview::CREDENTIALS
            );
            continue;
        }
        let new = match fetch(root, &venue, &session) {
            Ok(new) => upgraded(&old, new),
            Err(error) => {
                println!("{id}: {error:#}; skipped");
                continue;
            }
        };
        let expected = comparable(&old.get("title").unwrap_or_default());
        let found = comparable(&new.get("title").unwrap_or_default());
        if expected != found && comparable(text(&paper["title"])?) != found {
            let message = format!(
                "{id}: title from {} differs: {:?}",
                venue.url(),
                new.get("title").unwrap_or_default()
            );
            if explicit.is_none() {
                println!("{message}; skipped (pass --from to accept)");
                continue;
            }
            println!("{message}; accepted because --from was given");
        }
        println!(
            "{id}: {path} -> @{} from {}{}",
            new.kind,
            venue.url(),
            if dry { " (preview)" } else { "" }
        );
        if dry {
            print!("{}", new.render());
            continue;
        }
        crate::citations::clean(root, paper)?;
        crate::citations::promote(root, paper, &new, &venue.url())?;
    }
    Ok(())
}
/// Add a source's citation without changing the user's preferred version.
pub(crate) fn record_version(
    root: &Path,
    catalogue: &Value,
    id: &str,
    source: &str,
    dry: bool,
) -> Result<()> {
    let paper = crate::citations::paper(catalogue, id)?;
    let path = local(root, text(&paper["citation"])?)?;
    let preferred = fs::read_to_string(&path)?;
    let key = single(&preferred, "preferred citation")?.key;
    let mut history = crate::citations::History::load(root, paper)?;
    let mut entry = if let Ok(reference) = crate::arxiv::Reference::parse(source) {
        let feed = crate::arxiv::query(root, &[reference.identifier()])?;
        let meta = crate::arxiv::metadata(&feed, &reference)?;
        single(&crate::add::bibtex(&key, &meta), "arXiv citation")?
    } else {
        let venue = Venue::parse(source)
            .context("--record expects an arXiv, proceedings, PMLR, OpenReview or DOI URL")?;
        fetch(root, &venue, &Session::new())?
    };
    entry.key = key;
    let found = comparable(&entry.get("title").unwrap_or_default());
    if found != comparable(text(&paper["title"])?) {
        println!(
            "{id}: source title differs; accepted because --from was given: {:?}",
            entry.get("title").unwrap_or_default()
        );
    }
    let version = history.add(&entry.render(), Some(source), paper)?;
    if !dry {
        crate::citations::clean(root, paper)?;
        crate::citations::install(root, paper, &history, &preferred)?;
    }
    println!(
        "{id}: retained citation {version}; preferred remains {}{}",
        history.preferred,
        if dry { " (preview)" } else { "" }
    );
    if dry {
        print!("{}", entry.render());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_quoted_braced_bare_and_concatenated_values() {
        let bib = "% comment\n@String{x = \"y\"}\n@InProceedings{pmlr-v202-ma23c,\n  title = \t {Graph {GRIT} \\{x\\}},\n author={A and B}, month = aug, note = \"a\" # {b},\n year = 2023\n}\n";
        let all = entries(bib).unwrap();
        assert_eq!(all.len(), 1);
        let e = &all[0];
        assert_eq!(e.key, "pmlr-v202-ma23c");
        assert_eq!(e.get("title").unwrap(), "Graph {GRIT} \\{x\\}");
        assert_eq!(e.fields[2], ("month".into(), "aug".into()));
        assert_eq!(e.fields[3].1, "\"a\" # {b}");
        assert_eq!(e.get("year").unwrap(), "2023");
        assert_eq!(entries(&e.render()).unwrap()[0], *e);
        assert!(entries("@misc{broken, title = {unbalanced}").is_err());
        assert!(entries("@misc{, title = {x}}").is_err());
    }
    #[test]
    fn detects_preprint_citations() {
        let preprint = |bib: &str| entries(bib).unwrap()[0].cites_preprint();
        assert!(preprint("@misc{a, title={T}, eprint={1}}"));
        assert!(preprint(
            "@article{a, journal={arXiv preprint arXiv:2602.01553}}"
        ));
        assert!(preprint("@article{a, journal={CoRR}}"));
        assert!(!preprint(
            "@article{a, journal={Nature Communications}, eprint={2402.10793}}"
        ));
        assert!(!preprint(
            "@inproceedings{a, booktitle={ICML}, archivePrefix={arXiv}}"
        ));
    }
    #[test]
    fn venue_urls() {
        assert_eq!(
            Venue::parse("https://proceedings.neurips.cc/paper_files/paper/2024/hash/85970f7bbc821852c1d17052b88c2451-Abstract-Conference.html"),
            Some(Venue::Bibtex("https://proceedings.neurips.cc/paper_files/paper/2024/file/85970f7bbc821852c1d17052b88c2451-Bibtex.bib".into()))
        );
        assert_eq!(
            Venue::parse("https://proceedings.neurips.cc/paper/2018/hash/53f0d7c537d99b3824f0f99d62ea2428-Abstract.html"),
            Some(Venue::Bibtex("https://proceedings.neurips.cc/paper_files/paper/2018/file/53f0d7c537d99b3824f0f99d62ea2428-Bibtex.bib".into()))
        );
        assert_eq!(
            Venue::parse("https://proceedings.mlr.press/v202/ma23c/ma23c.pdf"),
            Some(Venue::Pmlr(
                "https://proceedings.mlr.press/v202/ma23c.html".into()
            ))
        );
        assert_eq!(
            Venue::parse("https://openreview.net/forum?id=sNFLN3itAd"),
            Some(Venue::OpenReview("sNFLN3itAd".into()))
        );
        assert_eq!(
            Venue::parse("https://doi.org/10.1145/3580305.3599314"),
            Some(Venue::Doi("10.1145/3580305.3599314".into()))
        );
        for url in [
            "https://doi.org/10.48550/arXiv.2305.17310",
            "https://doi.org/10.5281/zenodo.15019863",
            "https://arxiv.org/abs/2305.17310",
            "http://proceedings.mlr.press/v202/ma23c.html",
            "https://proceedings.mlr.press/v202/../x.html",
        ] {
            assert_eq!(Venue::parse(url), None, "{url}");
        }
    }
    #[test]
    fn pmlr_html_and_upgrade_preserve_key_and_arxiv_identity() {
        let html = r#"<code class="citecode" id="bibtex">@InProceedings{pmlr-v1-a,
  title = {A &amp; B}, author = {X}, abstract = {Long}
}</code>"#;
        let new = single(&pmlr_bibtex(html).unwrap(), "page").unwrap();
        assert_eq!(new.get("title").unwrap(), "A & B");
        let old = single(
            "@misc{mine, title={A \\& B}, eprint={2401.00001}, archivePrefix={arXiv}}",
            "old",
        )
        .unwrap();
        let mut fetched = new.clone();
        fetched.fields.retain(|(n, _)| n != "abstract");
        let merged = upgraded(&old, fetched);
        assert_eq!(merged.key, "mine");
        assert_eq!(merged.get("eprint").unwrap(), "2401.00001");
        assert!(merged.get("abstract").is_none());
        assert_eq!(comparable("A \\& B"), comparable("A & B"));
    }
}
