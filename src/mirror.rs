//! A shelf's code is a read-only copy of the store's checkouts: files are reflinked
//! from the store, refreshed when the store moves to a new commit, and never written
//! back. The store's Git blob IDs tell what changed there; sizes and modification
//! times tell what changed in the shelf, so a sync does not reread unchanged code.
use crate::{
    run,
    shelf::{copy, protect, remove_file},
    submodule,
};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::UNIX_EPOCH,
};

/// A shelf file as last copied: the store's blob and the copy's size and mtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub blob: String,
    pub size: u64,
    pub mtime: u64,
}
impl Entry {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"blob": self.blob, "size": self.size, "mtime": self.mtime})
    }
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(Self {
            blob: v["blob"].as_str()?.to_owned(),
            size: v["size"].as_u64()?,
            mtime: v["mtime"].as_u64()?,
        })
    }
}
fn stamp(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), mtime.as_nanos() as u64))
}
fn unchanged(entry: &Entry, path: &Path) -> bool {
    stamp(path) == Some((entry.size, entry.mtime))
}
/// Whether two paths hold the same file contents (or symlink targets).
fn same(a: &Path, b: &Path) -> bool {
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(x), Ok(y)) if x.is_symlink() && y.is_symlink() => {
            fs::read_link(a).ok() == fs::read_link(b).ok()
        }
        (Ok(x), Ok(y)) if x.is_file() && y.is_file() && x.len() == y.len() => {
            fs::read(a).ok() == fs::read(b).ok()
        }
        _ => false,
    }
}

