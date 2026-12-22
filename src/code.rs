//! Move code submodules to their upstream default branches.
use crate::{clean, map, run, select, submodule, text};
use anyhow::{Context, Result, bail};
use serde_yaml::Value;
use std::path::Path;

pub(crate) fn branch(output: &str) -> Result<String> {
    for line in output.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() == 3
            && fields[0] == "ref:"
            && fields[2] == "HEAD"
            && fields[1].starts_with("refs/heads/")
        {
            return Ok(fields[1].to_owned());
        }
    }
    bail!("Remote does not advertise a default branch")
}
/// The upstream default branch and its commit, from one `git ls-remote --symref`.
pub(crate) fn remote_head(root: &Path, url: &str) -> Result<(String, String)> {
    let output = run(
        root,
        &[
            "git",
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=30",
            "ls-remote",
            "--symref",
            url,
            "HEAD",
        ],
    )?;
    let branch = branch(&output)?;
    run(root, &["git", "check-ref-format", &branch])?;
    let commit = output
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .find(|(sha, name)| *name == "HEAD" && sha.len() >= 40)
        .map(|(sha, _)| sha.to_owned())
        .context("Remote does not advertise its HEAD commit")?;
    Ok((branch, commit))
}
pub(crate) fn update_code(root: &Path, c: &Value, dry: bool, ids: Vec<String>) -> Result<()> {
    let ids = select(map(&c["repositories"])?, ids)?;
    if !dry {
        clean(root)?;
    }
    let mut moved = Vec::new();
    for id in ids {
        let r = &c["repositories"][&id];
        let url = text(&r["url"])?;
        let path = text(&r["path"])?.trim_end_matches('/');
        let pinned = submodule::pinned(root, path)?.with_context(|| {
            format!("{path} is not a Git submodule, as the store's code must be")
        })?;
        let (b, head) = remote_head(root, url)?;
        if pinned == head {
            println!("{id}: up to date");
            continue;
        }
        println!("{id}: {} → {} ({b})", &pinned[..7], &head[..7]);
        if !dry {
            submodule::update(root, path, url, &b)?;
            run(root, &["git", "add", "--", path])?;
            moved.push(id);
        }
    }
    if !moved.is_empty() {
        crate::git::commit(root, &format!("Update code: {}", moved.join(", ")), &[])?;
        println!("Committed the new code commits (not pushed).");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_branches_and_missing_head() {
        for name in ["main", "master", "release/stable"] {
            assert_eq!(
                branch(&format!("ref: refs/heads/{name}\tHEAD\nabc\tHEAD")).unwrap(),
                format!("refs/heads/{name}")
            );
        }
        assert!(branch("abc\tHEAD").is_err());
    }
}
