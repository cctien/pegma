//! Attach a PDF or repository to a known paper.
use crate::{
    bib, curl, documents, doi,
    identity::{self, Identifier},
    local, map, openreview, rename,
    repository::{self, Repository, Role},
    save, seq, text, today, validate, validate_pdf,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_yaml::{Mapping, Value};
use std::{fs, path::Path};

#[derive(Args)]
pub struct Attach {
    /// Paper ID from catalogue.yaml.
    #[arg(add = ArgValueCandidates::new(crate::complete::papers))]
    pub id: String,
    /// arXiv or OpenReview URL, DOI, proceedings page, PDF path or URL, GitHub URL, or registered repository ID.
    #[arg(value_name = "SOURCE", add = ArgValueCandidates::new(crate::complete::repositories))]
    pub location: String,
    /// Published PDF label. Defaults to the source's inferred venue, then the paper's venue.
    #[arg(long)]
    pub version: Option<String>,
    /// Landing page to record in the paper's sources (inferred for proceedings pages).
    #[arg(long)]
    pub page: Option<String>,
    /// Repository relationship. A new link defaults to reference.
    #[arg(long, value_enum, conflicts_with_all = ["version", "page"])]
    pub role: Option<Role>,
    /// Preview the changes. Pegma may query metadata but downloads no PDF or repository.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// HTTPS PDF URL, or None for a local file.
    pub pdf: Option<String>,
    pub page: Option<String>,
    pub version: Option<String>,
    /// An OpenReview submission, downloaded while signed in.
    pub openreview: Option<String>,
    /// A DOI with metadata from the publisher or Crossref.
    pub doi: Option<String>,
}

/// Derive PDF, landing page and venue from well-known proceedings URL layouts.
pub fn resolve(url: &str) -> Result<Plan> {
    if let Some(doi) = doi::reference(url) {
        return Ok(Plan {
            pdf: None,
            page: Some(doi::url(&doi)),
            version: None,
            openreview: None,
            doi: Some(doi),
        });
    }
    let rest = url
        .strip_prefix("https://")
        .context("Use an https:// URL or a local PDF path")?;
    let (host, path) = rest.split_once('/').context("URL has no path")?;
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let segments: Vec<_> = path.split('/').collect();
    let venue = match host {
        "proceedings.neurips.cc" | "papers.neurips.cc" | "papers.nips.cc" => Some("NeurIPS"),
        "proceedings.iclr.cc" => Some("ICLR"),
        _ => None,
    };
    if let Some(venue) = venue
        && let Some(index) = segments.iter().position(|s| matches!(*s, "hash" | "file"))
    {
        let year = segments.get(index.wrapping_sub(1)).copied().unwrap_or("");
        let name = segments.get(index + 1).copied().unwrap_or("");
        let (hash, tail) = name.split_once('-').unwrap_or((name, ""));
        ensure!(
            year.len() == 4
                && year.bytes().all(|b| b.is_ascii_digit())
                && hash.len() == 32
                && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "Unrecognized {venue} proceedings URL"
        );
        // Abstract-Conference.html and Paper-Conference.pdf share the track suffix.
        let track = tail
            .strip_prefix("Abstract")
            .or_else(|| tail.strip_prefix("Paper"))
            .and_then(|t| t.strip_suffix(".html").or_else(|| t.strip_suffix(".pdf")))
            .context("Unrecognized proceedings file name")?;
        ensure!(
            track.is_empty()
                || (track.starts_with('-')
                    && track[1..]
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')),
            "Unrecognized proceedings track"
        );
        let base = format!("https://{host}/paper_files/paper/{year}");
        let label = if track.contains("Datasets_and_Benchmarks") {
            format!("{venue} {year} Datasets and Benchmarks Track")
        } else {
            format!("{venue} {year}")
        };
        return Ok(Plan {
            pdf: Some(format!("{base}/file/{hash}-Paper{track}.pdf")),
            page: Some(format!("{base}/hash/{hash}-Abstract{track}.html")),
            version: Some(label),
            openreview: None,
            doi: None,
        });
    }
    if host == "proceedings.mlr.press"
        && path.ends_with(".html")
        && let Some(bib::Venue::Pmlr(page)) = bib::Venue::parse(url)
    {
        // A PMLR landing page can link to a PDF on a different host.
        return Ok(Plan {
            pdf: None,
            page: Some(page),
            version: None,
            openreview: None,
            doi: None,
        });
    }
    if let Some(id) = openreview::forum_id(url) {
        return Ok(Plan {
            pdf: Some(openreview::pdf_url(&id)),
            page: Some(openreview::forum_url(&id)),
            version: None,
            openreview: Some(id),
            doi: None,
        });
    }
    Ok(Plan {
        pdf: Some(url.to_owned()),
        page: None,
        version: None,
        openreview: None,
        doi: None,
    })
}

pub(crate) fn proceedings_source(location: &str) -> Result<Option<String>> {
    if source_kind(location) == "proceedings" {
        return Ok(resolve(location)?.page);
    }
    Ok(None)
}

/// The sources key for a landing page, following the collection's existing names.
pub fn source_kind(page: &str) -> &'static str {
    let host = page
        .strip_prefix("https://")
        .and_then(|r| r.split('/').next())
        .unwrap_or("");
    match host {
        "openreview.net" | "www.openreview.net" => "openreview",
        "doi.org" | "dx.doi.org" => "published_version",
        "proceedings.neurips.cc"
        | "papers.neurips.cc"
        | "papers.nips.cc"
        | "proceedings.iclr.cc"
        | "proceedings.mlr.press" => "proceedings",
        _ => "published_version",
    }
}

fn source_owner(catalogue: &Value, paper: &str, identifier: &Identifier) -> Result<()> {
    if let Some(owner) = identity::owner(catalogue, identifier)? {
        ensure!(owner == paper, "{identifier} already belongs to {owner}");
    }
    Ok(())
}

pub fn attach(root: &Path, catalogue: &mut Value, args: Attach) -> Result<()> {
    crate::catalogue::require(map(&catalogue["papers"])?, "paper", &args.id)?;
    let url = url::Url::parse(&args.location).ok();
    let host = url
        .as_ref()
        .and_then(url::Url::host_str)
        .unwrap_or_default();
    let registered = map(&catalogue["repositories"])?.contains_key(args.location.as_str());
    let remote = Repository::parse(&args.location).ok();
    if registered || remote.is_some() {
        ensure!(
            args.version.is_none() && args.page.is_none(),
            "--version and --page apply to published PDFs"
        );
    }
    if registered {
        return crate::edit::link(
            root,
            catalogue,
            &args.id,
            &args.location,
            args.role,
            args.dry_run,
        );
    }
    if let Some(repo) = remote {
        repository::add(
            root,
            catalogue,
            &repository::Import {
                paper: Some(&args.id),
                role: args.role,
                dry_run: args.dry_run,
            },
            &repo,
        )?;
        return Ok(());
    }
    ensure!(
        !matches!(host, "github.com" | "www.github.com")
            && !args.location.starts_with("git@github.com:"),
        "Expected a GitHub repository URL, such as https://github.com/owner/repository"
    );
    ensure!(
        args.role.is_none(),
        "--role applies to GitHub repositories or registered repository IDs"
    );
    let reference = match doi::reference(&args.location)
        .as_deref()
        .and_then(doi::arxiv_id)
    {
        Some(id) => Some(crate::arxiv::Reference { id, version: None }),
        None if matches!(host, "arxiv.org" | "www.arxiv.org" | "export.arxiv.org") => {
            Some(crate::arxiv::Reference::parse(&args.location)?)
        }
        None => None,
    };
    if let Some(reference) = reference {
        ensure!(
            args.version.is_none() && args.page.is_none(),
            "--version and --page apply to published PDFs; arXiv supplies its own revision"
        );
        arxiv(root, catalogue, &args.id, &reference, args.dry_run)?;
    } else {
        published(root, catalogue, args)?;
    }
    Ok(())
}

pub(crate) fn arxiv(
    root: &Path,
    catalogue: &mut Value,
    key: &str,
    reference: &crate::arxiv::Reference,
    dry: bool,
) -> Result<bool> {
    source_owner(catalogue, key, &Identifier::Arxiv(reference.id.clone()))?;
    let paper = &catalogue["papers"][key];
    if let Some(known) = crate::paper_id(paper) {
        ensure!(known == reference.id, "{key} already has arXiv {known}");
    }
    let current = crate::papers::local_version(paper, &reference.id)?;
    if current != 0 {
        println!(
            "{key}: arXiv v{current} already attached. Check for newer revisions with pegma update-papers {key}."
        );
        return Ok(false);
    }
    if dry {
        println!("{key}: attach arXiv {} (preview)", reference.identifier());
        return Ok(false);
    }
    let feed = crate::arxiv::query(root, &[reference.identifier()])?;
    let metadata = crate::arxiv::metadata_for(&feed, reference)?;
    let version = metadata
        .reference
        .version
        .context("arXiv did not return a revision")?;
    crate::papers::install_revision(root, catalogue, key, &reference.id, version, &feed, false)?;
    println!("{key}: attached arXiv v{version}.");
    Ok(true)
}

#[derive(Debug)]
pub(crate) struct NoPublishedPdf(String);
impl std::fmt::Display for NoPublishedPdf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NoPublishedPdf {}

fn same_source(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    if let (Some(left), Some(right)) = (Identifier::parse(left), Identifier::parse(right)) {
        return left == right;
    }
    let normalize = |value: &str| {
        let mut url = url::Url::parse(value).ok()?;
        url.set_fragment(None);
        Some(url)
    };
    normalize(left)
        .zip(normalize(right))
        .is_some_and(|(left, right)| left == right)
}

fn already_attached(paper: &Value, id: &str, urls: &[Option<&str>]) -> Result<bool> {
    for document in seq(&paper["documents"])? {
        let sources = [
            document["source"].as_str(),
            document["landing_page"].as_str(),
        ];
        if sources
            .into_iter()
            .flatten()
            .any(|source| urls.iter().flatten().any(|url| same_source(source, url)))
        {
            println!("{id}: already attached as {}.", text(&document["path"])?);
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn published(root: &Path, c: &mut Value, args: Attach) -> Result<bool> {
    let is_url = args.location.contains("://") || doi::parse(&args.location).is_some();
    let mut plan = if is_url {
        resolve(&args.location)?
    } else {
        let file = Path::new(&args.location);
        ensure!(
            file.is_file(),
            "No such PDF file or registered repository: {}",
            args.location
        );
        Plan {
            pdf: None,
            page: None,
            version: None,
            openreview: None,
            doi: None,
        }
    };
    let original_page = plan.page.clone();
    if let Some(id) = original_page
        .as_deref()
        .or(args.page.as_deref())
        .and_then(Identifier::parse)
    {
        source_owner(c, &args.id, &id)?;
    }
    if already_attached(
        &c["papers"][&args.id],
        &args.id,
        &[plan.pdf.as_deref(), original_page.as_deref()],
    )? {
        return Ok(false);
    }
    if plan.pdf.is_none()
        && plan.doi.is_none()
        && is_url
        && let Some(page) = plan.page.as_deref()
        && matches!(bib::Venue::parse(page), Some(bib::Venue::Pmlr(_)))
    {
        let html = curl(root, page, None)
            .with_context(|| format!("Cannot read PMLR proceedings page {page}"))?;
        plan.pdf = Some(crate::pmlr::pdf_url(page, &html)?);
    }
    if let Some(page) = &args.page {
        ensure!(
            page.starts_with("https://"),
            "--page must be an https:// URL"
        );
        plan.page = Some(page.clone());
    }
    // OpenReview needs a signed-in session, for the PDF and for the venue.
    let openreview = match &plan.openreview {
        Some(id) => {
            let client = openreview::Client::from_env(root).with_context(|| {
                format!(
                    "OpenReview requires signing in: set {} (for example with fnox), or save the PDF and attach the file with --page {}",
                    openreview::CREDENTIALS,
                    args.location
                )
            })?;
            let submission = client.submission(id)?;
            let venue = submission.venue.as_deref().unwrap_or("no venue");
            println!("OpenReview: {} ({venue})", submission.title);
            let title = text(&c["papers"][&args.id]["title"])?;
            if !submission.title.trim().eq_ignore_ascii_case(title.trim()) {
                println!("Warning: the catalogue title is {title:?}");
            }
            match submission.venue.as_deref().map(openreview::venue_label) {
                Some(Some(label)) => plan.version = Some(label),
                Some(None) if args.version.is_none() => bail!(
                    "OpenReview lists this as {venue:?}, not an accepted paper; pass --version to attach it anyway"
                ),
                _ => {}
            }
            Some((client, submission))
        }
        None => None,
    };
    if let Some(doi) = plan.doi.clone() {
        let work = doi::work(root, &doi)?;
        let publisher = if crate::dagstuhl::is_doi(&doi) {
            "Dagstuhl"
        } else {
            "Crossref"
        };
        println!("{publisher}: {} ({})", work.title, work.venue);
        let title = text(&c["papers"][&args.id]["title"])?;
        if bib::comparable(&work.title) != bib::comparable(title) {
            println!("Warning: the catalogue title is {title:?}");
        }
        plan.version = Some(work.venue);
        plan.pdf = Some(work.pdfs.into_iter().next().ok_or_else(|| NoPublishedPdf(format!(
            "{publisher} lists no open PDF for {doi}. Download it and attach the file with --page {}",
            doi::url(&doi)
        )))?);
    }
    let inferred = plan.version.take();
    let recorded = c["papers"][&args.id]["venue"].as_str().map(str::to_owned);
    let version = args
        .version
        .clone()
        .or(inferred.clone())
        .or(recorded.clone())
        .context(
            "Pass --version with the venue, e.g. --version \"ICML 2023\" (or record it with pegma venues)",
        )?;
    ensure!(!version.trim().is_empty(), "--version must not be empty");
    let paper = &c["papers"][&args.id];
    if already_attached(paper, &args.id, &[plan.pdf.as_deref()])? {
        return Ok(false);
    }
    let directory = text(&paper["directory"])?.trim_end_matches('/').to_owned();
    let dir = local(root, &directory)?;
    let name = documents::named_filename(paper, text(&paper["title"])?, &version)?;
    let relative = format!("{directory}/{name}");
    let destination = root.join(&relative);
    if !is_url
        && seq(&paper["documents"])?
            .iter()
            .any(|document| document["path"].as_str() == Some(&relative))
        && crate::pdftext::sha256(&destination)?
            == crate::pdftext::sha256(Path::new(&args.location))?
    {
        println!("{}: already attached as {relative}.", args.id);
        return Ok(false);
    }
    rename::vacant(&destination, None).with_context(|| {
        format!("Cannot attach a different PDF at {relative}. Choose a distinct --version label")
    })?;
    let mut next = c.clone();
    let mut document = Mapping::new();
    document.insert("path".into(), relative.clone().into());
    document.insert("version".into(), version.clone().into());
    document.insert("venue".into(), version.clone().into());
    if let Some(pdf) = &plan.pdf {
        document.insert("source".into(), pdf.clone().into());
        document.insert("downloaded".into(), today().into());
    }
    if let Some(page) = original_page.as_ref().or(plan.page.as_ref()) {
        document.insert("landing_page".into(), page.clone().into());
    }
    // A venue read from a proceedings URL is certain; typed labels may say more.
    if let (None, Some(venue), None) = (&recorded, &inferred, &args.version) {
        next["papers"][&args.id]["venue"] = venue.clone().into();
    }
    next["papers"][&args.id]["documents"]
        .as_sequence_mut()
        .context("Expected documents list")?
        .push(Value::Mapping(document));
    let mut kept = None;
    if let Some(page) = &plan.page {
        let kind = source_kind(page);
        let sources = next["papers"][&args.id]["sources"]
            .as_mapping_mut()
            .context("Expected sources mapping")?;
        match sources.get(kind).and_then(Value::as_str) {
            Some(existing) if existing != page => kept = Some((kind, existing.to_owned())),
            Some(_) => {}
            None => {
                sources.insert(kind.into(), page.clone().into());
            }
        }
    }
    println!(
        "{}: {} → {relative}{}",
        args.id,
        plan.pdf.as_deref().unwrap_or(&args.location),
        if args.dry_run { " (preview)" } else { "" }
    );
    if let Some(page) = &plan.page {
        match &kept {
            Some((kind, existing)) => {
                println!("Sources: {kind} already records {existing}; {page} not added")
            }
            None => println!("Sources: {}: {page}", source_kind(page)),
        }
    }
    if args.dry_run {
        return Ok(false);
    }
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    let staged = tempfile::NamedTempFile::new_in(&dir)?;
    match (&openreview, &plan.pdf) {
        (Some((client, submission)), _) => client.download_pdf(submission, staged.path())?,
        (None, Some(url)) => {
            curl(root, url, Some(staged.path()))?;
        }
        (None, None) => {
            fs::copy(&args.location, staged.path())?;
        }
    }
    validate_pdf(root, staged.path())?;
    staged
        .persist_noclobber(&destination)
        .map_err(|e| e.error)
        .with_context(|| format!("Cannot create {relative}"))?;
    let result = (|| {
        validate(root, &next)?;
        ensure!(
            fs::read(root.join("catalogue.yaml"))? == original,
            "catalogue.yaml changed during download; retry"
        );
        save(root, &next)
    })();
    if let Err(error) = result {
        fs::remove_file(&destination)?;
        return Err(error);
    }
    *c = next;
    let citation = text(&c["papers"][&args.id]["citation"])?;
    let preprint = fs::read_to_string(local(root, citation)?)
        .ok()
        .and_then(|b| bib::entries(&b).ok())
        .is_some_and(|e| e.len() == 1 && e[0].cites_preprint());
    println!("Attached {relative}.");
    if preprint {
        if plan.page.as_deref().and_then(bib::Venue::parse).is_some() {
            println!(
                "The citation still cites arXiv. Upgrade it with: pegma bib --upgrade {}",
                args.id
            );
        } else {
            println!(
                "The citation still cites arXiv; update {citation} by hand or with pegma bib --upgrade {} --from <doi-or-proceedings-url>",
                args.id
            );
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proceedings_pages_resolve_to_pdfs_and_labels() {
        let plan = resolve("https://proceedings.neurips.cc/paper_files/paper/2024/hash/85970f7bbc821852c1d17052b88c2451-Abstract-Conference.html").unwrap();
        assert_eq!(
            plan.pdf.unwrap(),
            "https://proceedings.neurips.cc/paper_files/paper/2024/file/85970f7bbc821852c1d17052b88c2451-Paper-Conference.pdf"
        );
        assert_eq!(plan.version.unwrap(), "NeurIPS 2024");
        let plan = resolve("https://proceedings.neurips.cc/paper/2018/hash/53f0d7c537d99b3824f0f99d62ea2428-Abstract.html").unwrap();
        assert_eq!(
            plan.pdf.unwrap(),
            "https://proceedings.neurips.cc/paper_files/paper/2018/file/53f0d7c537d99b3824f0f99d62ea2428-Paper.pdf"
        );
        assert_eq!(
            plan.page.unwrap(),
            "https://proceedings.neurips.cc/paper_files/paper/2018/hash/53f0d7c537d99b3824f0f99d62ea2428-Abstract.html"
        );
        let plan = resolve("https://proceedings.iclr.cc/paper_files/paper/2025/file/f11b71773294e68ffc9ec6792dd9d163-Paper-Conference.pdf").unwrap();
        assert_eq!(plan.version.unwrap(), "ICLR 2025");
        let plan = resolve("https://proceedings.neurips.cc/paper_files/paper/2023/hash/0123456789abcdef0123456789abcdef-Abstract-Datasets_and_Benchmarks.html").unwrap();
        assert_eq!(
            plan.version.unwrap(),
            "NeurIPS 2023 Datasets and Benchmarks Track"
        );
        let plan = resolve("https://proceedings.mlr.press/v202/ma23c.html").unwrap();
        assert!(plan.pdf.is_none());
        assert_eq!(
            plan.page.unwrap(),
            "https://proceedings.mlr.press/v202/ma23c.html"
        );
        assert!(plan.version.is_none());
        let plan = resolve("https://example.org/paper.pdf").unwrap();
        assert_eq!(plan.pdf.unwrap(), "https://example.org/paper.pdf");
        assert!(resolve("http://example.org/paper.pdf").is_err());
        let plan = resolve("https://openreview.net/forum?id=sNFLN3itAd").unwrap();
        assert_eq!(plan.openreview.as_deref(), Some("sNFLN3itAd"));
        assert_eq!(
            plan.pdf.unwrap(),
            "https://openreview.net/pdf?id=sNFLN3itAd"
        );
        assert_eq!(
            plan.page.unwrap(),
            "https://openreview.net/forum?id=sNFLN3itAd"
        );
        assert!(resolve("https://proceedings.neurips.cc/paper/2018/hash/../x").is_err());
        assert_eq!(source_kind("https://doi.org/10.1/x"), "published_version");
        assert_eq!(
            source_kind("https://proceedings.mlr.press/v1/a.html"),
            "proceedings"
        );
    }
}
