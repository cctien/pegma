//! Import a paper without overwriting existing collection content.
use super::{
    arxiv::{self, Metadata, Reference},
    bib, books, clean, curl, documents, doi, findcode,
    identity::{self, Identifier},
    local, map, openreview,
    repository::{self, Repository},
    run, save, seq, text, validate_pdf, web,
};
use anyhow::{Context, Result, ensure};
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_yaml::{Mapping, Value};
use std::{fs, path::Path};

#[derive(Args, Clone, Default)]
pub struct Add {
    /// Paper and GitHub URLs, a web page URL, an ISBN or book URL, or a one-entry .bib file.
    /// A book can include its PDF as a file or URL.
    #[arg(required_unless_present = "bib", value_name = "SOURCE")]
    pub urls: Vec<String>,
    /// Import every entry of a BibTeX file (from Zotero, Google Scholar, …) that
    /// names an arXiv ID, DOI, ISBN or OpenReview page, and every @book entry, with
    /// inferred IDs and the original cite keys.
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with_all = ["urls", "method", "related", "role"]
    )]
    pub bib: Option<std::path::PathBuf>,
    /// Method name, repeatable; omitted rather than inferred from the title.
    #[arg(long)]
    pub method: Vec<String>,
    /// Existing related paper ID, repeatable.
    #[arg(long, add = ArgValueCandidates::new(crate::complete::papers))]
    pub related: Vec<String>,
    /// Preview the import without changing collection files.
    #[arg(long)]
    pub dry_run: bool,
    /// How the given repositories relate to the paper (default: reference).
    #[arg(long, value_enum)]
    pub role: Option<repository::Role>,
    /// The catalogued paper this is, when no identifier shows it, such as an arXiv
    /// preprint of a paper added by its title-matched published version; its URLs,
    /// PDF and code are added to that paper.
    #[arg(
        long,
        value_name = "PAPER",
        conflicts_with_all = ["new", "bib", "method"],
        add = ArgValueCandidates::new(crate::complete::papers)
    )]
    pub same_as: Option<String>,
    /// Add a separate work, although a catalogued one has the same title.
    #[arg(long, conflicts_with = "bib")]
    pub new: bool,
    /// A book, given as a local PDF or a PDF URL alone, or a .bib entry of a type
    /// such as @misc or @techreport; implied by an ISBN, a Google Books URL, a
    /// book's DOI or a @book entry.
    #[arg(long, help_heading = "Books")]
    pub book: bool,
    /// A book's title, when it has no ISBN, Google Books URL or DOI, or to
    /// correct theirs; or a web page's, to correct the page's own.
    #[arg(long, help_heading = "Books and web pages")]
    pub title: Option<String>,
    /// A book's or web page's author; repeatable.
    #[arg(long, help_heading = "Books and web pages")]
    pub author: Vec<String>,
    /// A book's year of publication.
    #[arg(long, help_heading = "Books")]
    pub year: Option<String>,
    /// A book's publisher, such as "Springer" or "MIT Press".
    #[arg(long, help_heading = "Books")]
    pub publisher: Option<String>,
    /// A book's edition, such as "2nd edition".
    #[arg(long, help_heading = "Books")]
    pub edition: Option<String>,
    /// Add the URL as a web page, which a URL alone that names no paper, book or
    /// code already is; needed only for a page on a paper site.
    #[arg(
        long,
        help_heading = "Web pages",
        conflicts_with_all = ["bib", "book", "same_as", "role", "year", "publisher", "edition"]
    )]
    pub web: bool,
    /// A web page's publication date, YYYY-MM-DD, when the page gives none or a wrong one.
    #[arg(long, help_heading = "Web pages")]
    pub date: Option<String>,
    /// Record a web page without saving its article.
    #[arg(long, help_heading = "Web pages")]
    pub no_save: bool,
    /// The BibTeX entry being added, from a .bib file given as a URL or --bib.
    #[arg(skip)]
    pub entry: Option<Box<bib::Entry>>,
    /// Shelves to include what this adds in, besides the shelf it runs in.
    #[command(flatten)]
    pub targets: crate::shelf::named::Targets,
}
/// Check a paper ID, which names its directory and cite key and is typed in a
/// shell: lowercase letters, digits, and `_ - + .`, starting with a letter. Other
/// characters break a path (`/`), a `\cite` (`, % # & $ ^ { } ~ \`), or a shell
/// expansion of IDs (`* ? [`), and capitals collide on case-insensitive filesystems.
pub(crate) fn key(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 100
        || !value.as_bytes()[0].is_ascii_lowercase()
        || !value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'+' | b'.')
        })
    {
        return Err(
            "Use 1–100 lowercase letters, digits, and _ - + ., starting with a letter".into(),
        );
    }
    Ok(value.into())
}
/// Text as an ID spells it: accents folded to ASCII, lowercase, whitespace as `_`,
/// and characters other than letters, digits, and `_ - + .` dropped.
pub(crate) fn spell(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::new();
    for c in text.nfkd() {
        if c.is_whitespace() || c == '_' {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
        } else if c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.') {
            out.push(c.to_ascii_lowercase());
        }
    }
    out.trim_end_matches('_').to_owned()
}
pub(crate) fn infer_id(title: &str, authors: &[String], year: Option<&str>) -> Result<Name> {
    let slug = title_name(title).unwrap_or_else(|| title_words(title, 3));
    let slug = slug.trim_start_matches(['_', '-', '.']);
    ensure!(
        !slug.is_empty(),
        "Cannot infer an ID from the title {title:?}"
    );
    let family = first_family(authors);
    let id = match &family {
        Some(family) => format!("{family}{}_{slug}", year.unwrap_or_default()),
        None => slug.to_owned(),
    };
    key(&id).map_err(|error| anyhow::anyhow!("The title and metadata infer ID {id:?}: {error}"))?;
    Ok(Name {
        id,
        provisional: family.is_none() || year.is_none(),
    })
}

fn validate_related(c: &Value, args: &Add) -> Result<()> {
    for related in &args.related {
        ensure!(
            map(&c["papers"])?.contains_key(Value::String(related.clone())),
            "Unknown related paper: {related}"
        );
    }
    Ok(())
}
/// The title's first `n` words, spelled for an ID and joined by `_`.
fn title_words(title: &str, n: usize) -> String {
    title
        .split_whitespace()
        .map(spell)
        .filter(|word| !word.is_empty())
        .take(n)
        .collect::<Vec<_>>()
        .join("_")
}
/// Words that title a kind of paper rather than name a method, as in "Position: …".
const KINDS: [&str; 8] = [
    "introduction",
    "note",
    "overview",
    "perspective",
    "position",
    "review",
    "survey",
    "tutorial",
];
/// The name a title gives before its colon, as in "MPLP: Linear-time …" or
/// "Labeling Trick: …": one to three words, each starting with a capital or a
/// digit, of letters, digits, and `- + .`, and not a single word in `KINDS`.
fn title_name(title: &str) -> Option<String> {
    let (name, _) = title.split_once(':')?;
    let words: Vec<&str> = name.split_whitespace().collect();
    let named = (1..=3).contains(&words.len())
        && words.iter().all(|word| {
            word.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit())
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))
        })
        && !(words.len() == 1 && KINDS.contains(&words[0].to_lowercase().as_str()));
    named.then(|| spell(name))
}
/// The first author's family name, spelled for an ID: before the comma in
/// "Lovelace, Ada", else the last word ("Ada Lovelace").
pub(crate) fn first_family(authors: &[String]) -> Option<String> {
    let author = authors.first()?;
    let family = match author.split_once(',') {
        Some((family, _)) => family,
        None => author.split_whitespace().last()?,
    };
    Some(spell(family)).filter(|family| key(family).is_ok())
}
/// The first four-digit year, 1900–2099, in `text`.
fn year_in(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 4 && (w.starts_with("19") || w.starts_with("20")))
        .map(str::to_owned)
}
/// A new paper's ID, and whether it is provisional: whether its author or year is missing.
pub(crate) struct Name {
    pub id: String,
    pub provisional: bool,
}
pub(crate) fn require_unused_id(catalogue: &Value, id: &str) -> Result<()> {
    if let Some(paper) = map(&catalogue["papers"])?.get(id) {
        anyhow::bail!(
            "Inferred paper ID {id} is already used by {:?}. Compare the titles, authors, and dates of both works.",
            text(&paper["title"])?
        );
    }
    Ok(())
}

fn claim(root: &Path, catalogue: &Value, name: Name) -> Result<Name> {
    let id = &name.id;
    require_unused_id(catalogue, id)?;
    let destination = root.join("papers").join(id);
    match destination.symlink_metadata() {
        Ok(_) => anyhow::bail!(
            "Inferred paper ID {id} would use the occupied path papers/{id}. Inspect that directory before retrying"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot inspect {}", destination.display()));
        }
    }
    if name.provisional {
        println!(
            "{id} is a provisional ID. Review the author and year, or accept it with `pegma name {id}`"
        );
    }
    Ok(name)
}

