//! Plan the complete offline migration before touching collection files.
use crate::{clean, documents, local, map, save, select, seq, text, validate};
use anyhow::{Context, Result, bail, ensure};
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

struct Plan {
    before: Vec<u8>,
    catalogue: Value,
    renames: BTreeMap<PathBuf, PathBuf>,
    /// Published PDFs without a venue to name them by.
    skipped: Vec<PathBuf>,
    identities: usize,
}

#[derive(Debug)]
pub(crate) struct Occupied(PathBuf);

impl std::fmt::Display for Occupied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Refusing to overwrite existing file: {}",
            self.0.display()
        )
    }
}
impl std::error::Error for Occupied {}

/// Account for case-insensitive filesystems even when planning on Linux.
pub fn vacant(path: &Path, except: Option<&Path>) -> Result<()> {
    let parent = path.parent().context("PDF path has no parent")?;
    let name = path
        .file_name()
        .context("PDF path has no filename")?
        .to_string_lossy()
        .to_lowercase();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if except == Some(entry.path().as_path()) {
            continue;
        }
        if entry.file_name().to_string_lossy().to_lowercase() == name {
            return Err(Occupied(entry.path()).into());
        }
    }
    Ok(())
}

fn plan(root: &Path, catalogue: &Value, ids: Vec<String>) -> Result<Plan> {
    let before = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&before)? == *catalogue,
        "catalogue.yaml changed; retry migration"
    );
    let mut next = catalogue.clone();
    let mut renames = BTreeMap::new();
    let mut destinations = HashSet::new();
    let mut identities = 0;
    let mut skipped = Vec::new();
    for id in select(map(&catalogue["papers"])?, ids)? {
        let p = &catalogue["papers"][&id];
        let dir = local(root, text(&p["directory"])?)?;
        let title = text(&p["title"])?;
        let documents = seq(&p["documents"])?;
        let mut published = 0;
        for d in documents {
            published += documents::is_published(p, d)? as usize;
        }
        for (index, d) in documents.iter().enumerate() {
            let old = PathBuf::from(text(&d["path"])?);
            // The name comes from structured identity: an arXiv revision, or the
            // venue of a published PDF (the paper's, when it has only one).
            let (name, key, identity) = if let Some(reference) =
                documents::arxiv(p, d).with_context(|| format!("Paper {id}"))?
            {
                (
                    documents::preprint_filename(title, &reference)?,
                    "arxiv",
                    documents::metadata(&reference),
                )
            } else if documents::is_published(p, d)? {
                let venue = d["venue"]
                    .as_str()
                    .or_else(|| p["venue"].as_str().filter(|_| published == 1));
                let Some(venue) = venue else {
                    skipped.push(old);
                    continue;
                };
                (
                    documents::named_filename(p, title, venue)?,
                    "venue",
                    venue.into(),
                )
            } else {
                continue;
            };
            let source = root.join(&old);
            ensure!(
                fs::symlink_metadata(&source)?.file_type().is_file(),
                "Expected a regular PDF: {}",
                old.display()
            );
            let canonical = local(root, text(&d["path"])?)?;
            ensure!(
                canonical.starts_with(&dir) && canonical == source,
                "PDF path must be inside its paper directory without symlinks or dot components: {}",
                old.display()
            );
            // A rename preserves existing subdirectories, including legacy layouts.
            let new = old.with_file_name(name);
            ensure!(
                destinations.insert(new.to_string_lossy().to_lowercase()),
                "Multiple documents would become {}",
                new.display()
            );
            if new != old {
                vacant(&root.join(&new), Some(&source))?;
                renames.insert(old.clone(), new.clone());
            }
            let doc = &mut next["papers"][&id]["documents"][index];
            if doc[key] != identity {
                identities += 1;
            }
            doc[key] = identity;
            doc["path"] = new.to_str().context("Non-UTF8 PDF path")?.into();
        }
    }
    Ok(Plan {
        before,
        catalogue: next,
        renames,
        skipped,
        identities,
    })
}

