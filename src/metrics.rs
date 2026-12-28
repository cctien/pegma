//! Semantic Scholar citation counts, shared by a store and its shelves outside Git history.
use crate::{bib, git, locate, map, net, scholar, select, show, store};
use anyhow::{Context, Result, ensure};
use clap_complete::ArgValueCandidates;
use serde::{Deserialize, Serialize};
use serde_yaml::Value;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const WEEK: u64 = 7 * 24 * 60 * 60;
const PROVIDER: &str = "Semantic Scholar";

#[derive(clap::Args)]
pub struct Args {
    /// IDs, method names or unique title fragments. Omit for all papers in this view.
    #[arg(value_name = "TERM", add = ArgValueCandidates::new(crate::complete::papers))]
    terms: Vec<String>,
    /// Read cached counts without contacting Semantic Scholar.
    #[arg(long)]
    offline: bool,
    /// Check even recently retrieved counts.
    #[arg(long, conflicts_with = "offline")]
    refresh: bool,
    /// Show the most cited papers first, with unknown counts last.
    #[arg(long, value_name = "ORDER")]
    sort: Option<Order>,
    /// Print a JSON array with counts, provider and observation dates.
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum Order {
    Citations,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Offline,
    Auto,
    Refresh,
}

#[derive(Serialize, Deserialize)]
struct Observation {
    checked_at: u64,
    citation_count: Option<u64>,
    #[serde(default)]
    publication: Option<crate::venues::Scholar>,
}

impl Observation {
    fn fresh(&self, now: u64) -> bool {
        now.checked_sub(self.checked_at)
            .is_some_and(|age| age < WEEK)
    }
}

type Cache = BTreeMap<String, Observation>;

#[derive(Serialize)]
pub struct Metrics {
    pub provider: &'static str,
    pub citation_count: Option<u64>,
    pub retrieved: String,
    pub stale: bool,
}

impl Metrics {
    pub fn label(&self) -> String {
        let count = self
            .citation_count
            .map_or_else(|| "unknown".into(), |n| n.to_string());
        let stale = if self.stale { ", stale" } else { "" };
        format!("{count} ({} · {}{stale})", self.provider, self.retrieved)
    }
}

/// Keep previously read counts available even when an explicit update fails.
#[derive(Default)]
pub struct Counts {
    cache: Cache,
    error: Option<anyhow::Error>,
}

impl Counts {
    pub fn get(&self, paper: &Value) -> Option<Metrics> {
        let obs = self.cache.get(&scholar::identity(paper)?)?;
        Some(Metrics {
            provider: PROVIDER,
            citation_count: obs.citation_count,
            retrieved: net::civil_date((obs.checked_at / 86400) as i64),
            stale: !obs.fresh(net::unix_seconds()),
        })
    }

    pub fn publication(&self, key: &str) -> Option<&crate::venues::Scholar> {
        self.cache.get(key)?.publication.as_ref()
    }
    pub fn recent_publication(&self, key: &str) -> Option<&crate::venues::Scholar> {
        self.cache
            .get(key)
            .filter(|o| o.fresh(net::unix_seconds()))?
            .publication
            .as_ref()
    }
    pub fn sort(&self, c: &Value, ids: &mut [String]) {
        ids.sort_by_cached_key(|id| {
            Reverse(
                scholar::identity(&c["papers"][id])
                    .and_then(|key| self.cache.get(&key)?.citation_count),
            )
        });
    }

