//! Refresh bounded, private observations and derive notices from the current local selection.
use crate::{
    code, git, identity, limits, list, map, metrics,
    monitor::{self, Check},
    net,
    policy::{self, Tracking},
    scholar, select, seq, show, store, submodule, text, update, urls,
};
use anyhow::{Context, Result, ensure};
use clap_complete::ArgValueCandidates;
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const DAY: u64 = 86400;
type Checks = BTreeMap<String, Check>;

#[derive(clap::Args)]
pub struct Outdated {
    /// Check due sources within the configured request budget.
    #[arg(long)]
    refresh: bool,
    /// Send a desktop notification when the store's notices change.
    #[arg(long, requires = "refresh", conflicts_with = "ids")]
    notify: bool,
    /// Print notices grouped by paper and repository as JSON.
    #[arg(long)]
    json: bool,
    /// Paper IDs. Omit for this shelf or store.
    #[arg(add=ArgValueCandidates::new(crate::complete::papers))]
    ids: Vec<String>,
}

pub fn interval(paper: &Value) -> Result<u64> {
    let u = &policy::get()?.updates;
    let today = net::civil_date((net::unix_seconds() / DAY) as i64);
    let month = |date: &str| -> Option<i32> {
        let year = date.get(..4)?.parse::<i32>().ok()?;
        let month = date.get(5..7)?.parse::<i32>().ok()?;
        Some(year * 12 + month)
    };
    let age = crate::paper_id(paper).and_then(|id| {
        let date = id.split('/').next_back()?;
        let year = date.get(..2)?.parse::<i32>().ok()?;
        let m = date.get(2..4)?.parse::<i32>().ok()?;
        let y = if year >= 91 { 1900 + year } else { 2000 + year };
        Some(month(&today)? - (y * 12 + m))
    });
    let days = if list::has_published(paper)? {
        if age.is_some_and(|m| m >= 36) {
            u.archive_days
        } else {
            u.published_days
        }
    } else if age.is_some_and(|m| m < 3) || paper["sources"]["openreview"].is_string() {
        u.recent_days
    } else if age.is_some_and(|m| m < 12) {
        u.preprint_days.min(3)
    } else {
        u.preprint_days
    };
    Ok(DAY * u64::from(days))
}

pub fn repositories(c: &Value, ids: &[String], all: bool) -> Result<Vec<String>> {
    if all {
        return select(map(&c["repositories"])?, vec![]);
    }
    let mut repos = BTreeSet::new();
    for id in ids {
        for link in seq(&c["papers"][id]["implementations"])? {
            repos.insert(text(&link["repository"])?.to_owned());
        }
    }
    Ok(repos.into_iter().collect())
}

enum Source {
    Doi(String),
    Site {
        url: String,
        path: String,
        pdf: bool,
    },
    Code {
        id: String,
        url: String,
        path: String,
    },
}
struct Job {
    source: Source,
    period: u64,
    owner: String,
}
impl Job {
    fn check(&self, root: &Path, old: &Check) -> Result<Check> {
        match &self.source {
            Source::Doi(id) => monitor::publication(root, id),
            Source::Site { url, path, pdf } => {
                monitor::website(root, url, &crate::local(root, path)?, *pdf, old)
            }
            Source::Code { id, url, path } => {
                let Some(pin) = submodule::pinned(root, path)? else {
                    return Ok(Check::default());
                };
                let (reference, sha) = code::target(root, id, url)?;
                let mut result = Check::default();
                if pin != sha {
                    result.messages.push(format!(
                        "Upstream {reference} differs ({} → {})",
                        &pin[..7],
                        &sha[..7]
                    ));
                    result.target = Some(pin);
                }
                Ok(result)
            }
        }
    }
}