fn apply(root: &Path, plan: &Plan) -> Result<()> {
    let catalogue_path = root.join("catalogue.yaml");
    ensure!(
        fs::read(&catalogue_path)? == plan.before,
        "catalogue.yaml changed; retry migration"
    );
    let mut created = Vec::new();
    let mut catalogue_saved = false;
    let outcome = (|| -> Result<()> {
        for (old, new) in &plan.renames {
            let old = root.join(old);
            let new = root.join(new);
            // Linking preserves every PDF byte and fails if the destination exists.
            vacant(&new, Some(&old))?;
            fs::hard_link(&old, &new)
                .with_context(|| format!("Cannot create {}", new.display()))?;
            created.push((old, new));
        }
        validate(root, &plan.catalogue)?;
        ensure!(
            fs::read(&catalogue_path)? == plan.before,
            "catalogue.yaml changed during migration"
        );
        save(root, &plan.catalogue)?;
        catalogue_saved = true;
        for (old, _) in &created {
            fs::remove_file(old)?;
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        let mut failures = Vec::new();
        for (old, new) in created.iter().rev() {
            let restored = (|| -> Result<()> {
                if old.symlink_metadata().is_err() {
                    fs::hard_link(new, old)?;
                }
                fs::remove_file(new)?;
                Ok(())
            })();
            if let Err(e) = restored {
                failures.push(format!("{}: {e}", old.display()));
            }
        }
        if catalogue_saved {
            let restored = (|| -> Result<()> {
                ensure!(
                    serde_yaml::from_slice::<Value>(&fs::read(&catalogue_path)?)? == plan.catalogue,
                    "Catalogue changed externally; preserved"
                );
                crate::atomic_write(&catalogue_path, &plan.before)
            })();
            if let Err(e) = restored {
                failures.push(format!("catalogue.yaml: {e}"));
            }
        }
        if !failures.is_empty() {
            bail!("{error:#}; rollback incomplete: {}", failures.join("; "));
        }
        return Err(error.context("Migration failed; all completed changes rolled back"));
    }
    Ok(())
}

pub fn rename_pdfs(root: &Path, catalogue: &mut Value, dry: bool, ids: Vec<String>) -> Result<()> {
    let plan = plan(root, catalogue, ids)?;
    for (old, new) in &plan.renames {
        println!("{} -> {}", old.display(), new.display());
    }
    for path in &plan.skipped {
        println!(
            "{}: no venue; record the paper's venue or the document's, then rerun",
            path.display()
        );
    }
    println!(
        "{} PDF renames, {} identity updates{}",
        plan.renames.len(),
        plan.identities,
        if dry { " (preview)" } else { "" }
    );
    if dry || plan.catalogue == *catalogue {
        return Ok(());
    }
    clean(root)?;
    apply(root, &plan)?;
    *catalogue = plan.catalogue;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run;
    fn fixture() -> (tempfile::TempDir, Value) {
        let root = tempfile::tempdir().unwrap();
        run(root.path(), &["git", "init", "-q"]).unwrap();
        fs::create_dir_all(root.path().join("papers/a/preprint")).unwrap();
        let c: Value = serde_yaml::from_str(r#"{repositories: {}, papers: {a: {title: Example, directory: papers/a, citation: papers/a/citation.bib, sources: {arxiv: 'https://arxiv.org/abs/1706.03762'}, documents: [{path: papers/a/preprint/old.pdf, version: 'arXiv v7, date', original_path: original.pdf}, {path: papers/a/published.pdf, version: published}], implementations: [], related: []}}, custom: keep}"#).unwrap();
        fs::write(
            root.path().join("papers/a/preprint/old.pdf"),
            b"exact PDF bytes",
        )
        .unwrap();
        fs::write(
            root.path().join("papers/a/published.pdf"),
            b"published bytes",
        )
        .unwrap();
        fs::write(root.path().join("papers/a/citation.bib"), b"citation").unwrap();
        fs::write(
            root.path().join("papers/a/README.md"),
            "[Read](preprint/old.pdf#page=2)\n",
        )
        .unwrap();
        save(root.path(), &c).unwrap();
        (root, c)
    }
    #[test]
    fn migration_preserves_metadata_and_leaves_custom_markdown_untouched() {
        let (root, c) = fixture();
        let p = plan(root.path(), &c, vec![]).unwrap();
        assert_eq!(p.renames.len(), 1);
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            p.before
        );
        apply(root.path(), &p).unwrap();
        let d = &p.catalogue["papers"]["a"]["documents"][0];
        assert_eq!(
            fs::read(root.path().join(text(&d["path"]).unwrap())).unwrap(),
            b"exact PDF bytes"
        );
        assert_eq!(d["original_path"], "original.pdf");
        assert_eq!(d["version"], "arXiv v7, date");
        assert_eq!(d["arxiv"]["version"], 7);
        assert_eq!(p.catalogue["custom"], "keep");
        assert!(!root.path().join("papers/a/preprint/old.pdf").exists());
        assert_eq!(
            fs::read(root.path().join("papers/a/published.pdf")).unwrap(),
            b"published bytes"
        );
        assert!(
            fs::read_to_string(root.path().join("papers/a/README.md"))
                .unwrap()
                .contains("[Read](preprint/old.pdf#page=2)")
        );
        // Without a venue, the published PDF keeps its name.
        assert_eq!(p.skipped, [PathBuf::from("papers/a/published.pdf")]);
        let again = plan(root.path(), &p.catalogue, vec![]).unwrap();
        assert!(again.renames.is_empty());
        assert_eq!(again.identities, 0);
    }
    #[test]
    fn published_pdfs_are_named_by_venue() {
        let (root, mut c) = fixture();
        // The paper's venue names its only published PDF and is recorded on it.
        c["papers"]["a"]["venue"] = "ICML 2023".into();
        save(root.path(), &c).unwrap();
        let p = plan(root.path(), &c, vec![]).unwrap();
        assert!(p.skipped.is_empty());
        let new = PathBuf::from("papers/a/Example - published - ICML 2023.pdf");
        assert_eq!(p.renames[&PathBuf::from("papers/a/published.pdf")], new);
        apply(root.path(), &p).unwrap();
        let d = &p.catalogue["papers"]["a"]["documents"][1];
        assert_eq!(d["venue"], "ICML 2023");
        assert_eq!(d["version"], "published");
        assert_eq!(
            fs::read(root.path().join(&new)).unwrap(),
            b"published bytes"
        );
        // A second published PDF needs its own venue; the recorded one keeps its name.
        let mut c = p.catalogue;
        fs::write(root.path().join("papers/a/workshop.pdf"), b"workshop").unwrap();
        c["papers"]["a"]["documents"]
            .as_sequence_mut()
            .unwrap()
            .push(
                serde_yaml::from_str("{path: papers/a/workshop.pdf, version: workshop}").unwrap(),
            );
        save(root.path(), &c).unwrap();
        let p = plan(root.path(), &c, vec![]).unwrap();
        assert!(p.renames.is_empty());
        assert_eq!(p.skipped, [PathBuf::from("papers/a/workshop.pdf")]);
        c["papers"]["a"]["documents"][2]["venue"] = "GRaM Workshop at ICML 2023".into();
        save(root.path(), &c).unwrap();
        let p = plan(root.path(), &c, vec![]).unwrap();
        assert_eq!(
            p.renames[&PathBuf::from("papers/a/workshop.pdf")],
            PathBuf::from("papers/a/Example - published - GRaM Workshop at ICML 2023.pdf")
        );
        // Only published PDFs have a venue.
        c["papers"]["a"]["documents"][0]["venue"] = "ICML 2023".into();
        assert!(validate(root.path(), &c).is_err());
    }
    #[test]
    fn rejects_conflicts_and_rolls_back_file_changes() {
        let (root, c) = fixture();
        let mut p = plan(root.path(), &c, vec![]).unwrap();
        let new = root.path().join(p.renames.values().next().unwrap());
        fs::write(&new, "user file").unwrap();
        assert!(plan(root.path(), &c, vec![]).is_err());
        assert!(apply(root.path(), &p).is_err());
        assert_eq!(fs::read_to_string(&new).unwrap(), "user file");
        fs::remove_file(&new).unwrap();
        p.catalogue["papers"]["a"]["citation"] = "missing.bib".into();
        assert!(apply(root.path(), &p).is_err());
        assert!(!new.exists());
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            p.before
        );
        assert_eq!(
            fs::read(root.path().join("papers/a/preprint/old.pdf")).unwrap(),
            b"exact PDF bytes"
        );
    }
}
