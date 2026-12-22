//! Resolve a shelf from the user's ordered path templates when there is no enclosing collection.
use crate::store::{config_file, read_config};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(crate) enum Search {
    Unconfigured,
    Found(PathBuf),
    Missing(Vec<PathBuf>),
}

/// Expand the supported shell path syntax without evaluating a shell expression.
fn expand(template: &str, cwd: &Path) -> Result<PathBuf> {
    ensure!(!template.is_empty(), "expected a nonempty path template");
    let (mut path, mut remaining) = match template {
        "~" => (home()?, ""),
        _ => match template.strip_prefix("~/") {
            Some(rest) => {
                let mut path = home()?;
                path.push("/");
                (path, rest)
            }
            None => (OsString::new(), template),
        },
    };
    while let Some((literal, expression)) = remaining.split_once('$') {
        path.push(literal);
        if let Some(rest) = expression.strip_prefix("{PWD##*/}") {
            path.push(
                cwd.file_name()
                    .context("the working directory has no basename")?,
            );
            remaining = rest;
        } else if let Some(rest) = expression.strip_prefix("{PWD}").or_else(|| {
            expression.strip_prefix("PWD").filter(|rest| {
                !rest.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_')
            })
        }) {
            path.push(cwd.as_os_str());
            remaining = rest;
        } else {
            bail!(
                "unsupported path expansion near ${expression}; use ${{PWD}}, $PWD or ${{PWD##*/}}"
            );
        }
    }
    path.push(remaining);
    Ok(cwd.join(path))
}

fn home() -> Result<OsString> {
    std::env::var_os("HOME").context("HOME is not set for the ~ path prefix")
}

/// Return the first local shelf, preserving candidate order in a failed search.
pub(crate) fn find(cwd: &Path) -> Result<Search> {
    let Some(file) = config_file() else {
        return Ok(Search::Unconfigured);
    };
    let config = read_config(&file)?;
    let Some(paths) = config.get("shelf_paths") else {
        return Ok(Search::Unconfigured);
    };
    let paths = paths
        .as_array()
        .with_context(|| format!("{}: shelf_paths must be an array of paths", file.display()))?;
    let candidates = paths
        .iter()
        .map(|value| {
            let template = value.as_str().with_context(|| {
                format!("{}: shelf_paths entries must be strings", file.display())
            })?;
            expand(template, cwd)
                .with_context(|| format!("{}: shelf_paths entry {template:?}", file.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    if candidates.is_empty() {
        return Ok(Search::Unconfigured);
    }
    for candidate in &candidates {
        let root = match candidate.canonicalize() {
            Ok(root) => root,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("Cannot resolve shelf path {}", candidate.display()));
            }
        };
        if !root.is_dir() || !super::has_manifest(&root)? {
            continue;
        }
        ensure!(
            root.join("catalogue.yaml").is_file(),
            "Shelf at {} has {} but no catalogue.yaml",
            root.display(),
            super::MANIFEST
        );
        return Ok(Search::Found(root));
    }
    Ok(Search::Missing(candidates))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_expand_directory_names_without_splitting_spaces() {
        let cwd = Path::new("/research/a project");
        assert_eq!(
            expand("../${PWD##*/}-bibliotheque", cwd).unwrap(),
            cwd.join("../a project-bibliotheque")
        );
        assert_eq!(
            expand("$PWD/bibliotheque", cwd).unwrap(),
            cwd.join("bibliotheque")
        );
        assert_eq!(
            expand("${PWD}/bibliotheque", cwd).unwrap(),
            cwd.join("bibliotheque")
        );
        assert!(expand("$PWD_SUFFIX", cwd).is_err());
    }
}
