//! Remove superseded local arXiv revisions without querying the network.
use crate::{
    atomic_write, clean, documents, local, map, save, select, seq, text, validate, validate_pdf,
};
use anyhow::{Context, Result, bail, ensure};
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

struct Removal {
    path: PathBuf,
    keep: PathBuf,
    source: Option<PathBuf>,
    html: Option<PathBuf>,
}

struct Plan {
    before: Vec<u8>,
    catalogue: Value,
    removals: Vec<Removal>,
}

fn regular_pdf(root: &Path, paper: &Value, path: &Path) -> Result<()> {
    let full = root.join(path);
    ensure!(
        fs::symlink_metadata(&full)?.file_type().is_file(),
        "Expected a regular PDF: {}",
        path.display()
    );
    let resolved = local(root, path.to_str().context("Non-UTF8 PDF path")?)?;
    let dir = local(root, text(&paper["directory"])?)?;
    ensure!(
        resolved == full && resolved.starts_with(&dir),
        "PDF must be inside its paper directory without symlinks: {}",
        path.display()
    );
    Ok(())
}

fn plan(root: &Path, catalogue: &Value, ids: Vec<String>) -> Result<Plan> {
    let before = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&before)? == *catalogue,
        "catalogue.yaml changed; retry cleanup"
    );
    let mut next = catalogue.clone();
    let mut removals = Vec::new();
    for key in select(map(&catalogue["papers"])?, ids)? {
        let paper = &catalogue["papers"][&key];
        let docs = seq(&paper["documents"])?;
        let refs = docs
            .iter()
            .map(|d| documents::arxiv(paper, d))
            .collect::<Result<Vec<_>>>()
            .with_context(|| format!("Paper {key}"))?;
        // Compare revisions numerically and only within the same arXiv ID.
        let mut latest: BTreeMap<&str, (u32, usize)> = BTreeMap::new();
        for (i, reference) in refs.iter().enumerate() {
            if let Some(r) = reference {
                let version = r.version.context("Missing arXiv revision")?;
                let entry = latest.entry(&r.id).or_insert((version, i));
                if version > entry.0 {
                    *entry = (version, i);
                }
            }
        }
        let mut removed = HashSet::new();
        let mut checked = HashSet::new();
        for (i, reference) in refs.iter().enumerate() {
            let Some(r) = reference else {
                continue;
            };
            let (version, keep_index) = latest[r.id.as_str()];
            if r.version.context("Missing arXiv revision")? >= version {
                continue;
            }
            let path = PathBuf::from(text(&docs[i]["path"])?);
            let keep = PathBuf::from(text(&docs[keep_index]["path"])?);
            regular_pdf(root, paper, &path)?;
            if checked.insert(keep_index) {
                regular_pdf(root, paper, &keep)?;
                validate_pdf(root, &root.join(&keep)).with_context(|| {
                    format!("Cannot keep invalid newer PDF: {}", keep.display())
                })?;
            }
            let source = if docs[i]["tex_source"].is_null() {
                None
            } else {
                let source = PathBuf::from(text(&docs[i]["tex_source"]["path"])?);
                let full = root.join(&source);
                ensure!(
                    fs::symlink_metadata(&full)?.file_type().is_dir(),
                    "Expected a regular TeX source directory: {}",
                    source.display()
                );
                ensure!(
                    local(root, text(&docs[i]["tex_source"]["path"])?)? == full,
                    "TeX source directory contains a symlink or escapes the collection"
                );
                Some(source)
            };
            let html = docs[i]["html"]["path"].as_str().map(PathBuf::from);
            if let Some(html) = &html {
                ensure!(
                    fs::symlink_metadata(root.join(html))?.file_type().is_file(),
                    "Expected a regular HTML Markdown file: {}",
                    html.display()
                );
            }
            removals.push(Removal {
                path,
                keep,
                source,
                html,
            });
            removed.insert(i);
        }
        let kept = docs
            .iter()
            .enumerate()
            .filter(|(i, _)| !removed.contains(i))
            .map(|(_, d)| d.clone())
            .collect();
        next["papers"][&key]["documents"] = Value::Sequence(kept);
    }
    Ok(Plan {
        before,
        catalogue: next,
        removals,
    })
}

struct Backup {
    directory: tempfile::TempDir,
    copy: PathBuf,
    original: PathBuf,
    removed: bool,
    source_original: Option<PathBuf>,
    source_moved: bool,
    html_original: Option<PathBuf>,
    html_moved: bool,
}