fn jobs(c: &Value, ids: &[String], repos: &[String]) -> Result<BTreeMap<String, Job>> {
    let mut jobs = BTreeMap::new();
    let config = &policy::get()?.updates;
    for id in ids {
        let paper = &c["papers"][id];
        for identifier in identity::of(paper) {
            if let identity::Identifier::Doi(doi) = identifier {
                jobs.insert(
                    format!("doi:{doi}"),
                    Job {
                        owner: id.clone(),
                        period: interval(paper)?,
                        source: Source::Doi(doi),
                    },
                );
            }
        }
        if config.websites.is_empty() {
            continue;
        }
        for doc in seq(&paper["documents"])? {
            let path = text(&doc["path"])?;
            let pdf = path.to_ascii_lowercase().ends_with(".pdf");
            let raw = if pdf {
                doc["source"].as_str()
            } else if crate::documents::is_web(paper) {
                paper["sources"]["web"].as_str()
            } else {
                None
            };
            let Some(url) = raw.and_then(urls::web_url) else {
                continue;
            };
            if url.scheme() != "https"
                || url.port().is_some()
                || !config
                    .websites
                    .iter()
                    .any(|h| Some(h.as_str()) == url.domain())
                || crate::documents::arxiv(paper, doc)?.is_some()
                || update::review_source(doc).is_some()
            {
                continue;
            }
            let hash = crate::pdftext::sha256_reader(url.as_str().as_bytes())?;
            jobs.insert(
                format!("site:{hash}:{id}:{path}"),
                Job {
                    owner: id.clone(),
                    period: u64::from(config.website_days) * DAY,
                    source: Source::Site {
                        url: url.into(),
                        path: path.into(),
                        pdf,
                    },
                },
            );
        }
    }
    for id in repos {
        let repo = &c["repositories"][id];
        let url = text(&repo["url"])?;
        let mode = match code::tracking(id)? {
            Tracking::Pinned => continue,
            Tracking::Tags => "tags",
            Tracking::Branch => "branch",
        };
        let path = text(&repo["path"])?.trim_end_matches('/');
        jobs.insert(
            format!("code:{mode}:{url}"),
            Job {
                owner: id.clone(),
                period: DAY,
                source: Source::Code {
                    id: id.clone(),
                    url: url.into(),
                    path: path.into(),
                },
            },
        );
    }
    Ok(jobs)
}
fn read(path: &Path) -> Result<Checks> {
    Ok(store::read_optional(path)?
        .map(|data| serde_json::from_slice(&data))
        .transpose()?
        .unwrap_or_default())
}

/// Schedule oldest observations first so large collections resume across runs.
fn check_jobs(root: &Path, plan: &BTreeMap<String, Job>) -> Result<bool> {
    let dir = git::private_dir(root)?;
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("discovery.lock"))?;
    lock.try_lock()
        .context("Another discovery check is running")?;
    let path = dir.join("discovery.json");
    let mut cache = read(&path)?;
    let now = net::unix_seconds();
    let mut due = plan
        .iter()
        .filter(|(key, job)| {
            cache
                .get(*key)
                .is_none_or(|o| o.retry <= now && now.saturating_sub(o.checked) >= job.period)
        })
        .collect::<Vec<_>>();
    due.sort_by_key(|(key, _)| cache.get(*key).map_or(0, |o| o.checked));
    let mut complete = plan
        .keys()
        .all(|key| cache.get(key).is_none_or(|o| o.retry <= now));
    let mut changed = false;
    for (key, job) in due {
        let entry = cache.entry(key.clone()).or_default();
        match job.check(root, entry) {
            Ok(mut next) => {
                next.checked = net::unix_seconds();
                *entry = next;
            }
            Err(e) => {
                complete = false;
                eprintln!("{}: {e:#}", show::plain(&job.owner));
                if limits::exhausted() {
                    break;
                }
                entry.retry = e
                    .downcast_ref::<net::RateLimited>()
                    .map_or(now + 6 * 3600, |e| e.retry_at);
            }
        }
        changed = true;
    }
    if changed {
        store::write(&path, &serde_json::to_vec(&cache)?)?;
    }
    Ok(complete)
}