/// Family names, compared without case or accents: "Ada Lovelace" and
/// "Lovelace, Ada" both give "lovelace".
fn families(authors: &[String]) -> Vec<String> {
    authors
        .iter()
        .filter_map(|name| {
            let family = match name.split_once(',') {
                Some((family, _)) => family,
                None => name.split_whitespace().last()?,
            };
            Some(bib::comparable(family)).filter(|f| !f.is_empty())
        })
        .collect()
}
/// The authors a record's citation names.
fn cited_authors(root: &Path, paper: &Value) -> Vec<String> {
    paper["citation"]
        .as_str()
        .and_then(|path| fs::read_to_string(local(root, path).ok()?).ok())
        .and_then(|body| bib::entries(&body).ok()?.into_iter().next())
        .and_then(|entry| entry.get("author"))
        .map(|names| names.split(" and ").map(str::to_owned).collect())
        .unwrap_or_default()
}
/// The catalogued work that one with this title, identifiers, edition and authors
/// is (see `identity`). A same-titled record is another work when an identifier
/// or edition says so, or when the first authors differ; the same work when the
/// first authors agree. When authors are unavailable the user decides with
/// `--same-as` or `--new`.
fn same_work(
    root: &Path,
    c: &Value,
    args: &Add,
    title: &str,
    ours: &[Identifier],
    edition: Option<u32>,
    authors: &[String],
) -> Result<Option<String>> {
    let wanted = bib::comparable(title);
    let our_first = families(authors).into_iter().next();
    let mut undecided = Vec::new();
    for (key, paper) in map(&c["papers"])? {
        if paper["title"].as_str().map(bib::comparable).as_deref() != Some(&wanted) {
            continue;
        }
        let key = text(key)?;
        if let Some(why) = identity::differs(paper, ours, edition) {
            println!("{key} has the same title but is another work ({why})");
            continue;
        }
        let their_first = families(&cited_authors(root, paper)).into_iter().next();
        match (&their_first, &our_first) {
            (Some(a), Some(b)) if a != b => {
                println!("{key} has the same title but another first author");
            }
            (Some(_), Some(_)) if !args.new => {
                println!("Already catalogued as {key} (same title and first author).");
                return Ok(Some(key.to_owned()));
            }
            _ if !args.new
                && args.entry.is_some()
                && paper["citation"]
                    .as_str()
                    .and_then(|citation| local(root, citation).ok())
                    .and_then(|path| fs::read_to_string(path).ok())
                    .and_then(|body| bib::single(&body, "preferred citation").ok())
                    .as_ref()
                    == args.entry.as_deref() =>
            {
                println!("Already catalogued as {key} (same BibTeX entry).");
                return Ok(Some(key.to_owned()));
            }
            _ => undecided.push(key.to_owned()),
        }
    }
    match undecided.first() {
        Some(key) if !args.new => anyhow::bail!(
            "{key} has the same title, {title:?}, and nothing tells them apart. \
             If this is {key}, add it with --same-as {key}; if it is another work, with --new"
        ),
        _ => Ok(None),
    }
}
/// A catalogued paper holding this DOI, or recording it in its citation.
fn same_doi(root: &Path, c: &Value, doi: &str) -> Result<Option<String>> {
    if let Some(id) = holder(c, &doi::url(doi))? {
        return Ok(Some(id));
    }
    let doi = doi.trim().to_lowercase();
    for (key, paper) in map(&c["papers"])? {
        let in_citation = paper["citation"]
            .as_str()
            .and_then(|path| fs::read_to_string(local(root, path).ok()?).ok())
            .and_then(|body| bib::entries(&body).ok())
            .is_some_and(|entries| {
                entries.iter().any(|e| {
                    e.get("doi")
                        .is_some_and(|d| d.replace('\\', "").to_lowercase() == doi)
                })
            });
        if in_citation {
            return Ok(Some(text(key)?.to_owned()));
        }
    }
    Ok(None)
}
/// Say when another paper's title is close to a new one's: versions of a paper
/// are often retitled, which exact matching cannot catch.
fn warn_similar(c: &Value, id: &str, title: &str) -> Result<()> {
    for (key, paper) in map(&c["papers"])? {
        let key = text(key)?;
        let Some(other) = paper["title"].as_str().filter(|_| key != id) else {
            continue;
        };
        if bib::title_similarity(title, other) >= bib::SIMILAR {
            println!(
                "Warning: {id}'s title is close to {key}'s ({other:?}); if they are one paper, run pegma merge {key} {id}"
            );
        }
    }
    Ok(())
}
/// The record holding the identifier `url` names.
fn holder(c: &Value, url: &str) -> Result<Option<String>> {
    match Identifier::parse(url) {
        Some(id) => identity::owner(c, &id),
        None => Ok(None),
    }
}
fn strings(values: &[String]) -> Value {
    let mut unique = Vec::new();
    for value in values {
        if !unique.contains(value) {
            unique.push(value.clone());
        }
    }
    Value::Sequence(unique.into_iter().map(Value::String).collect())
}
/// `html` is whether arXiv has HTML, and if so whether its Markdown is kept.
fn record(
    id: &str,
    meta: &Metadata,
    args: &Add,
    source_hash: Option<&str>,
    html: Option<bool>,
) -> Result<Value> {
    let dir = format!("papers/{id}");
    let version = meta.reference.version.expect("validated arXiv version");
    let mut sources = Mapping::new();
    sources.insert("arxiv".into(), meta.reference.url().into());
    // arXiv DOIs are author-supplied links to the published version.
    if let Some(doi) = meta.doi.as_deref().filter(|d| d.starts_with("10.")) {
        sources.insert(
            "published_version".into(),
            format!("https://doi.org/{doi}").into(),
        );
    }
    let mut document = Mapping::new();
    for (k, v) in [
        (
            "path",
            format!(
                "{dir}/{}",
                crate::documents::preprint_filename(&meta.title, &meta.reference)?
            ),
        ),
        (
            "version",
            format!("arXiv v{version}, {}", &meta.updated[..10]),
        ),
        ("source", meta.reference.pdf_url()),
    ] {
        document.insert(k.into(), v.into());
    }
    document.insert("arxiv".into(), crate::documents::metadata(&meta.reference));
    if let Some(hash) = source_hash {
        let path = format!(
            "{dir}/source/arxiv-{}v{version}",
            meta.reference.id.replace('/', "-")
        );
        document.insert(
            "tex_source".into(),
            crate::source::metadata(&path, &meta.reference, hash),
        );
    }
    if let Some(kept) = html {
        let path = format!("{dir}/html/{}", crate::html::file_name(&meta.reference)?);
        document.insert(
            "html".into(),
            crate::html::metadata(&meta.reference, kept.then_some(path.as_str())),
        );
    }
    let mut paper = Mapping::new();
    for (k, v) in [
        ("title", meta.title.clone()),
        ("directory", dir.clone()),
        ("citation", format!("{dir}/citation.bib")),
    ] {
        paper.insert(k.into(), v.into());
    }
    insert_abstract(&mut paper, &meta.summary);
    paper.insert("methods".into(), strings(&args.method));
    paper.insert("sources".into(), Value::Mapping(sources));
    paper.insert(
        "documents".into(),
        Value::Sequence(vec![Value::Mapping(document)]),
    );
    paper.insert("implementations".into(), Value::Sequence(Vec::new()));
    paper.insert("related".into(), strings(&args.related));
    Ok(Value::Mapping(paper))
}
// Metadata is text, not trusted BibTeX syntax. Escape each character once.
pub(crate) fn bib_text(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '\\' => "\\textbackslash{}".into(),
            '{' => "\\{".into(),
            '}' => "\\}".into(),
            '%' | '&' | '_' | '#' | '$' => format!("\\{c}"),
            '~' => "\\textasciitilde{}".into(),
            '^' => "\\textasciicircum{}".into(),
            c => c.to_string(),
        })
        .collect()
}
pub(crate) fn bibtex(id: &str, meta: &Metadata) -> String {
    let authors = meta
        .authors
        .iter()
        .map(|a| bib_text(a))
        .collect::<Vec<_>>()
        .join(" and ");
    let mut fields = vec![
        ("title", format!("{{{}}}", bib_text(&meta.title))),
        ("author", authors),
        ("year", meta.published[..4].into()),
        ("eprint", meta.reference.id.clone()),
        ("archivePrefix", "arXiv".into()),
        ("primaryClass", bib_text(&meta.primary_category)),
        (
            "url",
            format!(
                "{}v{}",
                meta.reference.url(),
                meta.reference
                    .version
                    .expect("arXiv metadata names its version, which the feed parser ensures")
            ),
        ),
        ("date", meta.published[..10].into()),
        ("keywords", bib_text(&meta.categories.join(", "))),
    ];
    let mut note = format!(
        "arXiv v{}, updated {}",
        meta.reference
            .version
            .expect("arXiv metadata names its version, which the feed parser ensures"),
        &meta.updated[..10]
    );
    if let Some(journal) = &meta.journal_ref {
        note.push_str(&format!("; journal reference: {journal}"));
    }
    fields.push(("note", bib_text(&note)));
    if let Some(doi) = &meta.doi {
        fields.push(("doi", bib_text(doi)));
    }
    format!(
        "@misc{{{id},\n{}\n}}\n",
        fields
            .into_iter()
            .map(|(k, v)| format!("  {k} = {{{v}}},"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}
// On ordinary I/O failures remove only the new directory we created. Never replace
// a pre-existing paper directory. The catalogue is replaced atomically, last.
fn publish(
    root: &Path,
    c: &mut Value,
    original: &[u8],
    name: &Name,
    staged: &Path,
    mut paper: Value,
) -> Result<()> {
    let id = name.id.as_str();
    if name.provisional {
        paper["provisional"] = true.into();
    }
    ensure!(
        fs::read(root.join("catalogue.yaml"))? == original,
        "catalogue.yaml changed during import; retry using the updated catalogue"
    );
    let destination = root.join(format!("papers/{id}"));
    fs::create_dir(&destination).with_context(|| {
        format!(
            "Cannot create {}; no files overwritten",
            destination.display()
        )
    })?;
    let mut next = c.clone();
    next["papers"]
        .as_mapping_mut()
        .context("Expected papers mapping")?
        .insert(id.into(), paper);
    let result = (|| {
        for file in fs::read_dir(staged)? {
            let file = file?;
            fs::rename(file.path(), destination.join(file.file_name()))?;
        }
        super::validate(root, &next)?;
        ensure!(
            fs::read(root.join("catalogue.yaml"))? == original,
            "catalogue.yaml changed during import; retry using the updated catalogue"
        );
        save(root, &next)
    })();
    if let Err(error) = result {
        fs::remove_dir_all(&destination)
            .context("Import failed; could not remove the new paper directory")?;
        return Err(error);
    }
    *c = next;
    Ok(())
}
/// What one `add` names: at most one arXiv and one OpenReview URL for a paper, and
/// any number of GitHub repositories.
#[derive(Default)]
struct Urls {
    arxiv: Option<Reference>,
    forum: Option<String>,
    doi: Option<String>,
    isbn: Option<String>,
    /// A Google Books volume ID.
    google: Option<String>,
    /// A book's PDF: a local file or a URL no other kind claims.
    file: Option<String>,
    proceedings: Vec<String>,
    repos: Vec<Repository>,
}
fn classify(urls: &[String]) -> Result<Urls> {
    let mut out = Urls::default();
    for url in urls {
        if let Ok(repo) = Repository::parse(url) {
            if !out.repos.iter().any(|r| r.identity() == repo.identity()) {
                out.repos.push(repo);
            }
        } else if let Some(forum) = openreview::forum_id(url) {
            ensure!(
                out.forum.as_ref().is_none_or(|f| *f == forum),
                "Several OpenReview URLs; add one paper at a time"
            );
            out.forum = Some(forum);
        } else if let Some(doi) = doi::reference(url).filter(|d| doi::arxiv_id(d).is_none()) {
            ensure!(
                out.doi.as_ref().is_none_or(|d| *d == doi),
                "Several DOIs; add one paper at a time"
            );
            out.doi = Some(doi);
        } else if let Some(page) = crate::attach::proceedings_source(url)? {
            if !out.proceedings.contains(&page) {
                out.proceedings.push(page);
            }
        } else if let Some(isbn) = books::parse(url) {
            ensure!(
                out.isbn.as_ref().is_none_or(|i| *i == isbn),
                "Several ISBNs; add one book at a time"
            );
            out.isbn = Some(isbn);
        } else if let Some(id) = books::google_id(url) {
            ensure!(
                out.google.as_ref().is_none_or(|g| *g == id),
                "Several Google Books URLs; add one book at a time"
            );
            out.google = Some(id);
        } else if Path::new(url).is_file()
            || (url.starts_with("https://")
                && Reference::parse(url).is_err()
                && doi::parse(url).is_none())
        {
            ensure!(out.file.is_none(), "Several files; add one book at a time");
            out.file = Some(url.clone());
        } else {
            // An arXiv DOI names the arXiv paper itself.
            let url = match doi::parse(url).as_deref().and_then(doi::arxiv_id) {
                Some(id) => format!("https://arxiv.org/abs/{id}"),
                None => url.clone(),
            };
            let reference = Reference::parse(&url).with_context(|| {
                format!(
                    "Expected an arXiv, OpenReview, DOI, ISBN, Google Books or GitHub URL, or a PDF file: {url}"
                )
            })?;
            ensure!(
                out.arxiv.as_ref().is_none_or(|r| r.id == reference.id),
                "Several arXiv URLs; add one paper at a time"
            );
            out.arxiv = Some(reference);
        }
    }
    Ok(out)
}
/// What an `add` created or found, for a shelf to include.
#[derive(Default)]
pub struct Added {
    pub papers: Vec<String>,
    pub repositories: Vec<String>,
}
/// The paper an `add` works on, and whether this `add` created it.
struct Outcome {
    id: String,
    new: bool,
}

/// The URLs `add` understands in a BibTeX entry: arXiv from `eprint`, an arXiv
/// `journal` or `url`; `doi`; `isbn`; OpenReview or doi.org `url`s; at most one of
/// each kind, so one entry stays one paper.
fn entry_urls(entry: &bib::Entry) -> Vec<String> {
    let mut urls = Vec::new();
    let field = |name: &str| entry.get(name).map(|v| v.replace(['{', '}'], ""));
    let archive = field("archiveprefix").map(|a| a.to_lowercase());
    if let Some(eprint) =
        field("eprint").filter(|_| archive.as_deref().is_none_or(|a| a == "arxiv"))
        && arxiv::Reference::parse(&format!("https://arxiv.org/abs/{}", eprint.trim())).is_ok()
    {
        urls.push(format!("https://arxiv.org/abs/{}", eprint.trim()));
    }
    if let Some(id) = field("journal")
        .and_then(|j| j.split_once("arXiv:").map(|(_, id)| id.trim().to_owned()))
        .filter(|id| arxiv::Reference::parse(&format!("https://arxiv.org/abs/{id}")).is_ok())
    {
        urls.push(format!("https://arxiv.org/abs/{id}"));
    }
    if let Some(doi) = field("doi").and_then(|d| doi::parse(&d)) {
        urls.push(doi::url(&doi));
    }
    if let Some(isbn) = field("isbn").and_then(|i| books::parse(&i)) {
        urls.push(format!("isbn:{isbn}"));
    }
    if let Some(url) = field("url").filter(|u| {
        u.contains("arxiv.org/") || openreview::forum_id(u).is_some() || doi::reference(u).is_some()
    }) {
        urls.push(url);
    }
    let classified = classify(&urls).unwrap_or_default();
    let mut urls: Vec<String> = Vec::new();
    urls.extend(classified.arxiv.map(|r| r.url()));
    urls.extend(classified.forum.map(|f| openreview::forum_url(&f)));
    urls.extend(classified.doi.map(|d| doi::url(&d)));
    urls.extend(classified.isbn.map(|i| format!("isbn:{i}")));
    urls
}
/// Read BibTeX entries with the source URLs Pegma can import.
fn bib_entries(file: &Path) -> Result<Vec<(bib::Entry, Vec<String>)>> {
    let body =
        fs::read_to_string(file).with_context(|| format!("Cannot read {}", file.display()))?;
    Ok(bib::entries(&body)?
        .into_iter()
        .map(|entry| {
            let urls = entry_urls(&entry);
            (entry, urls)
        })
        .collect())
}
fn is_bib_file(url: &str) -> bool {
    let path = Path::new(url);
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "bib" | "bibtex"))
        && path.is_file()
}
/// A one-entry .bib file among the URLs: its entry, and the URLs with the file
/// replaced by the entry's own.
fn expand_bib(urls: &[String]) -> Result<(Vec<String>, Option<bib::Entry>)> {
    let mut out = Vec::new();
    let mut entry = None;
    for url in urls {
        if !is_bib_file(url) {
            out.push(url.clone());
            continue;
        }
        ensure!(
            entry.is_none(),
            "Several .bib files; add one entry at a time"
        );
        let body = fs::read_to_string(url).with_context(|| format!("Cannot read {url}"))?;
        let mut all = bib::entries(&body).with_context(|| format!("Cannot parse {url}"))?;
        ensure!(
            all.len() == 1,
            "{url} has {} BibTeX entries; add one entry at a time, or all with --bib {url}",
            all.len()
        );
        let one = all.remove(0);
        out.extend(entry_urls(&one));
        entry = Some(one);
    }
    Ok((out, entry))
}
/// Import a BibTeX file one entry at a time, continuing past failures.
fn add_bib(root: &Path, c: &mut Value, args: &Add, file: &Path) -> Result<Added> {
    let mut all = Added::default();
    let entries = bib_entries(file)?;
    let before: std::collections::BTreeSet<String> = map(&c["papers"])?
        .keys()
        .filter_map(|k| k.as_str().map(str::to_owned))
        .collect();
    let (mut skipped, mut failed) = (Vec::new(), Vec::new());
    for (entry, urls) in &entries {
        let key = &entry.key;
        let book = books::shape(entry) == books::Shape::Book;
        if urls.is_empty() && !book {
            skipped.push(key.clone());
            continue;
        }
        println!(
            "== {key}: {}",
            if urls.is_empty() {
                format!("@{}", entry.kind)
            } else {
                urls.join(" ")
            }
        );
        let one = Add {
            urls: urls.clone(),
            method: Vec::new(),
            related: Vec::new(),
            dry_run: args.dry_run,
            role: None,
            bib: None,
            entry: Some(Box::new(entry.clone())),
            ..Default::default()
        };
        match add(root, c, one) {
            Ok(added) => {
                all.papers.extend(added.papers);
                all.repositories.extend(added.repositories);
            }
            Err(error) => {
                println!("{key}: {error:#}");
                failed.push(format!("{key} ({error})"));
            }
        }
    }
    let added = map(&c["papers"])?
        .keys()
        .filter_map(Value::as_str)
        .filter(|k| !before.contains(*k))
        .count();
    println!(
        "\n{} entries: {added} added{}, {} skipped, {} failed",
        entries.len(),
        if args.dry_run { " (preview: none)" } else { "" },
        skipped.len(),
        failed.len()
    );
    if !skipped.is_empty() {
        println!(
            "Skipped, with no arXiv ID, DOI, ISBN or OpenReview link, and not a @book: {}",
            skipped.join(", ")
        );
    }
    for failure in &failed {
        println!("Failed: {failure}");
    }
    Ok(all)
}
/// Add a paper, book or repositories; returns what was added or found.
pub fn add(root: &Path, c: &mut Value, mut args: Add) -> Result<Added> {
    args.method =
        crate::catalogue::normalize_methods(args.method.iter().map(|name| Ok(name.as_str())))?;
    if let Some(file) = args.bib.clone() {
        return add_bib(root, c, &args, &file);
    }
    if !args.web && !args.book && web::names_page(&args.urls)? {
        println!("Adding as a web page.");
        args.web = true;
    }
    ensure!(
        args.web || (args.date.is_none() && !args.no_save),
        "--date and --no-save apply to web pages"
    );
    if args.web {
        let outcome = add_web(root, c, &args)?;
        if outcome.new && !args.dry_run {
            crate::citations::initialize(root, &c["papers"][&outcome.id])?;
        }
        return Ok(Added {
            papers: vec![outcome.id],
            repositories: Vec::new(),
        });
    }
    let (expanded, entry) = expand_bib(&args.urls)?;
    if let Some(entry) = entry {
        args.entry = Some(Box::new(entry));
    }
    let urls = classify(&expanded)?;
    let names_work = (!urls.proceedings.is_empty() && args.same_as.is_some())
        || args.entry.is_some()
        || urls.arxiv.is_some()
        || urls.forum.is_some()
        || urls.doi.is_some()
        || urls.isbn.is_some()
        || urls.google.is_some()
        || urls.file.is_some();
    ensure!(
        urls.proceedings.is_empty()
            || urls.arxiv.is_some()
            || urls.forum.is_some()
            || urls.doi.is_some()
            || args.same_as.is_some(),
        "Give an arXiv, OpenReview, or DOI source to identify the paper, or use pegma attach <id> <proceedings-url>"
    );
    if !names_work {
        ensure!(
            args.method.is_empty()
                && args.related.is_empty()
                && args.same_as.is_none()
                && !args.new,
            "--method, --related, --same-as and --new apply to papers; use pegma attach <id> <github-url> to link code to an existing paper"
        );
        ensure!(
            args.role.is_none(),
            "--role applies to code linked to a paper; use pegma attach <id> <github-url>"
        );
        let mut added = Added::default();
        for repo in &urls.repos {
            added.repositories.push(repository::add(
                root,
                c,
                &repository::Import {
                    dry_run: args.dry_run,
                    ..Default::default()
                },
                repo,
            )?);
        }
        return Ok(added);
    }
    ensure!(
        args.role.is_none() || !urls.repos.is_empty(),
        "--role applies to the GitHub repositories given with the paper"
    );
    // Code imports commit, so the paper is committed first, from a clean tree.
    let commits = !urls.repos.is_empty();
    if commits && !args.dry_run {
        clean(root)
            .context("Importing code commits the paper and code; start from a clean tree")?;
        git_identity(root)?;
    }
    let by_arxiv = match &urls.arxiv {
        Some(reference) => identity::owner(c, &Identifier::Arxiv(reference.id.clone()))?,
        None => None,
    };
    let by_forum = match &urls.forum {
        Some(forum) => identity::owner(c, &Identifier::OpenReview(forum.clone()))?,
        None => None,
    };
    let by_doi = match &urls.doi {
        Some(doi) => same_doi(root, c, doi)?,
        None => None,
    };
    let by_isbn = match &urls.isbn {
        Some(isbn) => identity::owner(c, &Identifier::Isbn(isbn.clone()))?,
        None => None,
    };
    let by_google = match &urls.google {
        Some(id) => identity::owner(c, &Identifier::GoogleBooks(id.clone()))?,
        None => None,
    };
    let mut found: Vec<&String> = [&by_arxiv, &by_forum, &by_doi, &by_isbn, &by_google]
        .into_iter()
        .flatten()
        .collect();
    ensure!(
        found.windows(2).all(|w| w[0] == w[1]),
        "These URLs belong to different papers here: {}",
        found
            .iter()
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    if let Some(target) = &args.same_as {
        crate::catalogue::require(map(&c["papers"])?, "paper", target)?;
        if let Some(other) = found.iter().find(|f| **f != target) {
            anyhow::bail!("These URLs belong to {other} here, not {target}");
        }
        let ours: Vec<Identifier> = [
            urls.arxiv.as_ref().map(|r| Identifier::Arxiv(r.id.clone())),
            urls.forum.clone().map(Identifier::OpenReview),
            urls.doi
                .as_deref()
                .and_then(|d| Identifier::parse(&doi::url(d))),
            urls.isbn.clone().map(Identifier::Isbn),
            urls.google.clone().map(Identifier::GoogleBooks),
        ]
        .into_iter()
        .flatten()
        .collect();
        let edition = args.edition.as_deref().and_then(identity::edition);
        if let Some(why) = identity::differs(&c["papers"][target], &ours, edition) {
            anyhow::bail!("{target} is another work ({why})");
        }
        found = vec![target];
    }
    ensure!(
        urls.google.is_none()
            || (urls.arxiv.is_none() && urls.forum.is_none() && urls.doi.is_none()),
        "A Google Books URL names a book; give it with an ISBN or the book's PDF, not a paper's URL"
    );
    if let Some(entry) = &args.entry
        && urls.arxiv.is_some()
        && books::shape(entry) == books::Shape::Book
    {
        println!(
            "Note: {} is a @{}, but its arXiv ID makes it a paper here",
            entry.key, entry.kind
        );
    }
    let suggest = urls.repos.is_empty();
    let outcome = match (found.first(), &urls.arxiv, &urls.forum, &urls.doi) {
        (Some(id), ..) => {
            if args.same_as.is_some() {
                println!("Adding to {id}, as --same-as says.");
            } else {
                println!("Already catalogued as {id}.");
            }
            Outcome {
                id: (*id).clone(),
                new: false,
            }
        }
        (None, Some(reference), ..) => add_paper(root, c, &args, reference, suggest)?,
        (None, None, Some(forum), _) => add_reviewed(root, c, &args, forum, suggest)?,
        (None, None, None, Some(doi)) => add_doi(root, c, &args, doi, suggest)?,
        (None, None, None, None) => add_book(root, c, &args, &urls)?,
    };
    let id = outcome.id;
    if outcome.new && !args.dry_run {
        crate::citations::initialize(root, &c["papers"][&id])?;
    }
    let mut changed = outcome.new;
    // Complete an existing work with its newly supplied preprint.
    if let Some(reference) = urls.arxiv.as_ref().filter(|_| !outcome.new) {
        changed |= crate::attach::arxiv(root, c, &id, reference, args.dry_run)?;
    }
    if let Some(forum) = urls.forum.as_deref() {
        let imported_from_openreview = outcome.new && urls.arxiv.is_none();
        if outcome.new && args.dry_run && !imported_from_openreview {
            println!("OpenReview {forum}: its published PDF would be attached to {id} (preview)");
        } else if !imported_from_openreview {
            match crate::attach::published(
                root,
                c,
                crate::attach::Attach {
                    id: id.clone(),
                    location: openreview::forum_url(forum),
                    version: None,
                    page: None,
                    role: None,
                    dry_run: args.dry_run,
                },
            ) {
                Ok(attached) => changed |= attached,
                Err(error) if error.is::<crate::rename::Occupied>() => println!("{error:#}"),
                Err(error) => return Err(error),
            }
        }
    }
    if let Some(doi) = urls.doi.as_deref() {
        let imported_from_doi = outcome.new && urls.arxiv.is_none() && urls.forum.is_none();
        if outcome.new && args.dry_run && !imported_from_doi {
            println!("DOI {doi}: its published version would be attached to {id} (preview)");
        } else if !imported_from_doi {
            let location = doi::url(doi);
            match crate::attach::published(
                root,
                c,
                crate::attach::Attach {
                    id: id.clone(),
                    location: location.clone(),
                    version: None,
                    page: None,
                    role: None,
                    dry_run: args.dry_run,
                },
            ) {
                Ok(attached) => changed |= attached,
                Err(error) if error.is::<crate::attach::NoPublishedPdf>() => {
                    println!("{error}");
                    if !args.dry_run {
                        changed |= record_source(root, c, &id, "published_version", &location)?;
                    }
                }
                Err(error) if error.is::<crate::rename::Occupied>() => println!("{error:#}"),
                Err(error) => return Err(error),
            }
        }
    }
    for page in &urls.proceedings {
        if outcome.new && args.dry_run {
            println!("Proceedings {page}: its published PDF would be attached to {id} (preview)");
            continue;
        }
        match crate::attach::published(
            root,
            c,
            crate::attach::Attach {
                id: id.clone(),
                location: page.clone(),
                version: None,
                page: None,
                role: None,
                dry_run: args.dry_run,
            },
        ) {
            Ok(attached) => changed |= attached,
            Err(error) if error.is::<crate::rename::Occupied>() => println!("{error:#}"),
            Err(error) => return Err(error),
        }
    }
    // A PDF given with a book's DOI or ISBN, when the book came without one.
    if let Some(file) = urls.file.as_deref() {
        let from_file =
            outcome.new && urls.doi.is_none() && urls.arxiv.is_none() && urls.forum.is_none();
        let has_pdf = |c: &Value| -> Result<bool> {
            Ok(seq(&c["papers"][&id]["documents"])?.iter().any(|d| {
                d["path"]
                    .as_str()
                    .is_some_and(|p| p.to_lowercase().ends_with(".pdf"))
            }))
        };
        if from_file {
            // The new book took the file as its PDF.
        } else if outcome.new && args.dry_run {
            // A new paper is not in the catalogue during a preview.
            println!("{file}: would be attached to {id} (preview)");
        } else if has_pdf(c)? {
            println!("{id} already has a PDF; {file} is not attached");
        } else {
            changed |= crate::attach::published(
                root,
                c,
                crate::attach::Attach {
                    id: id.clone(),
                    location: file.to_owned(),
                    version: None,
                    page: None,
                    role: None,
                    dry_run: args.dry_run,
                },
            )?;
        }
    }
    // A published version given here also replaces a preprint citation.
    let venue = urls
        .forum
        .as_deref()
        .map(|f| bib::Venue::OpenReview(f.to_owned()))
        .or_else(|| {
            urls.doi
                .as_deref()
                .and_then(|d| bib::Venue::parse(&doi::url(d)))
        });
    if let Some(venue) = venue {
        changed |= upgrade_citation(root, c, &id, &venue, outcome.new, args.dry_run)?;
    }
    // An existing paper's code preview comes from the import itself, which knows
    // what is already registered and linked.
    let paper = |repositories| Added {
        papers: vec![id.clone()],
        repositories,
    };
    if args.dry_run && !outcome.new {
        return Ok(paper(import_code(root, c, &args, &id, &urls.repos)?));
    }
    if args.dry_run {
        for repo in &urls.repos {
            let path = repository::preview_path(root, c, repo)?;
            println!(
                "Code: {} → {path} linked to {id} as {} (preview)",
                repo.url,
                args.role.map_or("reference", |r| r.as_str())
            );
        }
        return Ok(paper(Vec::new()));
    }
    if changed && commits {
        commit_paper(root, &c["papers"][&id], &id, outcome.new)?;
        println!("Committed {id}.");
    } else if outcome.new {
        println!("Review with pegma open {id}.");
    }
    Ok(paper(import_code(root, c, &args, &id, &urls.repos)?))
}
/// Add and prefer the venue citation, retaining the preprint; returns whether it did.
/// Failing to fetch it is reported, not fatal: the paper is in place either way.
fn upgrade_citation(
    root: &Path,
    c: &Value,
    id: &str,
    venue: &bib::Venue,
    new: bool,
    dry: bool,
) -> Result<bool> {
    if dry {
        // A new paper from arXiv cites the preprint; an existing one may not.
        if new {
            println!("Citation: would come from {} (preview)", venue.url());
        }
        return Ok(false);
    }
    let path = text(&c["papers"][id]["citation"])?;
    let file = local(root, path)?;
    let Ok(old) = bib::single(&fs::read_to_string(&file)?, path) else {
        return Ok(false);
    };
    if !old.cites_preprint() {
        return Ok(false);
    }
    match bib::fetch(root, venue, &bib::Session::new()) {
        Ok(entry) => {
            let entry = bib::upgraded(&old, entry);
            crate::citations::promote(root, &c["papers"][id], &entry, &venue.url())?;
            println!("Citation: @{} from {}", entry.kind, venue.url());
            Ok(true)
        }
        Err(error) => {
            println!("Citation still cites arXiv ({error:#}); try pegma bib --upgrade {id}");
            Ok(false)
        }
    }
}
/// Record a source URL for a paper unless it is there already; returns whether
/// the catalogue changed.
fn record_source(root: &Path, c: &mut Value, id: &str, kind: &str, url: &str) -> Result<bool> {
    let sources = map(&c["papers"][id]["sources"])?;
    if sources
        .values()
        .filter_map(Value::as_str)
        .any(|u| u.eq_ignore_ascii_case(url))
    {
        return Ok(false);
    }
    if let Some(existing) = sources.get(kind).and_then(Value::as_str) {
        println!("sources.{kind} already records {existing}; {url} not added");
        return Ok(false);
    }
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    let mut next = c.clone();
    next["papers"][id]["sources"]
        .as_mapping_mut()
        .context("Expected sources mapping")?
        .insert(kind.into(), url.into());
    super::validate(root, &next)?;
    save(root, &next)?;
    *c = next;
    println!("Sources: {kind}: {url}");
    Ok(true)
}
fn git_identity(root: &Path) -> Result<()> {
    for key in ["user.name", "user.email"] {
        run(root, &["git", "config", "--get", key])
            .with_context(|| format!("Set git {key} before committing"))?;
    }
    Ok(())
}
fn commit_paper(root: &Path, paper: &Value, id: &str, new: bool) -> Result<()> {
    let dir = text(&paper["directory"])?;
    let message = if new {
        format!("Add {id} paper")
    } else {
        format!("Update {id} paper")
    };
    crate::git::track_large(root, Some(dir), &message)?;
    let mut paths = vec!["catalogue.yaml", dir];
    if root.join(".gitattributes").is_file() {
        paths.push(".gitattributes");
    }
    let mut add = vec!["git", "add", "--"];
    add.extend(&paths);
    run(root, &add)?;
    let mut only = vec!["--"];
    only.extend(&paths);
    crate::git::commit(root, &message, &only)
}
fn import_code(
    root: &Path,
    c: &mut Value,
    args: &Add,
    paper: &str,
    repos: &[Repository],
) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for repo in repos {
        let import = repository::Import {
            paper: Some(paper),
            role: args.role,
            dry_run: args.dry_run,
        };
        ids.push(repository::add(root, c, &import, repo).with_context(|| {
            format!(
                "Code import failed; retry with: pegma attach {paper} {}",
                repo.url
            )
        })?);
    }
    Ok(ids)
}
/// Report GitHub links from arXiv metadata and the TeX source; never imports them.
fn suggest(root: &Path, c: &Value, id: &str, meta: &Metadata, tex: Option<&Path>) -> Result<()> {
    let mut found = findcode::Candidates::default();
    found.scan(&meta.summary, "abstract", false);
    if let Some(comment) = &meta.comment {
        found.scan(comment, "arXiv comment", false);
    }
    if let Some(dir) = tex.filter(|d| d.is_dir()) {
        found.scan_tex(root, dir)?;
    }
    let lines = findcode::describe(c, id, &found)?;
    if lines.is_empty() {
        println!("No GitHub links in the abstract, arXiv comment or TeX source.");
    } else {
        println!("Code mentioned by the paper (not imported automatically):");
        for line in lines {
            println!("{line}");
        }
    }
    Ok(())
}
/// Import a new paper from arXiv: its latest (or given) revision and TeX source.
fn citation_key<'a>(args: &'a Add, id: &'a str) -> &'a str {
    args.entry.as_ref().map_or(id, |entry| entry.key.as_str())
}
fn add_paper(
    root: &Path,
    c: &mut Value,
    args: &Add,
    reference: &Reference,
    suggest_code: bool,
) -> Result<Outcome> {
    validate_related(c, args)?;
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry the import"
    );
    let meta = arxiv::metadata(&arxiv::query(root, &[reference.identifier()])?, reference)?;
    if let Some(existing) = match meta.doi.as_deref() {
        Some(doi) => same_doi(root, c, doi)?,
        None => None,
    } {
        println!("Already catalogued as {existing} (same DOI).");
        return Ok(Outcome {
            id: existing,
            new: false,
        });
    }
    let mut ours = vec![Identifier::Arxiv(reference.id.clone())];
    ours.extend(
        meta.doi
            .as_deref()
            .and_then(|d| Identifier::parse(&doi::url(d))),
    );
    let inferred = infer_id(&meta.title, &meta.authors, meta.published.get(..4))?;
    if let Some(existing) = same_work(root, c, args, &meta.title, &ours, None, &meta.authors)? {
        return Ok(Outcome {
            id: existing,
            new: false,
        });
    }
    let name = claim(root, c, inferred)?;
    let id = name.id.clone();
    println!(
        "{}\n{}\narXiv {} → papers/{id}/{}{}",
        meta.title,
        meta.authors.join(", "),
        meta.reference.identifier(),
        crate::documents::preprint_filename(&meta.title, &meta.reference)?,
        if args.dry_run { " (preview)" } else { "" }
    );
    if args.dry_run {
        if suggest_code {
            suggest(root, c, &id, &meta, None)?;
        }
        return Ok(Outcome { id, new: true });
    }
    let papers = root.join("papers");
    if !papers.exists() {
        fs::create_dir(&papers)?;
    }
    let papers = local(root, "papers")?;
    let staged = tempfile::tempdir_in(&papers)?;
    let pdf = staged.path().join(crate::documents::preprint_filename(
        &meta.title,
        &meta.reference,
    )?);
    curl(root, &meta.reference.pdf_url(), Some(&pdf))?;
    validate_pdf(root, &pdf)?;
    let source_path = staged.path().join("source").join(format!(
        "arxiv-{}v{}",
        meta.reference.id.replace('/', "-"),
        meta.reference
            .version
            .expect("arXiv metadata names its version, which the feed parser ensures")
    ));
    let source_hash = crate::source::download(root, &meta.reference, &source_path)?;
    if source_hash.is_none() {
        println!(
            "No TeX source available for {}",
            meta.reference.identifier()
        );
        fs::remove_dir_all(staged.path().join("source")).ok();
    }
    // arXiv makes HTML from the TeX source, so a paper without one has none.
    let html = match source_hash {
        Some(_) => crate::html::fetch(root, &meta.reference)?,
        None => None,
    };
    if let Some(Some(markdown)) = &html {
        crate::html::install(
            &staged
                .path()
                .join("html")
                .join(crate::html::file_name(&meta.reference)?),
            markdown,
        )?;
    }
    fs::write(
        staged.path().join("citation.bib"),
        bibtex(citation_key(args, &id), &meta),
    )?;
    publish(
        root,
        c,
        &original,
        &name,
        staged.path(),
        record(
            &id,
            &meta,
            args,
            source_hash.as_deref(),
            html.as_ref().map(Option::is_some),
        )?,
    )?;
    println!("Added {id}.");
    warn_similar(c, &id, text(&c["papers"][&id]["title"])?)?;
    if suggest_code {
        suggest(
            root,
            c,
            &id,
            &meta,
            Some(&root.join(format!("papers/{id}/source"))),
        )?;
    }
    Ok(Outcome { id, new: true })
}
/// Import an accepted paper from OpenReview: its published PDF, OpenReview's
/// citation and the abstract. There is no arXiv version or TeX source. A paper
/// already catalogued under the same title is returned instead.
fn add_reviewed(
    root: &Path,
    c: &mut Value,
    args: &Add,
    forum: &str,
    suggest_code: bool,
) -> Result<Outcome> {
    validate_related(c, args)?;
    let client = openreview::Client::from_env(root).with_context(|| {
        format!(
            "OpenReview requires signing in: set {} (for example with fnox)",
            openreview::CREDENTIALS
        )
    })?;
    let submission = client.submission(forum)?;
    let ours = [Identifier::OpenReview(forum.to_owned())];
    let year = submission.venue.as_deref().and_then(year_in);
    let inferred = infer_id(&submission.title, &submission.authors, year.as_deref())?;
    if let Some(existing) = same_work(
        root,
        c,
        args,
        &submission.title,
        &ours,
        None,
        &submission.authors,
    )? {
        return Ok(Outcome {
            id: existing,
            new: false,
        });
    }
    let name = claim(root, c, inferred)?;
    let id = name.id.clone();
    let raw_venue = submission.venue.clone().unwrap_or_default();
    let venue = openreview::venue_label(&raw_venue)
        .filter(|_| !raw_venue.is_empty())
        .with_context(|| {
            format!(
                "OpenReview lists this as {:?}, not an accepted paper; only accepted papers are added from OpenReview",
                if raw_venue.is_empty() { "no venue" } else { &raw_venue }
            )
        })?;
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry the import"
    );
    let filename = documents::published_filename(&submission.title, &venue)?;
    println!(
        "{}\n{}\nOpenReview {forum} ({raw_venue}) → papers/{id}/{filename}{}",
        submission.title,
        submission.authors.join(", "),
        if args.dry_run { " (preview)" } else { "" }
    );
    let abstract_ = submission.abstract_.clone().unwrap_or_default();
    if args.dry_run {
        if suggest_code {
            suggest_links(c, &id, &abstract_)?;
        }
        return Ok(Outcome { id, new: true });
    }
    let papers = root.join("papers");
    if !papers.exists() {
        fs::create_dir(&papers)?;
    }
    let staged = tempfile::tempdir_in(local(root, "papers")?)?;
    let pdf = staged.path().join(&filename);
    client.download_pdf(&submission, &pdf)?;
    validate_pdf(root, &pdf)?;
    fs::write(
        staged.path().join("citation.bib"),
        reviewed_bibtex(citation_key(args, &id), &submission, &venue),
    )?;
    let dir = format!("papers/{id}");
    let mut document = Mapping::new();
    document.insert("path".into(), format!("{dir}/{filename}").into());
    document.insert("version".into(), raw_venue.clone().into());
    document.insert("venue".into(), venue.clone().into());
    document.insert("source".into(), openreview::pdf_url(forum).into());
    document.insert("landing_page".into(), openreview::forum_url(forum).into());
    document.insert("downloaded".into(), crate::today().into());
    let mut sources = Mapping::new();
    sources.insert("openreview".into(), openreview::forum_url(forum).into());
    let mut paper = Mapping::new();
    for (k, v) in [
        ("title", submission.title.clone()),
        ("venue", venue),
        ("directory", dir.clone()),
        ("citation", format!("{dir}/citation.bib")),
    ] {
        paper.insert(k.into(), v.into());
    }
    insert_abstract(&mut paper, &abstract_);
    paper.insert("methods".into(), strings(&args.method));
    paper.insert("sources".into(), Value::Mapping(sources));
    paper.insert(
        "documents".into(),
        Value::Sequence(vec![Value::Mapping(document)]),
    );
    paper.insert("implementations".into(), Value::Sequence(Vec::new()));
    paper.insert("related".into(), strings(&args.related));
    publish(
        root,
        c,
        &original,
        &name,
        staged.path(),
        Value::Mapping(paper),
    )?;
    println!("Added {id}.");
    warn_similar(c, &id, text(&c["papers"][&id]["title"])?)?;
    if suggest_code {
        suggest_links(c, &id, &abstract_)?;
    }
    Ok(Outcome { id, new: true })
}
/// Import a published work from DOI metadata and record its publisher citation and PDF.
fn add_doi(
    root: &Path,
    c: &mut Value,
    args: &Add,
    doi: &str,
    suggest_code: bool,
) -> Result<Outcome> {
    validate_related(c, args)?;
    let work = doi::work(root, doi)?;
    let ours: Vec<Identifier> = Identifier::parse(&doi::url(doi)).into_iter().collect();
    let year = year_in(&work.venue);
    let inferred = infer_id(&work.title, &work.authors, year.as_deref())?;
    if let Some(existing) = same_work(root, c, args, &work.title, &ours, None, &work.authors)? {
        return Ok(Outcome {
            id: existing,
            new: false,
        });
    }
    let name = claim(root, c, inferred)?;
    let id = name.id.clone();
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry the import"
    );
    let filename = if work.book {
        documents::book_filename(&work.title, &work.venue)?
    } else {
        documents::published_filename(&work.title, &work.venue)?
    };
    println!(
        "{}\n{}\nDOI {doi} ({}) → papers/{id}/{}{}",
        work.title,
        work.authors.join(", "),
        work.venue,
        if work.pdfs.is_empty() {
            "no open PDF".to_owned()
        } else {
            filename.clone()
        },
        if args.dry_run { " (preview)" } else { "" }
    );
    let abstract_ = work.abstract_.clone().unwrap_or_default();
    if args.dry_run {
        if suggest_code {
            suggest_links(c, &id, &abstract_)?;
        }
        return Ok(Outcome { id, new: true });
    }
    let papers = root.join("papers");
    if !papers.exists() {
        fs::create_dir(&papers)?;
    }
    let staged = tempfile::tempdir_in(local(root, "papers")?)?;
    let pdf = staged.path().join(&filename);
    let mut source = None;
    for url in &work.pdfs {
        match curl(root, url, Some(&pdf)).and_then(|_| validate_pdf(root, &pdf)) {
            Ok(()) => {
                source = Some(url.clone());
                break;
            }
            Err(error) => {
                println!("{url}: {error:#}");
                fs::remove_file(&pdf).ok();
            }
        }
    }
    ensure!(
        !crate::dagstuhl::is_doi(doi) || source.is_some(),
        "Could not download a valid publisher PDF for {doi}"
    );
    let cite_key = citation_key(args, &id);
    let citation = doi::citation(root, doi, cite_key).unwrap_or_else(|error| {
        println!("No citation from doi.org ({error:#}); a minimal one is written");
        format!(
            "@misc{{{cite_key},\n  title = {{{{{}}}}},\n  author = {{{}}},\n  doi = {{{doi}}},\n  note = {{{}}},\n}}\n",
            bib_text(&work.title),
            bib_text(&work.authors.join(" and ")),
            bib_text(&work.venue)
        )
    });
    fs::write(staged.path().join("citation.bib"), citation)?;
    let dir = format!("papers/{id}");
    let mut documents = Vec::new();
    if let Some(url) = &source {
        let mut document = Mapping::new();
        document.insert("path".into(), format!("{dir}/{filename}").into());
        document.insert("version".into(), work.venue.clone().into());
        document.insert("venue".into(), work.venue.clone().into());
        document.insert("source".into(), url.clone().into());
        document.insert("landing_page".into(), doi::url(doi).into());
        document.insert("downloaded".into(), crate::today().into());
        documents.push(Value::Mapping(document));
    }
    let mut sources = Mapping::new();
    sources.insert("published_version".into(), doi::url(doi).into());
    let mut paper = Mapping::new();
    if work.book {
        paper.insert("type".into(), "book".into());
    }
    if let Some(isbn) = &work.isbn {
        paper.insert("isbn".into(), isbn.clone().into());
    }
    for (k, v) in [
        ("title", work.title.clone()),
        ("venue", work.venue.clone()),
        ("directory", dir.clone()),
        ("citation", format!("{dir}/citation.bib")),
    ] {
        paper.insert(k.into(), v.into());
    }
    insert_abstract(&mut paper, &abstract_);
    paper.insert("methods".into(), strings(&args.method));
    paper.insert("sources".into(), Value::Mapping(sources));
    paper.insert("documents".into(), Value::Sequence(documents));
    paper.insert("implementations".into(), Value::Sequence(Vec::new()));
    paper.insert("related".into(), strings(&args.related));
    publish(
        root,
        c,
        &original,
        &name,
        staged.path(),
        Value::Mapping(paper),
    )?;
    println!("Added {id}.");
    if source.is_none() {
        println!("No open PDF was found; attach one with: pegma attach {id} <pdf-url-or-file>");
    }
    warn_similar(c, &id, &work.title)?;
    if suggest_code {
        suggest_links(c, &id, &abstract_)?;
    }
    Ok(Outcome { id, new: true })
}
/// Import a book by its Google Books URL or ISBN, with Google Books' or Open
/// Library's details, from a BibTeX entry, or from a PDF alone with `--book` and
/// its details as flags. The entry corrects looked-up details, and flags correct
/// both.
fn add_book(root: &Path, c: &mut Value, args: &Add, urls: &Urls) -> Result<Outcome> {
    let identified = urls.isbn.is_some() || urls.google.is_some();
    match &args.entry {
        Some(entry) => {
            let what = format!("@{} entry {}", entry.kind, entry.key);
            let shape = books::shape(entry);
            ensure!(
                shape != books::Shape::Chapter,
                "{what} is a chapter; pegma catalogues whole books, so add the book it is in"
            );
            ensure!(
                shape == books::Shape::Book || identified || args.book,
                "{}",
                if shape == books::Shape::Paper {
                    format!(
                        "{what} has no arXiv ID, DOI or OpenReview link, which a paper needs; add one to the entry, or pass --book if it is a book"
                    )
                } else {
                    format!("{what} could be a paper or a book; pass --book to add it as a book")
                }
            );
        }
        None => ensure!(
            identified || args.book,
            "A PDF alone is added as a book with --book and its --title, --author, --year and --publisher; to add it to an existing paper, use pegma attach"
        ),
    }
    validate_related(c, args)?;
    let mut book = match (&urls.google, &urls.isbn) {
        (Some(google), isbn) => {
            let mut book = books::google_lookup(root, google)?;
            match (&book.isbn, isbn) {
                (Some(found), Some(given)) => ensure!(
                    found == given,
                    "Google Books lists ISBN {found} for this volume, not {given}"
                ),
                (None, Some(given)) => book.isbn = Some(given.clone()),
                _ => {}
            }
            book
        }
        // An entry has its own details when Open Library has none.
        (None, Some(isbn)) => match books::lookup(root, isbn) {
            Err(error) if args.entry.is_some() => {
                println!("{error:#}; the entry's details are used");
                books::Book {
                    isbn: Some(isbn.clone()),
                    ..Default::default()
                }
            }
            looked_up => looked_up?,
        },
        (None, None) => books::Book::default(),
    };
    if let Some(entry) = &args.entry {
        let given = books::from_bib(entry);
        if !given.title.is_empty() {
            book.title = given.title;
        }
        if !given.authors.is_empty() {
            book.authors = given.authors;
        }
        for (field, value) in [
            (&mut book.year, given.year),
            (&mut book.publisher, given.publisher),
            (&mut book.edition, given.edition),
        ] {
            if value.is_some() {
                *field = value;
            }
        }
    }
    // Google Books' ISBN may name a book catalogued by its ISBN alone.
    if let Some(existing) = book
        .isbn
        .as_deref()
        .filter(|_| urls.isbn.is_none())
        .map(|isbn| identity::owner(c, &Identifier::Isbn(isbn.to_owned())))
        .transpose()?
        .flatten()
    {
        println!("Already catalogued as {existing}.");
        return Ok(Outcome {
            id: existing,
            new: false,
        });
    }
    if let Some(title) = &args.title {
        book.title = title.clone();
    }
    if !args.author.is_empty() {
        book.authors = args.author.clone();
    }
    for (field, flag) in [
        (&mut book.year, &args.year),
        (&mut book.publisher, &args.publisher),
        (&mut book.edition, &args.edition),
    ] {
        if flag.is_some() {
            *field = flag.clone();
        }
    }
    ensure!(!book.title.trim().is_empty(), "Give the book's --title");
    let label = book
        .label()
        .context("Give the book's --publisher or --year, which name its PDF")?;
    let mut ours: Vec<Identifier> = book.isbn.iter().cloned().map(Identifier::Isbn).collect();
    ours.extend(urls.google.iter().cloned().map(Identifier::GoogleBooks));
    let edition = book.edition.as_deref().and_then(identity::edition);
    let inferred = infer_id(&book.title, &book.authors, book.year.as_deref())?;
    if let Some(existing) = same_work(root, c, args, &book.title, &ours, edition, &book.authors)? {
        return Ok(Outcome {
            id: existing,
            new: false,
        });
    }
    // After finding the book in place, which a repeated import does.
    let name = claim(root, c, inferred)?;
    let id = name.id.clone();
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry the import"
    );
    let filename = documents::book_filename(&book.title, &label)?;
    println!(
        "{}\n{}\nBook ({label}) → papers/{id}/{}{}",
        book.title,
        book.authors.join(", "),
        if urls.file.is_some() {
            filename.as_str()
        } else {
            "no PDF yet"
        },
        if args.dry_run { " (preview)" } else { "" }
    );
    if args.dry_run {
        return Ok(Outcome { id, new: true });
    }
    let papers = root.join("papers");
    if !papers.exists() {
        fs::create_dir(&papers)?;
    }
    let staged = tempfile::tempdir_in(local(root, "papers")?)?;
    let dir = format!("papers/{id}");
    let mut documents = Vec::new();
    if let Some(file) = &urls.file {
        let pdf = staged.path().join(&filename);
        let mut document = Mapping::new();
        document.insert("path".into(), format!("{dir}/{filename}").into());
        document.insert("version".into(), label.clone().into());
        document.insert("venue".into(), label.clone().into());
        if file.starts_with("https://") {
            curl(root, file, Some(&pdf))?;
            document.insert("source".into(), file.clone().into());
            document.insert("downloaded".into(), crate::today().into());
        } else {
            // The original stays where it was.
            fs::copy(file, &pdf).with_context(|| format!("Cannot copy {file}"))?;
        }
        validate_pdf(root, &pdf)?;
        documents.push(Value::Mapping(document));
    }
    let citation = match &args.entry {
        Some(entry) => entry.render(),
        None => book.citation(&id),
    };
    fs::write(staged.path().join("citation.bib"), citation)?;
    let mut sources = Mapping::new();
    if let Some(google) = &urls.google {
        sources.insert("googlebooks".into(), books::google_url(google).into());
    } else if let Some(isbn) = &book.isbn {
        sources.insert(
            "openlibrary".into(),
            format!("https://openlibrary.org/isbn/{isbn}").into(),
        );
    }
    let mut paper = Mapping::new();
    paper.insert("type".into(), "book".into());
    if let Some(isbn) = &book.isbn {
        paper.insert("isbn".into(), isbn.clone().into());
    }
    for (k, v) in [
        ("title", book.title.clone()),
        ("venue", label),
        ("directory", dir.clone()),
        ("citation", format!("{dir}/citation.bib")),
    ] {
        paper.insert(k.into(), v.into());
    }
    paper.insert("methods".into(), strings(&args.method));
    paper.insert("sources".into(), Value::Mapping(sources));
    paper.insert("documents".into(), Value::Sequence(documents));
    paper.insert("implementations".into(), Value::Sequence(Vec::new()));
    paper.insert("related".into(), strings(&args.related));
    publish(
        root,
        c,
        &original,
        &name,
        staged.path(),
        Value::Mapping(paper),
    )?;
    println!("Added {id}.");
    if urls.file.is_none() {
        println!("No PDF yet; add one with: pegma attach {id} <pdf-url-or-file>");
    }
    warn_similar(c, &id, &book.title)?;
    Ok(Outcome { id, new: true })
}
/// A web page: its metadata and citation, and its article as `page.md` unless
/// --no-save.
fn add_web(root: &Path, c: &mut Value, args: &Add) -> Result<Outcome> {
    let [given] = args.urls.as_slice() else {
        anyhow::bail!("--web takes one page's URL; link code to it afterwards with pegma link");
    };
    let url = web::normalize(given)?;
    if let Some(id) = identity::owner(c, &Identifier::Web(url.clone()))? {
        println!("Already catalogued as {id}.");
        return Ok(Outcome { id, new: false });
    }
    if let Some(date) = &args.date {
        ensure!(
            web::iso_date(date).as_deref() == Some(date.as_str()),
            "--date takes YYYY-MM-DD, not {date}"
        );
    }
    validate_related(c, args)?;
    let mut page = web::page(root, &url)?;
    if let Some(title) = &args.title {
        page.title = title.clone();
    }
    if !args.author.is_empty() {
        page.authors = args.author.clone();
    }
    if args.date.is_some() {
        page.published = args.date.clone();
    }
    ensure!(!page.title.is_empty(), "{url} gives no title; pass --title");
    let year = page.published.as_deref().and_then(year_in);
    let inferred = infer_id(&page.title, &page.authors, year.as_deref())?;
    let name = claim(root, c, inferred)?;
    let id = name.id.clone();
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry the import"
    );
    let accessed = crate::today();
    let by = match (page.authors.is_empty(), &page.site) {
        (false, _) => page.authors.join(", "),
        (true, Some(site)) => site.clone(),
        (true, None) => "No author found (--author names one)".into(),
    };
    println!(
        "{}\n{by}\nWeb page{} → papers/{id}/{}{}",
        page.title,
        page.published
            .as_deref()
            .map(|d| format!(", published {d}"))
            .unwrap_or_default(),
        if args.no_save {
            "citation.bib only"
        } else {
            "page.md"
        },
        if args.dry_run { " (preview)" } else { "" }
    );
    if args.dry_run {
        return Ok(Outcome { id, new: true });
    }
    let papers = root.join("papers");
    if !papers.exists() {
        fs::create_dir(&papers)?;
    }
    let staged = tempfile::tempdir_in(local(root, "papers")?)?;
    let dir = format!("papers/{id}");
    fs::write(
        staged.path().join("citation.bib"),
        web::citation(&id, &page, &url, &accessed),
    )?;
    let mut documents = Vec::new();
    if !args.no_save {
        fs::write(
            staged.path().join("page.md"),
            web::copy(&page, &url, &accessed),
        )?;
        let mut document = Mapping::new();
        document.insert("path".into(), format!("{dir}/page.md").into());
        document.insert("version".into(), format!("web page, {accessed}").into());
        document.insert("source".into(), url.clone().into());
        document.insert("downloaded".into(), accessed.clone().into());
        documents.push(Value::Mapping(document));
    }
    let mut sources = Mapping::new();
    sources.insert("web".into(), url.clone().into());
    let mut paper = Mapping::new();
    paper.insert("type".into(), "web".into());
    paper.insert("title".into(), page.title.clone().into());
    if let Some(site) = &page.site {
        paper.insert("site".into(), site.clone().into());
    }
    if let Some(date) = &page.published {
        paper.insert("published".into(), date.clone().into());
    }
    paper.insert("accessed".into(), accessed.into());
    paper.insert("directory".into(), dir.clone().into());
    paper.insert("citation".into(), format!("{dir}/citation.bib").into());
    paper.insert("methods".into(), strings(&args.method));
    paper.insert("sources".into(), Value::Mapping(sources));
    paper.insert("documents".into(), Value::Sequence(documents));
    paper.insert("implementations".into(), Value::Sequence(Vec::new()));
    paper.insert("related".into(), strings(&args.related));
    publish(
        root,
        c,
        &original,
        &name,
        staged.path(),
        Value::Mapping(paper),
    )?;
    println!("Added {id}.");
    warn_similar(c, &id, &page.title)?;
    Ok(Outcome { id, new: true })
}
/// OpenReview's citation under the catalogue ID, or a minimal one when it has none.
pub(crate) fn reviewed_bibtex(
    id: &str,
    submission: &openreview::Submission,
    venue: &str,
) -> String {
    if let Some(mut entry) = submission
        .citation(id)
        .and_then(|b| bib::entries(&b).ok())
        .and_then(|mut e| (e.len() == 1).then(|| e.remove(0)))
    {
        entry.key = id.to_owned();
        return entry.render();
    }
    format!(
        "@misc{{{id},\n  title = {{{{{}}}}},\n  author = {{{}}},\n  howpublished = {{{}}},\n  note = {{{}}},\n}}\n",
        bib_text(&submission.title),
        bib_text(&submission.authors.join(" and ")),
        openreview::forum_url(&submission.id),
        bib_text(venue)
    )
}
/// Record a non-empty abstract in the paper's catalogue entry.
fn insert_abstract(paper: &mut Mapping, abstract_: &str) {
    let abstract_ = abstract_.trim();
    if !abstract_.is_empty() {
        paper.insert("abstract".into(), abstract_.into());
    }
}
/// Report GitHub links in the abstract; never imports them.
fn suggest_links(c: &Value, id: &str, abstract_: &str) -> Result<()> {
    let mut found = findcode::Candidates::default();
    found.scan(abstract_, "abstract", false);
    let lines = findcode::describe(c, id, &found)?;
    if !lines.is_empty() {
        println!("Code mentioned by the paper (not imported automatically):");
        for line in lines {
            println!("{line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn bib_entries_name_papers_by_their_identifiers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("refs.bib");
        fs::write(
            &file,
            "@misc{wang2024, eprint={2302.00890}, archivePrefix={arXiv}, url={https://openreview.net/forum?id=sNFLN3itAd}}\n\
             @article{2023survey, doi={10.48550/arXiv.2309.00367}}\n\
             @misc{code, eprint={x}, archivePrefix={HAL}}\n",
        )
        .unwrap();
        let entries = bib_entries(&file).unwrap();
        assert_eq!(entries[0].0.key, "wang2024");
        assert_eq!(
            entries[0].1,
            [
                "https://arxiv.org/abs/2302.00890",
                "https://openreview.net/forum?id=sNFLN3itAd"
            ]
        );
        // An arXiv DOI identifies the preprint and retains the input citation key.
        assert_eq!(entries[1].0.key, "2023survey");
        assert_eq!(entries[1].1, ["https://arxiv.org/abs/2309.00367"]);
        assert!(entries[2].1.is_empty());
    }
    #[test]
    fn ids_spell_names_with_underscores_for_spaces_and_drop_other_characters() {
        assert_eq!(spell("edge-set attention"), "edge-set_attention");
        assert_eq!(spell("GPT-4.5"), "gpt-4.5");
        assert_eq!(spell("A & B:  {Random} $Features$"), "a_b_random_features");
        assert_eq!(spell("Vergés"), "verges");
        assert_eq!(spell("Q&A"), "qa");
        for id in ["surel+", "gpt-4.5", "yang2023_leandojo", "a-b_c"] {
            assert!(key(id).is_ok(), "{id}");
        }
        for id in [
            "../escape",
            "",
            "-flag",
            ".hidden",
            "Upper",
            "a/b",
            "a,b",
            "a%b",
            "a*b",
            "a b",
        ] {
            assert!(key(id).is_err(), "{id}");
        }
    }
    #[test]
    fn guessed_ids_follow_the_first_author_and_year_with_a_titles_name_or_words() {
        let authors = ["Ashish Vaswani".to_owned(), "Noam Shazeer".to_owned()];
        let guess = |title: &str| infer_id(title, &authors, Some("2017")).unwrap().id;
        assert_eq!(
            guess("MPLP: Linear-time Link Prediction"),
            "vaswani2017_mplp"
        );
        assert_eq!(
            guess("SUREL+: Moving from Walks to Sets"),
            "vaswani2017_surel+"
        );
        assert_eq!(
            guess("Neo-GNNs: Neighborhood Overlap"),
            "vaswani2017_neo-gnns"
        );
        assert_eq!(
            guess("Labeling Trick: A Theory"),
            "vaswani2017_labeling_trick"
        );
        assert_eq!(
            guess("Qwen3 Embedding: Advancing"),
            "vaswani2017_qwen3_embedding"
        );
        assert_eq!(guess("Versor: A Geometric Sequence"), "vaswani2017_versor");
        // A kind of paper, a lowercase phrase, or a long one names no method.
        assert_eq!(
            guess("Position: A Call to Arms"),
            "vaswani2017_position_a_call"
        );
        assert_eq!(
            guess("Spectral redemption: clustering"),
            "vaswani2017_spectral_redemption_clustering"
        );
        assert_eq!(
            guess("Self-Attention in Colors: Another Take"),
            "vaswani2017_self-attention_in_colors"
        );
        assert_eq!(
            guess("Attention Is All You Need"),
            "vaswani2017_attention_is_all"
        );
        assert_eq!(
            guess("An end-to-end attention-based approach"),
            "vaswani2017_an_end-to-end_attention-based"
        );
        let other =
            |title: &str, authors: &[String], year| infer_id(title, authors, year).unwrap().id;
        assert_eq!(
            other("The Art of Computing", &["Lovelace, Ada".to_owned()], None),
            "lovelace_the_art_of"
        );
        assert_eq!(
            other(
                "Learning",
                &["Laurens van der Maaten".to_owned()],
                Some("2008")
            ),
            "maaten2008_learning"
        );
        assert_eq!(
            other(
                "Learning",
                &["Schölkopf, Bernhard".to_owned()],
                Some("2002")
            ),
            "scholkopf2002_learning"
        );
        assert_eq!(other("On the Nature of Things", &[], None), "on_the_nature");
        assert!(infer_id("2024 in review", &[], None).is_err());
        assert_eq!(year_in("ICLR 2024 poster").as_deref(), Some("2024"));
        assert_eq!(year_in("Springer, 123 pages"), None);
    }
    #[test]
    fn inferred_ids_refuse_occupied_ids_and_directories() {
        let (root, mut catalogue, _) = fixture();
        fs::create_dir_all(root.path().join("papers/grit")).unwrap();
        catalogue["papers"]["mplp"] = serde_yaml::from_str("{title: MPLP}").unwrap();
        let name = |id: &str, provisional| {
            claim(
                root.path(),
                &catalogue,
                Name {
                    id: id.to_owned(),
                    provisional,
                },
            )
        };
        assert!(
            name("mplp", false)
                .err()
                .unwrap()
                .to_string()
                .contains("Inferred paper ID mplp is already used")
        );
        assert!(
            name("grit", true)
                .err()
                .unwrap()
                .to_string()
                .contains("occupied path papers/grit")
        );
        assert!(!name("buddy", false).unwrap().provisional);
        assert!(name("buddy", true).unwrap().provisional);
    }
    use super::*;
    fn args() -> Add {
        Add {
            urls: vec!["https://arxiv.org/abs/2305.17310".into()],
            method: vec!["Example".into()],
            related: vec![],
            dry_run: false,
            role: None,
            bib: None,
            ..Default::default()
        }
    }
    fn given(id: &str) -> Name {
        Name {
            id: id.to_owned(),
            provisional: false,
        }
    }
    fn meta() -> Metadata {
        arxiv::metadata(
            include_str!("../tests/fixtures/arxiv.xml"),
            &Reference::parse(&args().urls[0]).unwrap(),
        )
        .unwrap()
    }
    fn fixture() -> (tempfile::TempDir, Value, Vec<u8>) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("papers")).unwrap();
        let original = b"{repositories: {}, papers: {}, custom: {keep: true}}\n".to_vec();
        fs::write(dir.path().join("catalogue.yaml"), &original).unwrap();
        let c = serde_yaml::from_slice(&original).unwrap();
        (dir, c, original)
    }
    fn stage(root: &Path) -> tempfile::TempDir {
        let temp = tempfile::tempdir_in(root).unwrap();
        fs::write(
            temp.path().join(
                crate::documents::preprint_filename(&meta().title, &meta().reference).unwrap(),
            ),
            "validated PDF",
        )
        .unwrap();
        fs::write(temp.path().join("citation.bib"), bibtex("example", &meta())).unwrap();
        temp
    }
    #[test]
    fn import_preserves_fields_and_detects_duplicate_across_versions() {
        let (root, mut c, original) = fixture();
        let staged = stage(root.path());
        let paper = record("example", &meta(), &args(), None, None).unwrap();
        publish(
            root.path(),
            &mut c,
            &original,
            &given("example"),
            staged.path(),
            paper,
        )
        .unwrap();
        assert_eq!(c["custom"]["keep"], true);
        assert_eq!(
            c["papers"]["example"]["sources"]["published_version"],
            "https://doi.org/10.1234/a_b"
        );
        assert_eq!(
            crate::documents::arxiv(
                &c["papers"]["example"],
                &c["papers"]["example"]["documents"][0]
            )
            .unwrap()
            .and_then(|r| r.version),
            Some(2)
        );
        assert_eq!(
            serde_yaml::from_slice::<Value>(&fs::read(root.path().join("catalogue.yaml")).unwrap())
                .unwrap(),
            c
        );
        let reference = Reference::parse("https://arxiv.org/pdf/2305.17310v99.pdf").unwrap();
        assert_eq!(
            identity::owner(&c, &Identifier::Arxiv(reference.id))
                .unwrap()
                .as_deref(),
            Some("example")
        );
        let bib = fs::read_to_string(root.path().join("papers/example/citation.bib")).unwrap();
        assert!(bib.contains(r"\& B: \{Random\} \$Features\$"));
        assert!(bib.contains("Pere Vergés"));
    }
    #[test]
    fn collisions_concurrent_edits_and_validation_failure_leave_catalogue_intact() {
        let (root, mut c, original) = fixture();
        let staged = stage(root.path());
        fs::create_dir(root.path().join("papers/example")).unwrap();
        fs::write(root.path().join("papers/example/user.txt"), "keep").unwrap();
        assert!(
            publish(
                root.path(),
                &mut c,
                &original,
                &given("example"),
                staged.path(),
                record("example", &meta(), &args(), None, None).unwrap()
            )
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(root.path().join("papers/example/user.txt")).unwrap(),
            "keep"
        );
        fs::write(root.path().join("catalogue.yaml"), b"changed externally").unwrap();
        assert!(
            publish(
                root.path(),
                &mut c,
                &original,
                &given("new"),
                staged.path(),
                record("new", &meta(), &args(), None, None).unwrap()
            )
            .is_err()
        );
        assert!(!root.path().join("papers/new").exists());
        fs::write(root.path().join("catalogue.yaml"), &original).unwrap();
        let mut invalid = record("new", &meta(), &args(), None, None).unwrap();
        invalid["citation"] = "missing.bib".into();
        assert!(
            publish(
                root.path(),
                &mut c,
                &original,
                &given("new"),
                staged.path(),
                invalid
            )
            .is_err()
        );
        assert!(!root.path().join("papers/new").exists());
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            original
        );
        assert!(map(&c["papers"]).unwrap().is_empty());
    }
    #[test]
    fn reject_unsafe_keys_and_bad_relationships_before_network() {
        for id in ["../escape", "", "-flag", "UPPER", "a/b"] {
            assert!(key(id).is_err());
        }
        let (_, c, _) = fixture();
        let mut args = args();
        args.related.push("missing".into());
        assert!(validate_related(&c, &args).is_err());
    }
}
