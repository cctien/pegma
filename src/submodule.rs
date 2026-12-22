//! The store's code repositories as Git submodules: clones adopted in place, pinned by
//! gitlinks. Shelves copy the store's checkouts instead (see `mirror`).
use crate::run;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Store clones are local paths; submodule commands refuse the file transport by default.
const GIT: [&str; 3] = ["git", "-c", "protocol.file.allow=always"];
const SLOW: [&str; 4] = ["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=30"];

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    run(dir, &[&GIT[..], &SLOW[..], args].concat())
}
/// The commit pinned by the gitlink at `path`, or None if `path` is not a submodule.
pub(crate) fn pinned(root: &Path, path: &str) -> Result<Option<String>> {
    let path = path.trim_end_matches('/');
    let out = run(root, &["git", "ls-files", "-s", "--", path])?;
    Ok(out.lines().find_map(|line| {
        let (meta, file) = line.split_once('\t')?;
        let mut fields = meta.split_whitespace();
        (fields.next()? == "160000" && file == path)
            .then(|| fields.next().map(str::to_owned))
            .flatten()
    }))
}
/// Whether the submodule at `path` has a working tree.
pub(crate) fn checked_out(root: &Path, path: &str) -> bool {
    root.join(path).join(".git").exists()
}
/// A submodule's Git directory, which outlives `git submodule deinit` and `git rm`.
pub(crate) fn module_dir(root: &Path, name: &str) -> Result<PathBuf> {
    let path = run(
        root,
        &[
            "git",
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            &format!("modules/{name}"),
        ],
    )?;
    Ok(PathBuf::from(path.trim()))
}
/// Clone `source` into `path`, check out `commit` (default: the source's HEAD), and
/// stage it as submodule `name` with upstream `url`.
pub(crate) fn adopt(
    root: &Path,
    name: &str,
    path: &str,
    url: &str,
    source: &str,
    commit: Option<&str>,
) -> Result<()> {
    let module = module_dir(root, name)?;
    // A module left behind by `git rm` would be reused with stale configuration.
    if module.exists() {
        fs::remove_dir_all(&module)?;
    }
    let target = root.join(path);
    let target_str = target.to_str().context("Non-UTF8 code path")?;
    git(
        root,
        &["clone", "-q", "--no-checkout", "--", source, target_str],
    )?;
    run(
        &target,
        &[
            "git",
            "checkout",
            "-q",
            "--detach",
            commit.unwrap_or("HEAD"),
        ],
    )?;
    run(&target, &["git", "remote", "set-url", "origin", url])?;
    git(
        root,
        &["submodule", "add", "-q", "--name", name, "--", url, path],
    )?;
    run(root, &["git", "submodule", "absorbgitdirs", "--", path])?;
    Ok(())
}
/// Check out a registered submodule that has no working tree.
pub(crate) fn ensure_checked_out(root: &Path, path: &str) -> Result<()> {
    if !checked_out(root, path) {
        ensure!(
            pinned(root, path)?.is_some(),
            "{path} in {} is not a submodule",
            root.display()
        );
        println!("Checking out {path}");
        crate::git::stream(
            root,
            &[
                &GIT[1..],
                &SLOW[..],
                &["submodule", "update", "--init", "--", path],
            ]
            .concat(),
        )
        .with_context(|| format!("Cannot check out {path} in {}", root.display()))?;
    }
    Ok(())
}
/// Check out the revisions pinned by a store's updated branch.
pub(crate) fn update_pins(root: &Path, initialise_all: bool) -> Result<()> {
    let mut args = SLOW.to_vec();
    args.extend(["submodule", "update", "--checkout", "--recursive"]);
    if initialise_all {
        args.push("--init");
    }
    crate::git::stream(root, &args).with_context(|| format!("Cannot update pinned code in {}; run git submodule update --init --recursive after resolving the error", root.display()))?;
    Ok(())
}
/// Move a checked-out submodule to the tip of `branch` on `url`; returns the new commit.
pub(crate) fn update(root: &Path, path: &str, url: &str, branch: &str) -> Result<String> {
    if !checked_out(root, path) {
        git(root, &["submodule", "update", "-q", "--init", "--", path])?;
    }
    let dir = root.join(path);
    git(&dir, &["fetch", "-q", "--no-tags", "--", url, branch])?;
    run(&dir, &["git", "checkout", "-q", "--detach", "FETCH_HEAD"])?;
    Ok(run(&dir, &["git", "rev-parse", "HEAD"])?.trim().to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn init(path: &Path) {
        fs::create_dir_all(path).unwrap();
        run(path, &["git", "init", "-q", "-b", "main"]).unwrap();
        run(path, &["git", "config", "user.name", "Pegma Test"]).unwrap();
        run(
            path,
            &["git", "config", "user.email", "test@example.invalid"],
        )
        .unwrap();
        run(path, &["git", "config", "commit.gpgsign", "false"]).unwrap();
    }
    pub(crate) fn commit(path: &Path, file: &str) -> String {
        if !path.join(file).exists() {
            fs::write(path.join(file), file).unwrap();
        }
        run(path, &["git", "add", "-A"]).unwrap();
        run(path, &["git", "commit", "-qm", file]).unwrap();
        run(path, &["git", "rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned()
    }
    #[test]
    fn adopt_update_and_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let (upstream, store) = (dir.path().join("up"), dir.path().join("store"));
        init(&upstream);
        let first = commit(&upstream, "a");
        let second = commit(&upstream, "b");
        let url = upstream.to_str().unwrap();
        init(&store);
        commit(&store, "store");
        adopt(&store, "R", "code/R", url, url, Some(&first)).unwrap();
        assert_eq!(pinned(&store, "code/R").unwrap(), Some(first.clone()));
        assert!(!store.join("code/R/b").exists());
        run(&store, &["git", "commit", "-qm", "code"]).unwrap();
        assert_eq!(
            update(&store, "code/R", url, "refs/heads/main").unwrap(),
            second
        );
        assert!(store.join("code/R/b").is_file());
        run(&store, &["git", "commit", "-qam", "update"]).unwrap();
        // A fresh clone checks the pinned commit out on demand.
        let clone = dir.path().join("clone");
        run(
            dir.path(),
            &["git", "clone", "-q", store.to_str().unwrap(), "clone"],
        )
        .unwrap();
        assert!(!checked_out(&clone, "code/R"));
        ensure_checked_out(&clone, "code/R").unwrap();
        assert!(clone.join("code/R/b").is_file());
    }
}