/// Files the store tracks under each repository path: path → (mode, blob).
fn tracked(store: &Path, repos: &[String]) -> Result<BTreeMap<String, (String, String)>> {
    let mut out = BTreeMap::new();
    for repo in repos {
        submodule::ensure_checked_out(store, repo)?;
        let listing = run(&store.join(repo), &["git", "ls-files", "-s", "-z"])?;
        for entry in listing.split('\0').filter(|e| !e.is_empty()) {
            let (meta, path) = entry.split_once('\t').context("Bad git ls-files output")?;
            let mut fields = meta.split_whitespace();
            let mode = fields.next().unwrap_or_default().to_owned();
            let blob = fields.next().unwrap_or_default().to_owned();
            // Nested submodules have no files to read.
            if mode != "160000" {
                out.insert(format!("{repo}/{path}"), (mode, blob));
            }
        }
    }
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Copy the store's file (new, or changed in the store).
    Copy(String),
    /// The shelf's copy was edited; the store's file replaces it.
    Replace(String),
    /// The file left the store or the shelf; delete the copy.
    Remove(String),
    /// Record an identical file already in place, as after a migration.
    Adopt(String),
}
pub(crate) struct Plan {
    steps: Vec<Step>,
    tracked: BTreeMap<String, (String, String)>,
    kept: BTreeMap<String, Entry>,
}
impl Plan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}
/// Compare the store's checkouts of `repos` with the shelf's copies.
pub(crate) fn plan(
    store: &Path,
    shelf: &Path,
    repos: &[String],
    state: &BTreeMap<String, Entry>,
) -> Result<Plan> {
    let tracked = tracked(store, repos)?;
    let mut paths: BTreeSet<&String> = tracked.keys().collect();
    paths.extend(state.keys());
    let (mut steps, mut kept) = (Vec::new(), BTreeMap::new());
    for path in paths {
        let copy = shelf.join(path);
        let entry = state.get(path);
        let step = match (tracked.get(path), entry) {
            (Some((_, blob)), Some(e)) if unchanged(e, &copy) => {
                if &e.blob == blob {
                    kept.insert(path.clone(), e.clone());
                    continue;
                }
                Step::Copy(path.clone())
            }
            (Some(_), Some(_)) if stamp(&copy).is_some() => Step::Replace(path.clone()),
            (Some(_), _) if same(&store.join(path), &copy) => Step::Adopt(path.clone()),
            (Some(_), _) => Step::Copy(path.clone()),
            (None, _) if stamp(&copy).is_none() => continue,
            (None, _) => Step::Remove(path.clone()),
        };
        steps.push(step);
    }
    Ok(Plan {
        steps,
        tracked,
        kept,
    })
}
impl Plan {
    /// One line per repository with changes, and each edited copy that is replaced.
    pub fn report(&self, repos: &[String], preview: bool) {
        let tag = if preview { " (preview)" } else { "" };
        for repo in repos {
            let mine = |s: &&Step| match s {
                Step::Copy(p) | Step::Replace(p) | Step::Remove(p) | Step::Adopt(p) => {
                    p.starts_with(&format!("{repo}/"))
                }
            };
            let count =
                |f: fn(&Step) -> bool| self.steps.iter().filter(mine).filter(|s| f(s)).count();
            let copied = count(|s| matches!(s, Step::Copy(_) | Step::Replace(_)));
            let removed = count(|s| matches!(s, Step::Remove(_)));
            if copied + removed > 0 {
                println!("Code {repo}: {copied} files copied, {removed} removed{tag}");
            }
        }
        for step in &self.steps {
            if let Step::Replace(p) = step {
                println!("Warning: {p} was edited here; replaced by the store's copy{tag}");
            }
        }
    }
    /// Carry out the plan; returns the new state of the shelf's code copies.
    pub fn apply(self, store: &Path, shelf: &Path) -> Result<BTreeMap<String, Entry>> {
        // Restore read-only permissions without invalidating the cached modification time.
        for path in self.kept.keys() {
            protect(&shelf.join(path))?;
        }
        let mut state = self.kept;
        for step in self.steps {
            match step {
                Step::Copy(path) | Step::Replace(path) => {
                    let (mode, blob) = &self.tracked[&path];
                    let (from, to) = (store.join(&path), shelf.join(&path));
                    if mode == "120000" {
                        if fs::symlink_metadata(&to).is_ok() {
                            fs::remove_file(&to)?;
                        }
                        fs::create_dir_all(to.parent().context("No parent")?)?;
                        std::os::unix::fs::symlink(fs::read_link(&from)?, &to)?;
                    } else {
                        copy(&from, &to)?;
                        let bits = if mode == "100755" { 0o555 } else { 0o444 };
                        fs::set_permissions(&to, fs::Permissions::from_mode(bits))?;
                    }
                    state.insert(path, record(blob, &to)?);
                }
                Step::Adopt(path) => {
                    let blob = &self.tracked[&path].1;
                    protect(&shelf.join(&path))?;
                    state.insert(path.clone(), record(blob, &shelf.join(&path))?);
                }
                Step::Remove(path) => remove_file(shelf, &path)?,
            }
        }
        Ok(state)
    }
}
fn record(blob: &str, path: &Path) -> Result<Entry> {
    let (size, mtime) = stamp(path).context("Copied file is missing")?;
    Ok(Entry {
        blob: blob.to_owned(),
        size,
        mtime,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::submodule::tests::{commit, init};
    #[test]
    fn copies_follow_the_store_and_edits_are_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (upstream, store, shelf) = (
            dir.path().join("up"),
            dir.path().join("store"),
            dir.path().join("shelf"),
        );
        init(&upstream);
        fs::create_dir_all(upstream.join("bin")).unwrap();
        fs::write(upstream.join("bin/run"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(upstream.join("bin/run"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("bin/run", upstream.join("link")).unwrap();
        commit(&upstream, "a");
        commit(&upstream, "gone");
        let url = upstream.to_str().unwrap();
        init(&store);
        commit(&store, "store");
        submodule::adopt(&store, "R", "code/R", url, url, None).unwrap();
        fs::create_dir_all(&shelf).unwrap();
        let repos = vec!["code/R".to_owned()];
        let first = plan(&store, &shelf, &repos, &BTreeMap::new()).unwrap();
        assert_eq!(first.steps.len(), 4);
        let state = first.apply(&store, &shelf).unwrap();
        assert_eq!(fs::read_to_string(shelf.join("code/R/a")).unwrap(), "a");
        assert!(
            fs::symlink_metadata(shelf.join("code/R/link"))
                .unwrap()
                .is_symlink()
        );
        let mode = fs::metadata(shelf.join("code/R/bin/run"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o555);
        let mode = fs::metadata(shelf.join("code/R/a"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o444);
        assert!(plan_steps(&store, &shelf, &repos, &state).is_empty());

        // The store moves on: new and removed files follow; an edited copy is replaced.
        fs::write(upstream.join("new"), "new").unwrap();
        fs::remove_file(upstream.join("gone")).unwrap();
        commit(&upstream, "a");
        submodule::update(&store, "code/R", url, "refs/heads/main").unwrap();
        assert!(fs::write(shelf.join("code/R/bin/run"), "edited").is_err());
        fs::set_permissions(
            shelf.join("code/R/bin/run"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::write(shelf.join("code/R/bin/run"), "edited").unwrap();
        let steps = plan_steps(&store, &shelf, &repos, &state);
        assert!(steps.contains(&Step::Copy("code/R/new".into())));
        assert!(steps.contains(&Step::Remove("code/R/gone".into())));
        assert!(steps.contains(&Step::Replace("code/R/bin/run".into())));
        let state = plan(&store, &shelf, &repos, &state)
            .unwrap()
            .apply(&store, &shelf)
            .unwrap();
        assert!(!shelf.join("code/R/gone").exists());
        assert_eq!(
            fs::read_to_string(shelf.join("code/R/bin/run")).unwrap(),
            "#!/bin/sh\n"
        );
        // Identical files found in place are adopted without copying.
        let steps = plan_steps(&store, &shelf, &repos, &BTreeMap::new());
        assert!(
            steps.iter().all(|s| matches!(s, Step::Adopt(_))),
            "{steps:?}"
        );
        // Excluding the repository removes its copies.
        let steps = plan_steps(&store, &shelf, &[], &state);
        assert!(steps.iter().all(|s| matches!(s, Step::Remove(_))));
    }
    fn plan_steps(
        store: &Path,
        shelf: &Path,
        repos: &[String],
        state: &BTreeMap<String, Entry>,
    ) -> Vec<Step> {
        plan(store, shelf, repos, state).unwrap().steps
    }
}
