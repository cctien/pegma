//! Coordinate network requests across processes, including scheduled checks.
use crate::{net, policy, store};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

thread_local! {
    static REMAINING: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Charge actual discovery requests, including fallback APIs and authentication.
pub fn bounded<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    let previous = REMAINING.replace(Some(policy::get()?.updates.per_run));
    let result = net::update_requests(run);
    REMAINING.set(previous);
    result
}

fn directory() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
        .context("Set XDG_CACHE_HOME to a writable cache directory")?;
    let path = base.join("pegma/requests");
    fs::create_dir_all(&path).with_context(|| format!("Cannot create {}", path.display()))?;
    Ok(path)
}
fn lock(path: &Path) -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock()?;
    Ok(file)
}
fn reserve(dir: &Path) -> Result<()> {
    let Some(left) = REMAINING.get() else {
        return Ok(());
    };
    ensure!(left > 0, "Discovery request budget exhausted for this run");
    let _guard = lock(&dir.join("daily.lock"))?;
    let path = dir.join("daily.json");
    let (day, used): (u64, u32) = store::read_optional(&path)?
        .map(|b| serde_json::from_slice(&b))
        .transpose()?
        .unwrap_or_default();
    let today = net::unix_seconds() / 86400;
    let used = if day == today { used } else { 0 };
    if used >= policy::get()?.updates.daily_requests {
        REMAINING.set(Some(0));
        anyhow::bail!("Daily discovery request budget exhausted");
    }
    store::write(&path, &serde_json::to_vec(&(today, used + 1))?)?;
    REMAINING.set(Some(left - 1));
    Ok(())
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    next: u64,
    retry_at: u64,
    failures: u32,
}

pub struct Permit {
    _lock: fs::File,
    path: PathBuf,
    state: State,
}
impl Permit {
    pub fn acquire(provider: &str, spacing: u64) -> Result<Self> {
        let dir = directory()?;
        let guard = lock(&dir.join(format!("{provider}.lock")))?;
        let path = dir.join(format!("{provider}.json"));
        let mut state: State = store::read_optional(&path)?
            .map(|b| serde_json::from_slice(&b))
            .transpose()?
            .unwrap_or_default();
        if state.retry_at > net::unix_seconds() {
            return Err(net::RateLimited {
                retry_at: state.retry_at,
            }
            .into());
        }
        reserve(&dir)?;
        let wait = state.next.saturating_sub(now_ms()).min(spacing);
        std::thread::sleep(Duration::from_millis(wait));
        state.next = now_ms() + spacing;
        store::write(&path, &serde_json::to_vec(&state)?)?;
        Ok(Self {
            _lock: guard,
            path,
            state,
        })
    }
    pub fn http(url: &str) -> Result<Option<Self>> {
        let parsed = url::Url::parse(url)?;
        let (name, interval) = match parsed.host_str().unwrap_or_default() {
            "arxiv.org" | "www.arxiv.org" | "export.arxiv.org" => ("arxiv", 3000),
            "api2.openreview.net" | "api.openreview.net" | "openreview.net" => ("openreview", 1000),
            "api.semanticscholar.org" => ("scholar", 1000),
            "api.crossref.org" => ("crossref", 1000),
            "api.datacite.org" => ("datacite", 1000),
            _ if REMAINING.get().is_some() => ("web", 1500),
            _ => return Ok(None),
        };
        Ok(Some(Self::acquire(name, interval)?))
    }
    pub fn finish(mut self, retry: Option<u64>, transient: bool) -> Result<()> {
        if transient || retry.is_some() {
            self.state.failures = self.state.failures.saturating_add(1);
            let delay = 60u64 << self.state.failures.min(8);
            self.state.retry_at = retry.unwrap_or_else(|| net::unix_seconds() + delay);
        } else {
            self.state.retry_at = 0;
            self.state.failures = 0;
        }
        store::write(&self.path, &serde_json::to_vec(&self.state)?)?;
        Ok(())
    }
}

pub fn exhausted() -> bool {
    REMAINING.get() == Some(0)
}
