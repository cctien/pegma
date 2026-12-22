//! Check the selected papers against their providers and keep one current copy per source.
use crate::{
    arxiv, documents, local, map, net, openreview, papers, save, select, seq, text, validate,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

const FRESH_FOR: u64 = 24 * 60 * 60;
const BATCH_SIZE: usize = 50;

#[derive(Deserialize, Serialize)]
struct Observation<T> {
    checked_at: u64,
    value: T,
}

#[derive(Deserialize, Serialize)]
struct Provider<T> {
    observations: BTreeMap<String, Observation<Option<T>>>,
    retry_at: u64,
}

impl<T> Default for Provider<T> {
    fn default() -> Self {
        Self {
            observations: BTreeMap::new(),
            retry_at: 0,
        }
    }
}

impl<T> Provider<T> {
    fn fresh(&self, id: &str) -> Option<&Observation<Option<T>>> {
        self.observations.get(id).filter(|observation| {
            net::unix_seconds()
                .checked_sub(observation.checked_at)
                .is_some_and(|age| age < FRESH_FOR)
        })
    }

    fn deferred(&self) -> bool {
        net::unix_seconds() < self.retry_at
    }

    fn unavailable(&self) -> String {
        if self.deferred() {
            format!(
                "provider check deferred for {} seconds",
                self.retry_at.saturating_sub(net::unix_seconds())
            )
        } else {
            "no recent provider response".into()
        }
    }

    fn pause_after_failed_check(&mut self) {
        self.retry_at = self.retry_at.max(net::unix_seconds().saturating_add(300));
    }

    fn error(&mut self, label: &str, error: anyhow::Error) {
        if let Some(limit) = error.downcast_ref::<net::RateLimited>() {
            self.retry_at = limit.retry_at;
        }
        eprintln!("{label}: {error:#}");
    }

    fn observe(
        &mut self,
        label: &str,
        ids: &BTreeMap<String, String>,
        fetch: impl Fn(&[String]) -> Result<Batch<T>>,
    ) {
        let stale: Vec<_> = ids
            .keys()
            .filter(|id| self.fresh(id).is_none())
            .cloned()
            .collect();
        for batch in stale.chunks(BATCH_SIZE) {
            if self.deferred() {
                break;
            }
            match fetch(batch) {
                Ok(Batch {
                    mut observations,
                    unresolved,
                }) => {
                    let checked_at = net::unix_seconds();
                    self.observations.extend(batch.iter().filter_map(|id| {
                        let value = observations.remove(id);
                        (unresolved.is_none() || value.is_some())
                            .then(|| (id.clone(), Observation { checked_at, value }))
                    }));
                    if let Some(error) = unresolved {
                        self.error(label, error);
                        self.pause_after_failed_check();
                        break;
                    }
                }
                Err(error) => {
                    self.error(label, error);
                    self.pause_after_failed_check();
                    break;
                }
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
struct ArxivRevision {
    version: u32,
    entry: String,
}

#[derive(Deserialize, Serialize)]
struct VerifiedPdf {
    revision: String,
    sha256: String,
}

#[derive(Default, Deserialize, Serialize)]
struct Cache {
    arxiv: Provider<ArxivRevision>,
    openreview: Provider<openreview::PdfRevision>,
    verified: BTreeMap<String, VerifiedPdf>,
}

/// Preserve a successful current-API response even when the legacy API is unavailable.
struct Batch<T> {
    observations: BTreeMap<String, T>,
    unresolved: Option<anyhow::Error>,
}

impl<T> From<BTreeMap<String, T>> for Batch<T> {
    fn from(observations: BTreeMap<String, T>) -> Self {
        Self {
            observations,
            unresolved: None,
        }
    }
}

fn arxiv_revisions(root: &Path, ids: &[String]) -> Result<BTreeMap<String, ArxivRevision>> {
    let feed = arxiv::query_api(root, ids)?;
    let versions = papers::latest(&feed)?;
    ids.iter()
        .filter_map(|id| versions.get(id).map(|version| (id, version)))
        .map(|(id, &version)| {
            Ok((
                id.clone(),
                ArxivRevision {
                    version,
                    entry: arxiv::entry_feed(&feed, id)?,
                },
            ))
        })
        .collect()
}

fn run_arxiv(
    root: &Path,
    catalogue: &mut Value,
    dry: bool,
    ids: BTreeMap<String, String>,
    state: &mut Provider<ArxivRevision>,
) -> bool {
    state.observe("arXiv", &ids, |batch| {
        arxiv_revisions(root, batch).map(Batch::from)
    });
    let mut complete = true;
    for (id, key) in ids {
        let result = (|| -> Result<()> {
            let observation = state.fresh(&id).with_context(|| state.unavailable())?;
            let revision = observation
                .value
                .as_ref()
                .context("provider did not return this paper")?;
            let current = papers::local_version(&catalogue["papers"][&key], &id)?;
            if current >= revision.version {
                println!("{key}: arXiv up to date (v{current})");
            } else if state.deferred() && !dry {
                anyhow::bail!("download deferred by provider rate limit");
            } else if dry {
                println!("{key}: arXiv v{} available", revision.version);
            } else {
                papers::install_revision(
                    root,
                    catalogue,
                    &key,
                    &id,
                    revision.version,
                    &revision.entry,
                    true,
                )?;
                println!("{key}: installed arXiv v{}", revision.version);
            }
            Ok(())
        })();
        if let Err(error) = result {
            state.error(&format!("{key} (arXiv)"), error);
            complete = false;
        }
    }
    complete
}

fn review_source(document: &Value) -> Option<String> {
    [
        document["source"].as_str(),
        document["landing_page"].as_str(),
    ]
    .into_iter()
    .flatten()
    .find_map(openreview::forum_id)
}

fn review_document(paper: &Value, id: &str) -> Result<Option<usize>> {
    let matches: Vec<_> = seq(&paper["documents"])?
        .iter()
        .enumerate()
        .filter(|(_, document)| review_source(document).as_deref() == Some(id))
        .map(|(index, _)| index)
        .collect();
    ensure!(
        matches.len() <= 1,
        "several PDFs claim this OpenReview submission"
    );
    Ok(matches.first().copied())
}

fn review_destination(paper: &Value, index: Option<usize>, venue: Option<&str>) -> Result<String> {
    if let Some(index) = index {
        return Ok(text(&paper["documents"][index]["path"])?.to_owned());
    }
    let venue = venue.context("OpenReview has no accepted venue for a new PDF")?;
    let directory = text(&paper["directory"])?.trim_end_matches('/');
    let name = documents::named_filename(paper, text(&paper["title"])?, venue)?;
    Ok(format!("{directory}/{name}"))
}

fn install_review_pdf(
    root: &Path,
    catalogue: &mut Value,
    key: &str,
    index: Option<usize>,
    relative: &str,
    staged: tempfile::NamedTempFile,
    document: Value,
) -> Result<()> {
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *catalogue,
        "catalogue.yaml changed; retry"
    );
    let mut next = catalogue.clone();
    let records = next["papers"][key]["documents"]
        .as_sequence_mut()
        .context("Expected documents")?;
    let destination = root.join(relative);
    let backup = if let Some(index) = index {
        records[index] = document;
        let backup = tempfile::tempdir_in(destination.parent().context("No PDF directory")?)?;
        fs::hard_link(&destination, backup.path().join("original.pdf"))?;
        staged.persist(&destination).map_err(|error| error.error)?;
        Some(backup)
    } else {
        records.push(document);
        staged
            .persist_noclobber(&destination)
            .map_err(|error| error.error)?;
        None
    };
    let result = (|| {
        validate(root, &next)?;
        ensure!(
            fs::read(root.join("catalogue.yaml"))? == original,
            "catalogue.yaml changed; retry"
        );
        save(root, &next)
    })();
    if let Err(error) = result {
        if let Some(backup) = backup {
            if let Err(restore) = fs::rename(backup.path().join("original.pdf"), &destination) {
                let recovery = backup.keep();
                anyhow::bail!(
                    "{error:#}. Could not restore {relative}: {restore}. Recovery copy in {}",
                    recovery.display()
                );
            }
        } else {
            fs::remove_file(destination)?;
        }
        return Err(error);
    }
    *catalogue = next;
    Ok(())
}

struct ReviewUpdate<'a> {
    root: &'a Path,
    client: &'a openreview::Client,
    dry: bool,
    deferred: bool,
}

impl ReviewUpdate<'_> {
    fn apply(
        &self,
        catalogue: &mut Value,
        key: &str,
        id: &str,
        observation: &Observation<Option<openreview::PdfRevision>>,
        verified: &mut BTreeMap<String, VerifiedPdf>,
    ) -> Result<()> {
        let paper = &catalogue["papers"][key];
        let revision = observation
            .value
            .as_ref()
            .context("provider did not return this submission")?;
        let index = review_document(paper, id)?;
        let relative = review_destination(paper, index, revision.venue.as_deref())?;
        let dir = local(self.root, text(&paper["directory"])?)?;
        let destination = self.root.join(&relative);
        ensure!(
            destination.starts_with(&dir) && !dir.eq(self.root),
            "PDF needs a path inside its paper directory"
        );
        let local_hash = if index.is_some() {
            ensure!(
                local(self.root, &relative)? == destination
                    && fs::symlink_metadata(&destination)?.is_file(),
                "Expected a regular PDF within the paper directory"
            );
            Some(crate::pdftext::sha256(&destination)?)
        } else {
            crate::rename::vacant(&destination, None)?;
            None
        };
        let revision_key = if let Some(attachment) = &revision.attachment {
            attachment.clone()
        } else if let Some(modified) = revision.modified {
            format!("modified:{modified}")
        } else {
            format!("checked:{}", observation.checked_at)
        };
        let document = index.map(|index| &paper["documents"][index]);
        if let Some(provenance) = document.map(|document| &document["openreview"]) {
            let older = match (provenance["modified"].as_i64(), revision.modified) {
                (Some(installed), Some(observed)) => observed < installed,
                _ => provenance["observed_at"]
                    .as_u64()
                    .is_some_and(|installed| observation.checked_at < installed),
            };
            ensure!(
                !older,
                "the cached observation predates the installed OpenReview PDF"
            );
        }
        let committed = document.is_some_and(|document| {
            document["openreview"]["revision"].as_str() == Some(&revision_key)
                && document["openreview"]["sha256"].as_str() == local_hash.as_deref()
        });
        let verified_key = format!("{id}:{key}");
        let matches = verified.get(&verified_key).is_some_and(|entry| {
            entry.revision == revision_key && Some(entry.sha256.as_str()) == local_hash.as_deref()
        });
        if committed || matches {
            println!("{key}: OpenReview PDF up to date");
            return Ok(());
        }
        if self.dry {
            println!("{key}: OpenReview PDF needs verification (preview)");
            return Ok(());
        }
        ensure!(!self.deferred, "download deferred by provider rate limit");
        let staged = tempfile::NamedTempFile::new_in(&dir)?;
        self.client.download_revision(id, revision, staged.path())?;
        crate::validate_pdf(self.root, staged.path())?;
        let sha256 = crate::pdftext::sha256(staged.path())?;
        if local_hash.as_deref() == Some(&sha256) {
            println!("{key}: OpenReview PDF is unchanged");
        } else {
            let mut next = document
                .cloned()
                .unwrap_or(Value::Mapping(Default::default()));
            next["path"] = relative.as_str().into();
            next["source"] = openreview::pdf_url(id).into();
            next["downloaded"] = net::today().into();
            if index.is_none() {
                let venue = revision
                    .venue
                    .as_deref()
                    .context("No accepted OpenReview venue")?;
                next["version"] = venue.into();
                next["venue"] = venue.into();
            }
            next["openreview"] = serde_yaml::to_value(serde_json::json!({
                "revision": revision_key,
                "sha256": sha256,
                "modified": revision.modified,
                "observed_at": observation.checked_at,
            }))?;
            install_review_pdf(self.root, catalogue, key, index, &relative, staged, next)?;
            println!("{key}: installed OpenReview PDF");
        }
        verified.insert(
            verified_key,
            VerifiedPdf {
                revision: revision_key,
                sha256,
            },
        );
        Ok(())
    }
}

fn run_openreview(
    root: &Path,
    catalogue: &mut Value,
    dry: bool,
    ids: BTreeMap<String, String>,
    cache: &mut Cache,
) -> bool {
    if ids.is_empty() {
        return true;
    }
    let Some(client) = openreview::Client::from_env(root) else {
        eprintln!(
            "OpenReview: skipped {} submissions. Set {}",
            ids.len(),
            openreview::CREDENTIALS
        );
        return false;
    };
    let state = &mut cache.openreview;
    state.observe("OpenReview", &ids, |batch| {
        let mut found = client.revisions(false, batch)?;
        let missing: Vec<_> = batch
            .iter()
            .filter(|id| !found.contains_key(*id))
            .cloned()
            .collect();
        if !missing.is_empty() {
            match client.revisions(true, &missing) {
                Ok(legacy) => found.extend(legacy),
                Err(error) => {
                    return Ok(Batch {
                        observations: found,
                        unresolved: Some(error),
                    });
                }
            }
        }
        Ok(found.into())
    });
    let mut complete = true;
    for (id, key) in ids {
        let result = state
            .fresh(&id)
            .with_context(|| state.unavailable())
            .and_then(|observation| {
                ReviewUpdate {
                    root,
                    client: &client,
                    dry,
                    deferred: state.deferred(),
                }
                .apply(catalogue, &key, &id, observation, &mut cache.verified)
            });
        if let Err(error) = result {
            state.error(&format!("{key} (OpenReview)"), error);
            complete = false;
        }
    }
    complete
}

fn register(provider: &mut BTreeMap<String, String>, id: String, key: &str) -> Result<()> {
    ensure!(
        provider.insert(id.clone(), key.to_owned()).is_none(),
        "Source {id} belongs to several selected papers. Resolve duplicate records first"
    );
    Ok(())
}

pub(crate) fn run(root: &Path, catalogue: &mut Value, dry: bool, ids: Vec<String>) -> Result<bool> {
    if !dry {
        crate::clean(root)?;
    }
    let mut arxiv = BTreeMap::new();
    let mut openreview = BTreeMap::new();
    for key in ids {
        let paper = &catalogue["papers"][&key];
        let arxiv_id = crate::paper_id(paper);
        let forums: std::collections::BTreeSet<_> = paper["sources"]["openreview"]
            .as_str()
            .and_then(openreview::forum_id)
            .into_iter()
            .chain(seq(&paper["documents"])?.iter().filter_map(review_source))
            .collect();
        if arxiv_id.is_none() && forums.is_empty() {
            println!("{key}: no supported update source");
        }
        if let Some(id) = arxiv_id {
            register(&mut arxiv, id, &key)?;
        }
        for id in forums {
            register(&mut openreview, id, &key)?;
        }
    }
    if arxiv.is_empty() && openreview.is_empty() {
        return Ok(true);
    }
    let git_dir = crate::run(
        root,
        &[
            "git",
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ],
    )?;
    let directory = PathBuf::from(git_dir.trim()).join("pegma");
    fs::create_dir_all(&directory)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("paper-updates.lock"))?;
    lock.try_lock()
        .context("Another paper update check is running")?;
    let path = directory.join("paper-updates.json");
    let before = crate::store::read_optional(&path)?;
    let mut cache: Cache = before
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()
        .with_context(|| format!("Invalid paper update cache at {}", path.display()))?
        .unwrap_or_default();
    let complete = net::update_requests(|| {
        let arxiv_complete = run_arxiv(root, catalogue, dry, arxiv, &mut cache.arxiv);
        let openreview_complete = run_openreview(root, catalogue, dry, openreview, &mut cache);
        arxiv_complete && openreview_complete
    });
    let after = serde_json::to_vec(&cache)?;
    if before.as_deref() != Some(&after)
        && let Err(error) = crate::store::write(&path, &after)
    {
        eprintln!("Could not save paper update cache: {error:#}");
        return Ok(false);
    }
    Ok(complete)
}

pub(crate) fn selection(
    catalogue: &Value,
    shelf: Option<&crate::shelf::Shelf>,
    ids: Vec<String>,
) -> Result<Vec<String>> {
    match shelf {
        Some(shelf) if ids.is_empty() => shelf.selected_papers(),
        _ => select(map(&catalogue["papers"])?, ids),
    }
}