#[derive(Default, serde::Serialize)]
pub struct Report {
    pub papers: BTreeMap<String, Vec<String>>,
    pub repositories: BTreeMap<String, Vec<String>>,
}
impl Report {
    pub fn paper(&self, id: &str) -> &[String] {
        self.papers.get(id).map_or(&[], Vec::as_slice)
    }
    pub fn print(&self) {
        if self.papers.is_empty() && self.repositories.is_empty() {
            println!("No cached notices. Run pegma outdated --refresh to check due sources.");
        }
        for (id, items) in self.papers.iter().chain(&self.repositories) {
            for item in items {
                println!("{}: {}", show::plain(id), show::plain(item));
            }
        }
    }
}

fn report(root: &Path, c: &Value, ids: &[String], plan: &BTreeMap<String, Job>) -> Result<Report> {
    let cache = read(&git::private_dir(root)?.join("discovery.json"))?;
    let papers = update::Cache::read(root)?;
    let counts = metrics::lookup(root, c, ids, metrics::Mode::Offline);
    let mut report = Report::default();
    for id in ids {
        let paper = &c["papers"][id];
        let mut notes = papers.notices(id, paper)?;
        if !list::has_published(paper)?
            && let Some(key) = scholar::identity(paper)
            && let Some(publi) = counts.publication(&key)
            && let Some(candidate) = publi
                .doi
                .as_deref()
                .map(crate::doi::url)
                .or_else(|| crate::venues::label(publi))
            && !notes.iter().any(|s| s.ends_with(&candidate))
        {
            notes.push(format!(
                "Possible published version (Semantic Scholar): {candidate}"
            ));
        }
        if !notes.is_empty() {
            report.papers.insert(id.clone(), notes);
        }
    }
    for (key, job) in plan {
        let Some(check) = cache.get(key).filter(|o| !o.messages.is_empty()) else {
            continue;
        };
        let target = if let Source::Code { path, .. } = &job.source {
            if submodule::pinned(root, path)? != check.target {
                continue;
            }
            &mut report.repositories
        } else {
            &mut report.papers
        };
        target
            .entry(job.owner.clone())
            .or_default()
            .extend(check.messages.iter().cloned());
    }
    for items in report
        .papers
        .values_mut()
        .chain(report.repositories.values_mut())
    {
        for item in items.iter_mut() {
            *item = show::plain(item);
        }
        items.sort();
        items.dedup();
    }
    Ok(report)
}

/// Reading stays available if a private cache is broken or there is no Git checkout.
pub fn cached(root: &Path, c: &Value, ids: &[String]) -> Report {
    let read = || -> Result<Report> {
        let repos = repositories(c, ids, false)?;
        let mut result = report(root, c, ids, &jobs(c, ids, &repos)?)?;
        for id in ids {
            for repo in repositories(c, std::slice::from_ref(id), false)? {
                if let Some(items) = result.repositories.get(&repo) {
                    result
                        .papers
                        .entry(id.clone())
                        .or_default()
                        .extend(items.iter().map(|s| format!("{repo}: {s}")));
                }
            }
        }
        Ok(result)
    };
    read().unwrap_or_default()
}

