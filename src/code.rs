//! Resolve and install upstream branch tips or stable version tags for code submodules.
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
pub(crate) fn tracking(id: &str) -> Result<crate::policy::Tracking> {
    Ok(crate::policy::get()?
        .updates
        .repositories
        .get(id)
        .copied()
        .unwrap_or_default())
}

fn stable_tag(output: &str) -> Result<(String, String)> {
    let mut tags = std::collections::BTreeMap::new();
    for line in output.lines() {
        let Some((sha, reference)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = reference.strip_prefix("refs/tags/") else {
            continue;
        };
        let tag = name.trim_end_matches("^{}");
        let Ok(version) = semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)) else {
            continue;
        };
        if !version.pre.is_empty()
            || !matches!(sha.len(), 40 | 64)
            || !sha.bytes().all(|b| b.is_ascii_hexdigit())
        {
            continue;
        }
        // Prefer the peeled commit over an annotated tag object.
        let entry = tags.entry((version, tag)).or_insert(sha);
        if name != tag {
            *entry = sha;
        }
    }
    let ((_, tag), sha) = tags
        .last_key_value()
        .context("No stable semantic version tag")?;
    Ok((format!("refs/tags/{tag}"), sha.to_string()))
}

pub(crate) fn target(root: &Path, id: &str, url: &str) -> Result<(String, String)> {
    use crate::policy::Tracking;
    let _permit = crate::limits::Permit::acquire("git", 1000)?;
    match tracking(id)? {
        Tracking::Branch => remote_head(root, url),
        Tracking::Tags => stable_tag(&run(
            root,
            &[
                "git",
                "-c",
                "http.lowSpeedLimit=1",
                "-c",
                "http.lowSpeedTime=30",
                "ls-remote",
                "--tags",
                "--",
                url,
            ],
        )?),
        Tracking::Pinned => bail!("{id} is pinned"),
    }
}

pub(crate) fn update_code(root: &Path, c: &Value, dry: bool, ids: Vec<String>) -> Result<()> {
    let ids = select(map(&c["repositories"])?, ids)?;
    if !dry {
        clean(root)?;
    }
    let mut moves = Vec::new();
    for id in ids {
        if tracking(&id)? == crate::policy::Tracking::Pinned {
            println!("{id}: pinned");
            continue;
        }
        let r = &c["repositories"][&id];
        let url = text(&r["url"])?;
        let path = text(&r["path"])?.trim_end_matches('/');
        let pinned = submodule::pinned(root, path)?.with_context(|| {
            format!("{path} is not a Git submodule, as the store's code must be")
        })?;
        let (b, head) = target(root, &id, url)?;
        if pinned == head {
            println!("{id}: up to date");
            continue;
        }
        println!("{id}: {} → {} ({b})", &pinned[..7], &head[..7]);
        moves.push((id, path, url, b, pinned, head));
    }
    if dry || moves.is_empty() {
        return Ok(());
    }
    // Resolve every target before moving any checkout. If a fetch or commit
    // fails, restore only the submodules changed by this command.
    let mut moved = Vec::new();
    let result = (|| -> Result<()> {
        for (id, path, url, reference, pin, expected) in &moves {
            let actual = submodule::update(root, path, url, reference)?;
            moved.push((id.as_str(), *path, pin.as_str()));
            anyhow::ensure!(actual == *expected, "{id} moved during the update. Retry");
            run(root, &["git", "--literal-pathspecs", "add", "--", path])?;
        }
        let names = moved
            .iter()
            .map(|(name, _, _)| *name)
            .collect::<Vec<_>>()
            .join(", ");
        crate::git::commit(root, &format!("Update code: {names}"), &[])?;
        Ok(())
    })();
    if let Err(error) = result {
        for (_, path, pin) in moved.into_iter().rev() {
            run(
                &root.join(path),
                &["git", "checkout", "-q", "--detach", pin],
            )
            .with_context(|| format!("{error:#}. Could not restore {path} to {pin}"))?;
            run(root, &["git", "--literal-pathspecs", "add", "--", path])?;
        }
        return Err(error);
    }
    println!("Committed the new code commits (not pushed).");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags_prefer_the_highest_stable_peeled_commit() {
        let sha = "a".repeat(40);
        let data = format!(
            "{sha}\trefs/tags/v2.0.0-rc.1\n{sha}\trefs/tags/v1.9.0\n{sha}\trefs/tags/v1.10.0\n{}\trefs/tags/v1.10.0^{{}}",
            "b".repeat(40)
        );
        assert_eq!(
            stable_tag(&data).unwrap(),
            ("refs/tags/v1.10.0".into(), "b".repeat(40))
        );
        assert!(stable_tag("not a version").is_err());
    }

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
