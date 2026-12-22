//! Dynamic shell completion: `pegma completion <shell>` prints a script that asks
//! pegma (as `COMPLETE=<shell> pegma -- …`) for candidates, including catalogue IDs.
use anyhow::{Context, Result};
use clap_complete::{CompletionCandidate, env::Shells};
use serde_yaml::Value;
use std::{fs, io::Write, path::PathBuf};

/// Print the registration script, the same one `COMPLETE=<shell> pegma` prints.
pub fn registration(shell: &str) -> Result<()> {
    let shells = Shells::builtins();
    let shell = shells.completer(shell).context("Unsupported shell")?;
    // The binary's own path, so completion bypasses wrappers such as version-manager shims.
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().context("Non-UTF8 pegma path")?;
    let mut out = Vec::new();
    shell.write_registration("COMPLETE", "pegma", "pegma", exe, &mut out)?;
    std::io::stdout().write_all(&out)?;
    Ok(())
}

// Completion must never fail loudly: an unreadable catalogue yields no candidates.
fn root() -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    crate::discover_root(&cwd)
        .ok()
        .or_else(|| match crate::shelf::search::find(&cwd).ok()? {
            crate::shelf::search::Search::Found(root) => Some(root),
            crate::shelf::search::Search::Unconfigured
            | crate::shelf::search::Search::Missing(_) => None,
        })
}
fn candidates(root: Option<PathBuf>, section: &str, help: &str) -> Vec<CompletionCandidate> {
    let Some(catalogue) = root.and_then(|root| {
        serde_yaml::from_str::<Value>(&fs::read_to_string(root.join("catalogue.yaml")).ok()?).ok()
    }) else {
        return Vec::new();
    };
    let Some(entries) = catalogue[section].as_mapping() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(id, entry)| {
            let candidate = CompletionCandidate::new(id.as_str()?);
            Some(match entry[help].as_str() {
                Some(help) => candidate.help(Some(help.to_owned().into())),
                None => candidate,
            })
        })
        .collect()
}
pub fn papers() -> Vec<CompletionCandidate> {
    candidates(root(), "papers", "title")
}
pub fn repositories() -> Vec<CompletionCandidate> {
    candidates(root(), "repositories", "url")
}
// Store IDs, for commands that draw from the whole store (`pegma include`).
fn store_candidates(section: &str, help: &str) -> Vec<CompletionCandidate> {
    let explicit = std::env::var_os("PEGMA_STORE").map(PathBuf::from);
    let store = crate::store::locate(explicit.as_deref(), root().as_deref()).ok();
    candidates(store, section, help)
}
pub fn store_papers() -> Vec<CompletionCandidate> {
    store_candidates("papers", "title")
}
pub fn store_repositories() -> Vec<CompletionCandidate> {
    store_candidates("repositories", "url")
}
/// The store's shelf IDs, from its definitions, with their titles.
pub fn shelves() -> Vec<CompletionCandidate> {
    let explicit = std::env::var_os("PEGMA_STORE").map(PathBuf::from);
    let Ok(store) = crate::store::locate(explicit.as_deref(), root().as_deref()) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(store.join("shelves")) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let id = path
                .file_stem()?
                .to_str()
                .filter(|_| path.extension().is_some_and(|e| e == "yaml"))?
                .to_owned();
            let title = serde_yaml::from_str::<Value>(&fs::read_to_string(&path).ok()?)
                .ok()
                .and_then(|definition| definition["title"].as_str().map(str::to_owned));
            Some(CompletionCandidate::new(id).help(title.map(Into::into)))
        })
        .collect()
}
