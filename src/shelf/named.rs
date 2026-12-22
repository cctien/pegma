//! Membership edits on shelves named with `--shelf` and `--new-shelf`, which need
//! no local shelf.
//!
//! `--shelf` must name an existing shelf and `--new-shelf` a new one, so a
//! mistyped name is an error rather than a shelf nobody meant to create.
//! Both are checked before the command runs, so a refused name costs no download.
use super::{Code, definitions, with_members};
use crate::complete;
use anyhow::{Result, bail, ensure};
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde_yaml::Value;
use std::{collections::BTreeSet, path::Path};

#[derive(Args, Clone, Default)]
pub struct Targets {
    /// Include in this existing shelf; repeatable.
    #[arg(long = "shelf", value_name = "SHELF", add = ArgValueCandidates::new(complete::shelves))]
    pub shelves: Vec<String>,
    /// Create this shelf, with no local shelf, and include in it; repeatable.
    #[arg(long, value_name = "SHELF")]
    pub new_shelf: Vec<String>,
}
/// A shelf to include in: its definition, or `None` for one this command creates.
pub(crate) struct Target {
    id: String,
    before: Option<Value>,
}
impl Target {
    pub fn id(&self) -> &str {
        &self.id
    }
    /// The papers the shelf includes explicitly; none for a new one.
    pub fn papers(&self) -> Result<Vec<String>> {
        self.before.as_ref().map_or(Ok(Vec::new()), |definition| {
            super::ids(definition, "papers")
        })
    }
}
/// Up to three shelf IDs spelled like `id`, closest first.
fn similar(known: &[String], id: &str) -> Vec<String> {
    let mut scored: Vec<(f64, &String)> = known
        .iter()
        .map(|k| {
            (
                strsim::jaro_winkler(&id.to_lowercase(), &k.to_lowercase()),
                k,
            )
        })
        .filter(|(score, _)| *score > 0.8)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(3).map(|(_, k)| k.clone()).collect()
}
impl Targets {
    pub fn is_empty(&self) -> bool {
        self.shelves.is_empty() && self.new_shelf.is_empty()
    }
    /// The named shelves, after checking that each `--shelf` exists and each
    /// `--new-shelf` does not. `skip` is a shelf the command includes in anyway,
    /// as `add` does the one it runs in.
    pub fn resolve(&self, store: &Path, skip: Option<&str>) -> Result<Vec<Target>> {
        let mut seen = BTreeSet::new();
        for id in self.shelves.iter().chain(&self.new_shelf) {
            definitions::validate_id(id)?;
            ensure!(seen.insert(id), "Shelf {id} is named twice");
        }
        let mut targets = Vec::new();
        for id in &self.shelves {
            if definitions::path(store, id)?.is_file() {
                if skip != Some(id.as_str()) {
                    targets.push(Target {
                        id: id.clone(),
                        before: Some(definitions::read(store, id)?),
                    });
                }
                continue;
            }
            let known: Vec<String> = definitions::all(store)?.into_keys().collect();
            let hint = match similar(&known, id).as_slice() {
                [] => String::new(),
                close => format!(" (did you mean {}?)", close.join(", ")),
            };
            bail!("No shelf {id}{hint}; to create it, pass --new-shelf {id}");
        }
        for id in &self.new_shelf {
            ensure!(
                !definitions::path(store, id)?.exists(),
                "Shelf {id} already exists; include in it with --shelf {id}"
            );
            targets.push(Target {
                id: id.clone(),
                before: None,
            });
        }
        Ok(targets)
    }
}
/// Include `papers` and `repos` in each target, creating new shelves. Every
/// definition is computed and checked before any is written.
pub(crate) fn include(
    store: &Path,
    catalogue: &Value,
    targets: &[Target],
    papers: &[String],
    repos: &[String],
    code: Code,
    dry_run: bool,
) -> Result<()> {
    let tag = if dry_run { " (preview)" } else { "" };
    let mut writes = Vec::new();
    for Target { id, before } in targets {
        let base = match before {
            Some(definition) => definition.clone(),
            None => {
                println!("Create shelf {id}{tag}");
                serde_yaml::to_value(
                    serde_json::json!({"title": id, "papers": [], "repositories": []}),
                )?
            }
        };
        let added = with_members(&base, catalogue, papers, repos, code)?;
        for paper in papers {
            if added.papers.contains(paper) {
                println!("Include {paper} in shelf {id}{tag}");
            } else {
                println!("Shelf {id} already includes {paper}");
            }
        }
        for repository in &added.repositories {
            println!("Include code {repository} in shelf {id}{tag}");
        }
        // A preview's new paper is not in the catalogue yet.
        let next = if dry_run {
            added.selection
        } else {
            definitions::checked(&added.selection, catalogue)?
        };
        writes.push((id, before, next));
    }
    if dry_run {
        return Ok(());
    }
    for (id, before, next) in &writes {
        definitions::save(store, id, before.as_ref(), next)?;
    }
    for (id, ..) in writes.iter().filter(|(_, before, _)| before.is_none()) {
        println!("Created shelf {id}; build it locally with `pegma shelf build {id}`");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestions_are_the_closest_ids() {
        let known = ["graph-study".to_owned(), "vision".to_owned()];
        assert_eq!(similar(&known, "graph-studdy"), ["graph-study"]);
        assert!(similar(&known, "diffusion").is_empty());
    }
}