pub fn outdated(root: &Path, c: &Value, args: Outdated) -> Result<()> {
    let all = args.ids.is_empty();
    let ids = select(map(&c["papers"])?, args.ids)?;
    let repos = repositories(c, &ids, all)?;
    let plan = jobs(c, &ids, &repos)?;
    let complete = if args.refresh {
        limits::bounded(|| {
            let papers = update::probe(root, c, &ids)?;
            let counts = metrics::lookup(root, c, &ids, metrics::Mode::Auto).finish(true);
            if let Err(e) = &counts {
                eprintln!("{e:#}");
            }
            Ok(check_jobs(root, &plan)? && papers && counts.is_ok())
        })?
    } else {
        true
    };
    let result = report(root, c, &ids, &plan)?;
    if args.notify {
        let path = git::private_dir(root)?.join("notified.json");
        let content = serde_json::to_vec(&result)?;
        if store::read_optional(&path)?.as_deref() != Some(&content) {
            if !result.papers.is_empty() || !result.repositories.is_empty() {
                let message = format!(
                    "{} papers and {} repositories have notices. Run pegma outdated --in-store.",
                    result.papers.len(),
                    result.repositories.len()
                );
                let status = std::process::Command::new("notify-send")
                    .args(["Pegma updates", &message])
                    .status()
                    .context("Cannot run notify-send")?;
                ensure!(status.success(), "notify-send failed");
            }
            store::write(&path, &content)?;
        }
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        result.print();
    }
    ensure!(
        complete,
        "Some checks were deferred or failed. Cached notices are still available"
    );
    Ok(())
}

#[derive(clap::Args)]
pub struct Update {
    /// Check and install arXiv and OpenReview revisions.
    #[arg(long)]
    papers: bool,
    /// Follow configured upstream branches or stable tags for linked repositories.
    #[arg(long)]
    code: bool,
    /// Refresh missing or stale Semantic Scholar observations.
    #[arg(long)]
    metrics: bool,
    /// Discover publication metadata, DOI notices and opted-in website changes for review.
    #[arg(long)]
    metadata: bool,
    /// Preview file changes. Checks may refresh private observations.
    #[arg(long)]
    pub dry_run: bool,
    /// Apply only paper updates signalled by a prior check.
    #[arg(long,requires="papers",conflicts_with_all=["metadata","metrics","code"])]
    available: bool,
    /// Paper IDs. Omit for this shelf or store.
    #[arg(add=ArgValueCandidates::new(crate::complete::papers))]
    ids: Vec<String>,
}
impl Update {
    fn all(&self) -> bool {
        !self.papers && !self.code && !self.metrics && !self.metadata
    }
    pub fn modifies(&self) -> bool {
        self.all() || self.papers || self.code
    }
}

pub fn run(
    root: &Path,
    c: &mut Value,
    shelf: Option<&crate::shelf::Shelf>,
    args: Update,
) -> Result<bool> {
    let all = args.all();
    let view = if let Some(shelf) = shelf {
        Some(shelf.selected_view(c)?)
    } else {
        None
    };
    let scope = view.as_ref().unwrap_or(c);
    let mut ids = select(map(&scope["papers"])?, args.ids.clone())?;
    let repos = repositories(scope, &ids, args.ids.is_empty())?;
    if args.available {
        let known = update::Cache::read(root)?;
        let mut pending = Vec::new();
        for id in ids {
            if known.pending(&id, &c["papers"][&id])? {
                pending.push(id);
            }
        }
        ids = pending;
    }
    let mut complete = true;
    if all || args.metadata || args.metrics {
        complete = limits::bounded(|| {
            let ready = if args.metadata && !args.papers {
                update::probe(root, c, &ids)?
            } else {
                true
            };
            let fetched = metrics::lookup(root, c, &ids, metrics::Mode::Auto).finish(true);
            if let Err(e) = &fetched {
                eprintln!("{e:#}");
            }
            let checked = if all || args.metadata {
                check_jobs(root, &jobs(c, &ids, &[])?)?
            } else {
                true
            };
            Ok(ready && checked && fetched.is_ok())
        })?;
        if args.metrics {
            println!("Checked citation counts for {} selected papers.", ids.len());
        }
    }
    if (all || args.code) && !repos.is_empty() {
        code::update_code(root, c, args.dry_run, repos)?;
    }
    if (all || args.papers) && !ids.is_empty() {
        let mut install = || update::run(root, c, args.dry_run, ids.clone());
        let installed = if args.available {
            limits::bounded(install)?
        } else {
            install()?
        };
        complete = installed && complete;
    }
    if args.metadata || all {
        report(root, c, &ids, &jobs(c, &ids, &[])?)?.print();
    }
    Ok(complete)
}