    pub fn finish(self, required: bool) -> Result<()> {
        if let Some(error) = self.error {
            if required {
                return Err(error);
            }
            eprintln!("Warning: {error:#}");
        }
        Ok(())
    }
}

fn read(path: &Path) -> Result<Cache> {
    Ok(store::read_optional(path)?
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()
        .with_context(|| format!("Invalid citation count cache at {}", path.display()))?
        .unwrap_or_default())
}

pub fn lookup(root: &Path, c: &Value, ids: &[String], mode: Mode) -> Counts {
    let mut cache = Cache::new();
    let result = load(root, c, ids, mode, &mut cache);
    Counts {
        cache,
        error: result.err(),
    }
}

fn load(root: &Path, c: &Value, ids: &[String], mode: Mode, cache: &mut Cache) -> Result<()> {
    let keys: BTreeSet<_> = ids
        .iter()
        .filter_map(|id| scholar::identity(&c["papers"][id]))
        .collect();
    if keys.is_empty() {
        return Ok(());
    }
    let directory = git::private_dir(root)?;
    let path = directory.join("semantic-scholar.json");
    *cache = read(&path)?;
    let now = net::unix_seconds();
    let needed = |key: &String, cache: &Cache| {
        mode == Mode::Refresh || !cache.get(key).is_some_and(|o| o.fresh(now))
    };
    if mode == Mode::Offline || !keys.iter().any(|k| needed(k, cache)) {
        return Ok(());
    }
    fs::create_dir_all(&directory)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("semantic-scholar.lock"))?;
    lock.try_lock()
        .context("Another citation count lookup is in progress")?;
    // Another writer may have refreshed this or a different selection since the first read.
    *cache = read(&path)?;
    let pending: Vec<_> = keys.into_iter().filter(|k| needed(k, cache)).collect();
    let mut unmatched = Vec::new();
    for chunk in pending.chunks(scholar::CHUNK) {
        let records = scholar::batch(
            root,
            chunk,
            "citationCount,venue,year,externalIds,publicationVenue",
        )
        .context(
            "Could not update Semantic Scholar counts. Showing cached values where available",
        )?;
        let mut publications = crate::venues::scholar(records.clone(), chunk)?;
        let checked_at = net::unix_seconds();
        // Validate the entire batch before replacing any observations.
        let mut batch = Vec::new();
        for (key, record) in chunk.iter().zip(records) {
            let citation_count = if record.is_null() {
                None
            } else {
                Some(record["citationCount"].as_u64().with_context(|| {
                    format!("Invalid Semantic Scholar citation count for {key}")
                })?)
            };
            if citation_count.is_none()
                && cache.get(key).is_some_and(|o| o.citation_count.is_some())
            {
                unmatched.push(key.as_str());
                continue;
            }
            batch.push((
                key.clone(),
                Observation {
                    checked_at,
                    citation_count,
                    publication: publications.remove(key),
                },
            ));
        }
        if batch.is_empty() {
            continue;
        }
        cache.extend(batch);
        store::write(&path, &serde_json::to_vec(cache)?).context("Cannot save citation counts")?;
    }
    ensure!(
        unmatched.is_empty(),
        "Semantic Scholar no longer matched {}. Keeping previous counts",
        unmatched.join(", ")
    );
    Ok(())
}

#[derive(Serialize)]
struct Row {
    id: String,
    year: Option<u16>,
    venue: Option<String>,
    metrics: Option<Metrics>,
}

pub fn run(root: &Path, store: &Path, c: &Value, args: Args) -> Result<()> {
    let mut ids = Vec::new();
    for term in args.terms {
        let (status, id) = locate::resolve_id(c, Some(&term))?;
        let Some(id) = id else {
            std::process::exit(status)
        };
        ids.push(id);
    }
    let mut ids = select(map(&c["papers"])?, ids)?;
    let mode = if args.offline {
        Mode::Offline
    } else if args.refresh {
        Mode::Refresh
    } else {
        Mode::Auto
    };
    let counts = lookup(store, c, &ids, mode);
    if let Some(Order::Citations) = args.sort {
        counts.sort(c, &mut ids);
    }
    let rows: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let paper = &c["papers"][&id];
            Row {
                id,
                year: bib::Metadata::read(root, paper).year,
                venue: paper["venue"].as_str().map(str::to_owned),
                metrics: counts.get(paper),
            }
        })
        .collect();
    if args.json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        let width = rows
            .iter()
            .map(|r| r.id.chars().count())
            .max()
            .unwrap_or(0)
            .max(5);
        println!(
            "{PROVIDER}\n{:<width$}  Year    Cited by  Retrieved   Venue",
            "Paper"
        );
        for row in &rows {
            let year = row.year.map_or_else(|| "—".into(), |y| y.to_string());
            let m = row.metrics.as_ref();
            let citations = m
                .and_then(|m| m.citation_count)
                .map_or_else(|| "—".into(), |n| n.to_string());
            let date = m.map_or("—", |m| m.retrieved.as_str());
            let stale = if m.is_some_and(|m| m.stale) { "*" } else { " " };
            println!(
                "{:<width$}  {year:<4}  {citations:>10}  {date:<10}{stale} {}",
                show::plain(&row.id),
                show::plain(row.venue.as_deref().unwrap_or("—"))
            );
        }
        if rows
            .iter()
            .any(|r| r.metrics.as_ref().is_some_and(|m| m.stale))
        {
            println!("* stale observation");
        }
    }
    counts.finish(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn freshness_expires_after_seven_days_and_rejects_clock_skew() {
        let observation = Observation {
            checked_at: 1,
            citation_count: Some(0),
            publication: None,
        };
        assert!(!observation.fresh(0));
        assert!(observation.fresh(WEEK));
        assert!(!observation.fresh(WEEK + 1));
    }
}