fn apply(root: &Path, plan: &Plan) -> Result<()> {
    let catalogue_path = root.join("catalogue.yaml");
    ensure!(
        fs::read(&catalogue_path)? == plan.before,
        "catalogue.yaml changed; retry cleanup"
    );
    // Keep a no-clobber recovery link beside each original until every removal succeeds.
    let mut backups = Vec::new();
    for removal in &plan.removals {
        let original = root.join(&removal.path);
        let directory = tempfile::Builder::new()
            .prefix(".pegma-prune-")
            .tempdir_in(original.parent().context("No PDF parent")?)?;
        let copy = directory.path().join("original.pdf");
        fs::hard_link(&original, &copy)?;
        backups.push(Backup {
            directory,
            copy,
            original,
            removed: false,
            source_original: removal.source.as_ref().map(|p| root.join(p)),
            source_moved: false,
            html_original: removal.html.as_ref().map(|p| root.join(p)),
            html_moved: false,
        });
    }
    let mut saved = false;
    let outcome = (|| -> Result<()> {
        // Check retained PDFs again immediately before committing to any removals.
        let mut checked = HashSet::new();
        for removal in &plan.removals {
            if checked.insert(&removal.keep) {
                validate_pdf(root, &root.join(&removal.keep))?;
            }
        }
        validate(root, &plan.catalogue)?;
        ensure!(
            fs::read(&catalogue_path)? == plan.before,
            "catalogue.yaml changed during cleanup"
        );
        save(root, &plan.catalogue)?;
        saved = true;
        for backup in &mut backups {
            if let Some(source) = &backup.source_original {
                fs::rename(source, backup.directory.path().join("source"))?;
                backup.source_moved = true;
            }
            if let Some(html) = &backup.html_original {
                fs::rename(html, backup.directory.path().join("html.md"))?;
                backup.html_moved = true;
            }
            fs::remove_file(&backup.original)?;
            backup.removed = true;
        }
        Ok(())
    })();
    if let Err(error) = outcome {
        let mut failures = Vec::new();
        for backup in backups.into_iter().rev() {
            if backup.html_moved
                && let Some(html) = &backup.html_original
                && let Err(e) = fs::rename(backup.directory.path().join("html.md"), html)
            {
                failures.push(format!("{}: {e}", html.display()));
            }
            if backup.source_moved
                && let Some(source) = &backup.source_original
                && let Err(e) = fs::rename(backup.directory.path().join("source"), source)
            {
                failures.push(format!("{}: {e}", source.display()));
            }
            if backup.removed
                && let Err(e) = fs::hard_link(&backup.copy, &backup.original)
            {
                let recovery = backup.directory.keep();
                failures.push(format!(
                    "{}: {e}; recovery copy in {}",
                    backup.original.display(),
                    recovery.display()
                ));
            }
        }
        if saved {
            let restored = (|| -> Result<()> {
                ensure!(
                    serde_yaml::from_slice::<Value>(&fs::read(&catalogue_path)?)? == plan.catalogue,
                    "Catalogue changed externally; preserved"
                );
                atomic_write(&catalogue_path, &plan.before)
            })();
            if let Err(e) = restored {
                failures.push(format!("catalogue.yaml: {e}"));
            }
        }
        if !failures.is_empty() {
            bail!("{error:#}; rollback incomplete: {}", failures.join("; "));
        }
        return Err(error.context("Cleanup failed; all completed changes rolled back"));
    }
    Ok(())
}

