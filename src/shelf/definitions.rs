//! Store-owned shelf definitions, independent of local shelf paths.
use super::{ids, set_ids};
use crate::{flow, map, store::write, text};
use anyhow::{Context, Result, ensure};
use serde_yaml::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        id.bytes().next().is_some_and(|c| c.is_ascii_alphanumeric())
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
        "Invalid shelf ID {id:?}; use letters, digits, hyphens, and underscores, starting with a letter or digit"
    );
    Ok(())
}

pub(super) fn path(store: &Path, id: &str) -> Result<PathBuf> {
    validate_id(id)?;
    let directory = store.join("shelves");
    if directory.exists() {
        ensure!(
            !fs::symlink_metadata(&directory)?.file_type().is_symlink(),
            "shelves/ must not be a symlink"
        );
    }
    let path = directory.join(format!("{id}.yaml"));
    if path.exists() {
        ensure!(
            !fs::symlink_metadata(&path)?.file_type().is_symlink(),
            "Shelf definition must not be a symlink: {}",
            path.display()
        );
    }
    Ok(path)
}

fn validate(definition: &Value) -> Result<()> {
    for key in map(definition)?.keys() {
        ensure!(
            ["title", "papers", "repositories"].contains(&text(key)?),
            "Unknown shelf definition field: {}",
            text(key)?
        );
    }
    ensure!(
        !text(&definition["title"])?.trim().is_empty(),
        "Shelf title must not be empty"
    );
    for field in ["papers", "repositories"] {
        ensure!(
            definition[field].is_sequence(),
            "Shelf {field} must list IDs"
        );
        let list = ids(definition, field)?;
        let unique: std::collections::BTreeSet<_> = list.iter().collect();
        ensure!(unique.len() == list.len(), "Duplicate IDs in shelf {field}");
    }
    Ok(())
}

pub(super) fn read(store: &Path, id: &str) -> Result<Value> {
    let path = path(store, id)?;
    let definition: Value = serde_yaml::from_slice(
        &fs::read(&path)
            .with_context(|| format!("Cannot read shelf {id} at {}", path.display()))?,
    )
    .with_context(|| format!("Cannot parse {}", path.display()))?;
    validate(&definition).with_context(|| format!("Invalid shelf {id}"))?;
    Ok(definition)
}

pub(super) fn save(
    store: &Path,
    id: &str,
    before: Option<&Value>,
    definition: &Value,
) -> Result<()> {
    validate(definition)?;
    let path = path(store, id)?;
    match before {
        Some(before) => {
            ensure!(read(store, id)? == *before, "Shelf {id} changed; retry");
            if before == definition {
                return Ok(());
            }
        }
        None => ensure!(
            !path.exists(),
            "Shelf {id} already exists; use `pegma shelf build {id}` or choose a different ID"
        ),
    }
    fs::create_dir_all(path.parent().context("No shelf definition directory")?)?;
    write(&path, format!("{}\n", flow(definition, 0)?).as_bytes())
}

pub(super) fn all(store: &Path) -> Result<BTreeMap<String, Value>> {
    let directory = store.join("shelves");
    if !directory.exists() {
        return Ok(BTreeMap::new());
    }
    ensure!(
        !fs::symlink_metadata(&directory)?.file_type().is_symlink(),
        "shelves/ must not be a symlink"
    );
    let mut definitions = BTreeMap::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "yaml")
        {
            let id = path
                .file_stem()
                .and_then(|name| name.to_str())
                .context("Non-UTF8 shelf ID")?;
            definitions.insert(id.to_owned(), read(store, id)?);
        }
    }
    Ok(definitions)
}

/// Validate explicit memberships and put them in canonical order.
pub(super) fn checked(definition: &Value, catalogue: &Value) -> Result<Value> {
    let mut next = definition.clone();
    for field in ["papers", "repositories"] {
        let included = ids(definition, field)?;
        for id in &included {
            ensure!(
                catalogue[field][id].is_mapping(),
                "Shelf includes unknown {field} ID {id}"
            );
        }
        set_ids(&mut next, field, included);
    }
    Ok(next)
}

pub(crate) fn check(store: &Path, catalogue: &Value) -> Result<()> {
    for (id, definition) in all(store)? {
        checked(&definition, catalogue).with_context(|| format!("Shelf {id}"))?;
    }
    Ok(())
}

pub(crate) fn plan_paper_renames(
    store: &Path,
    catalogue: &Value,
    next: &Value,
    replacements: &BTreeMap<String, String>,
) -> Result<Vec<crate::edit::DefinitionEdit>> {
    let mut edits = Vec::new();
    for (id, definition) in all(store)? {
        checked(&definition, catalogue).with_context(|| format!("Shelf {id}"))?;
        let mut updated = definition.clone();
        let papers = ids(&definition, "papers")?
            .into_iter()
            .map(|old| replacements.get(&old).cloned().unwrap_or(old))
            .collect();
        set_ids(&mut updated, "papers", papers);
        let updated = checked(&updated, next).with_context(|| format!("Shelf {id}"))?;
        if updated != definition {
            let path = path(store, &id)?;
            let before = fs::read(&path)?;
            ensure!(
                serde_yaml::from_slice::<Value>(&before)? == definition,
                "Shelf {id} changed; retry"
            );
            let after = format!("{}\n", flow(&updated, 0)?).into_bytes();
            edits.push(crate::edit::DefinitionEdit {
                path,
                before,
                after,
            });
        }
    }
    Ok(edits)
}

pub(crate) fn migrate_code_ids(store: &Path, catalogue: &mut Value, dry_run: bool) -> Result<()> {
    let (next, replacements) = crate::repository::migrated_ids(catalogue)?;
    if replacements.is_empty() {
        println!("All GitHub repository IDs already follow the owner_repository format.");
        return Ok(());
    }
    crate::validate(store, &next)?;
    let mut edits = Vec::new();
    for (id, before) in all(store)? {
        checked(&before, catalogue).with_context(|| format!("Shelf {id}"))?;
        let mut after = before.clone();
        let repositories = ids(&before, "repositories")?
            .into_iter()
            .map(|old| replacements.get(&old).cloned().unwrap_or(old))
            .collect();
        set_ids(&mut after, "repositories", repositories);
        if before != after {
            let path = path(store, &id)?;
            edits.push((id, path.clone(), fs::read(path)?, before, after));
        }
    }
    for (old, new) in &replacements {
        println!("{old} -> {new}");
    }
    println!(
        "{} repository IDs and {} shelf definitions{}.",
        replacements.len(),
        edits.len(),
        if dry_run { " (preview)" } else { "" }
    );
    if dry_run {
        return Ok(());
    }
    crate::clean(store)?;
    let catalogue_path = store.join("catalogue.yaml");
    let mut written = Vec::new();
    let result = (|| {
        for (id, path, original, before, after) in &edits {
            ensure!(fs::read(path)? == *original, "Shelf {id} changed; retry");
            save(store, id, Some(before), after)?;
            written.push((path, original));
        }
        ensure!(
            serde_yaml::from_slice::<Value>(&fs::read(&catalogue_path)?)? == *catalogue,
            "catalogue.yaml changed; retry"
        );
        crate::save(store, &next)
    })();
    if let Err(error) = result {
        for (path, original) in written.into_iter().rev() {
            crate::atomic_write(path, original).with_context(|| {
                format!(
                    "Migration failed ({error:#}); cannot restore {}",
                    path.display()
                )
            })?;
        }
        return Err(error);
    }
    *catalogue = next;
    Ok(())
}