pub fn prune_pdfs(root: &Path, catalogue: &mut Value, dry: bool, ids: Vec<String>) -> Result<()> {
    let plan = plan(root, catalogue, ids)?;
    for removal in &plan.removals {
        println!(
            "Remove: {}\n  Newer local copy: {}",
            removal.path.display(),
            removal.keep.display()
        );
    }
    println!(
        "{} older arXiv PDFs to remove{}",
        plan.removals.len(),
        if dry { " (preview)" } else { "" }
    );
    if dry || plan.removals.is_empty() {
        return Ok(());
    }
    clean(root)?;
    apply(root, &plan)?;
    *catalogue = plan.catalogue;
    Ok(())
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

#[cfg(test)]
mod tests {
    use super::test_support as support;

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_pdfs() {
        for name in ["older.pdf", "latest.pdf"] {
            let (root, c) = fixture();
            let original = root.path().join("papers/a").join(name);
            let target = root.path().join("saved.pdf");
            fs::rename(&original, &target).unwrap();
            std::os::unix::fs::symlink(&target, &original).unwrap();
            assert!(plan(root.path(), &c, vec![]).is_err());
            assert!(target.exists());
        }
    }
    use super::*;

    fn fixture() -> (tempfile::TempDir, Value) {
        let root = tempfile::tempdir().unwrap();
        crate::run(root.path(), &["git", "init", "-q"]).unwrap();
        fs::create_dir_all(root.path().join("papers/a")).unwrap();
        let c: Value = serde_yaml::from_str(r#"{repositories: {}, papers: {a: {directory: papers/a, citation: papers/a/citation.bib, sources: {arxiv: 'https://arxiv.org/abs/1706.03762'}, documents: [{path: papers/a/older.pdf, version: 'arXiv v9'}, {path: papers/a/latest.pdf, version: 'arXiv v10'}, {path: papers/a/published.pdf, version: published}], implementations: [], related: []}}, extra: keep}"#).unwrap();
        fs::write(root.path().join("papers/a/older.pdf"), b"old PDF bytes").unwrap();
        fs::write(root.path().join("papers/a/latest.pdf"), support::pdf()).unwrap();
        fs::write(
            root.path().join("papers/a/published.pdf"),
            b"publisher bytes",
        )
        .unwrap();
        fs::write(root.path().join("papers/a/citation.bib"), b"citation").unwrap();
        fs::write(
            root.path().join("papers/a/README.md"),
            "[v9](older.pdf#page=2)\n",
        )
        .unwrap();
        save(root.path(), &c).unwrap();
        (root, c)
    }

    #[test]
    fn pruning_revision_removes_only_its_source_bundle_and_html() {
        let (root, mut c) = fixture();
        for (index, version) in [(0, 9), (1, 10)] {
            let reference = crate::arxiv::Reference {
                id: "1706.03762".into(),
                version: Some(version),
            };
            let path = crate::source::relative_dir(&c["papers"]["a"], &reference).unwrap();
            fs::create_dir_all(root.path().join(&path)).unwrap();
            fs::write(
                root.path().join(&path).join("main.tex"),
                format!("version {version}"),
            )
            .unwrap();
            c["papers"]["a"]["documents"][index]["tex_source"] =
                crate::source::metadata(&path, &reference, &"a".repeat(64));
            let html = crate::html::relative_path(&c["papers"]["a"], &reference).unwrap();
            crate::html::install(&root.path().join(&html), "# A\n").unwrap();
            c["papers"]["a"]["documents"][index]["html"] =
                crate::html::metadata(&reference, Some(&html));
        }
        save(root.path(), &c).unwrap();
        let plan = plan(root.path(), &c, vec![]).unwrap();
        apply(root.path(), &plan).unwrap();
        assert!(
            !root
                .path()
                .join("papers/a/source/arxiv-1706.03762v9")
                .exists()
        );
        assert!(
            root.path()
                .join("papers/a/source/arxiv-1706.03762v10/main.tex")
                .is_file()
        );
        assert!(
            !root
                .path()
                .join("papers/a/html/arxiv-1706.03762v9.md")
                .exists()
        );
        assert!(
            root.path()
                .join("papers/a/html/arxiv-1706.03762v10.md")
                .is_file()
        );
    }
    #[test]
    fn rejects_invalid_or_missing_kept_pdf_and_changed_catalogue() {
        let (root, c) = fixture();
        let p = plan(root.path(), &c, vec![]).unwrap();
        fs::write(root.path().join("papers/a/latest.pdf"), b"not a PDF").unwrap();
        assert!(plan(root.path(), &c, vec![]).is_err());
        assert!(apply(root.path(), &p).is_err());
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            p.before
        );
        assert!(root.path().join("papers/a/older.pdf").exists());
        fs::remove_file(root.path().join("papers/a/latest.pdf")).unwrap();
        assert!(plan(root.path(), &c, vec![]).is_err());
        fs::write(root.path().join("catalogue.yaml"), "external edit").unwrap();
        assert!(apply(root.path(), &p).is_err());
        assert_eq!(
            fs::read_to_string(root.path().join("catalogue.yaml")).unwrap(),
            "external edit"
        );
    }
    #[test]
    fn failed_unlink_restores_removed_pdf_and_catalogue() {
        let (root, c) = fixture();
        let mut p = plan(root.path(), &c, vec![]).unwrap();
        // Inject a second unlink of the same path to fail after the first deletion.
        p.removals.push(Removal {
            path: p.removals[0].path.clone(),
            keep: p.removals[0].keep.clone(),
            source: None,
            html: None,
        });
        assert!(apply(root.path(), &p).is_err());
        assert_eq!(
            fs::read(root.path().join("papers/a/older.pdf")).unwrap(),
            b"old PDF bytes"
        );
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            p.before
        );
        assert!(
            !fs::read_dir(root.path().join("papers/a"))
                .unwrap()
                .any(|e| e
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".pegma-prune-"))
        );
    }
    #[test]
    fn preserves_latest_published_and_metadata_with_noop_repeat() {
        let (root, c) = fixture();
        let p = plan(root.path(), &c, vec![]).unwrap();
        assert_eq!(p.removals.len(), 1);
        apply(root.path(), &p).unwrap();
        assert!(!root.path().join("papers/a/older.pdf").exists());
        assert_eq!(
            fs::read(root.path().join("papers/a/latest.pdf")).unwrap(),
            support::pdf()
        );
        assert_eq!(
            fs::read(root.path().join("papers/a/published.pdf")).unwrap(),
            b"publisher bytes"
        );
        assert_eq!(p.catalogue["extra"], "keep");
        assert_eq!(
            p.catalogue["papers"]["a"]["documents"][0],
            c["papers"]["a"]["documents"][1]
        );
        assert_eq!(
            fs::read_to_string(root.path().join("papers/a/README.md")).unwrap(),
            "[v9](older.pdf#page=2)\n"
        );
        let again = plan(root.path(), &p.catalogue, vec![]).unwrap();
        assert!(again.removals.is_empty());
    }
}
