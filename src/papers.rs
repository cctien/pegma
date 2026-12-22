//! Check arXiv for newer revisions and install their PDFs and TeX sources.
use crate::{
    arxiv, arxiv_id, curl, documents, local, rename, save, seq, source, text, validate_pdf,
};
use anyhow::{Context, Result, ensure};
use serde_yaml::{Mapping, Value};
use std::{collections::BTreeMap, fs, path::Path};

pub(crate) fn latest(feed: &str) -> Result<BTreeMap<String, u32>> {
    let doc = roxmltree::Document::parse(feed)?;
    let mut versions = BTreeMap::new();
    for entry in doc
        .descendants()
        .filter(|n| n.has_tag_name(("http://www.w3.org/2005/Atom", "entry")))
    {
        let url = entry
            .children()
            .find(|n| n.has_tag_name(("http://www.w3.org/2005/Atom", "id")))
            .and_then(|n| n.text())
            .context("arXiv entry has no ID")?;
        let id = arxiv_id(url).context("arXiv returned an error or invalid paper ID")?;
        let version = url
            .rsplit_once('v')
            .context("arXiv returned an unversioned ID")?
            .1
            .parse::<u32>()?;
        ensure!(
            version > 0 && versions.insert(id, version).is_none(),
            "Duplicate or invalid arXiv entry"
        );
    }
    Ok(versions)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn install_pdf(
    root: &Path,
    c: &mut Value,
    key: &str,
    id: &str,
    version: u32,
    staged: tempfile::NamedTempFile,
    staged_source: Option<(&Path, &str)>,
    html: Option<Option<&str>>,
    replace: bool,
) -> Result<()> {
    let p = &c["papers"][key];
    let dir = local(root, text(&p["directory"])?)?;
    let relative = format!(
        "{}/{}",
        text(&p["directory"])?.trim_end_matches('/'),
        documents::preprint_filename(
            text(&p["title"])?,
            &arxiv::Reference {
                id: id.into(),
                version: Some(version)
            }
        )?
    );
    let destination = root.join(&relative);
    rename::vacant(&destination, None)?;
    let old = seq(&p["documents"])?;
    let mut removed = Vec::new();
    if replace {
        for d in old {
            if documents::arxiv(p, d)?
                .is_some_and(|r| r.id == id && r.version.is_some_and(|v| v < version))
            {
                removed.push(d.clone());
            }
        }
    }
    let mut superseded = Vec::new();
    for document in &removed {
        for path in [
            document["path"].as_str(),
            document["tex_source"]["path"].as_str(),
            document["html"]["path"].as_str(),
        ]
        .into_iter()
        .flatten()
        {
            let resolved = local(root, path)?;
            ensure!(
                resolved == root.join(path) && resolved != dir && resolved.starts_with(&dir),
                "Superseded arXiv asset must be inside its paper directory without symlinks: {path}"
            );
            superseded.push(resolved);
        }
    }
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    let backup = (!superseded.is_empty())
        .then(|| tempfile::tempdir_in(&dir))
        .transpose()?;
    let mut next = c.clone();
    if next["papers"][key]["sources"]["arxiv"].is_null() {
        next["papers"][key]["sources"]["arxiv"] = arxiv::Reference {
            id: id.into(),
            version: None,
        }
        .url()
        .into();
    }
    let docs = next["papers"][key]["documents"]
        .as_sequence_mut()
        .context("Expected documents")?;
    docs.retain(|d| !removed.contains(d));
    let mut d = Mapping::new();
    for (k, v) in [
        ("path", relative.clone()),
        ("version", format!("arXiv v{version}")),
        ("source", format!("https://arxiv.org/pdf/{id}v{version}")),
    ] {
        d.insert(k.into(), v.into());
    }
    d.insert(
        "arxiv".into(),
        documents::metadata(&arxiv::Reference {
            id: id.into(),
            version: Some(version),
        }),
    );
    if let Some((_, hash)) = staged_source {
        let reference = arxiv::Reference {
            id: id.into(),
            version: Some(version),
        };
        d.insert(
            "tex_source".into(),
            source::metadata(&source::relative_dir(p, &reference)?, &reference, hash),
        );
    }
    let reference = arxiv::Reference {
        id: id.into(),
        version: Some(version),
    };
    let html_path = match html {
        Some(markdown) => {
            let path = crate::html::relative_path(p, &reference)?;
            d.insert(
                "html".into(),
                crate::html::metadata(&reference, markdown.map(|_| path.as_str())),
            );
            markdown.map(|m| (root.join(&path), m))
        }
        None => None,
    };
    docs.push(Value::Mapping(d));
    let source_destination = if let Some((source_staged, _)) = staged_source {
        let reference = arxiv::Reference {
            id: id.into(),
            version: Some(version),
        };
        let destination = root.join(source::relative_dir(p, &reference)?);
        ensure!(
            !destination.exists(),
            "Source destination already exists: {}",
            destination.display()
        );
        fs::create_dir_all(destination.parent().context("Source has no parent")?)?;
        fs::rename(source_staged, &destination)?;
        Some(destination)
    } else {
        None
    };
    let undo_source = |source: &Option<std::path::PathBuf>| -> Result<()> {
        if let Some(path) = source {
            fs::remove_dir_all(path)?;
        }
        Ok(())
    };
    if let Some((path, markdown)) = &html_path
        && let Err(error) = crate::html::install(path, markdown)
    {
        undo_source(&source_destination)?;
        return Err(error);
    }
    let undo_html = || -> Result<()> {
        if let Some((path, _)) = &html_path {
            crate::html::uninstall(path)?;
        }
        Ok(())
    };
    if let Err(error) = staged.persist_noclobber(&destination) {
        undo_html()?;
        undo_source(&source_destination)?;
        return Err(error.into());
    }
    let mut hidden = Vec::new();
    let result = (|| {
        if let Some(backup) = &backup {
            for (index, path) in superseded.iter().enumerate() {
                let saved = backup.path().join(index.to_string());
                fs::rename(path, &saved)?;
                hidden.push((path, saved));
            }
        }
        ensure!(
            fs::read(root.join("catalogue.yaml"))? == original,
            "catalogue.yaml changed; retry"
        );
        save(root, &next)
    })();
    if let Err(error) = result {
        for (path, saved) in hidden.into_iter().rev() {
            if let Err(restore) = crate::store::move_new(&saved, path) {
                let recovery = backup.map(tempfile::TempDir::keep);
                anyhow::bail!(
                    "{error:#}. Could not restore {}: {restore:#}. Recovery directory: {recovery:?}",
                    path.display()
                );
            }
        }
        fs::remove_file(&destination)?;
        undo_html()?;
        undo_source(&source_destination)?;
        return Err(error);
    }
    *c = next;
    Ok(())
}
/// The highest arXiv revision of `id` among a paper's documents; 0 when none.
pub(crate) fn local_version(paper: &Value, id: &str) -> Result<u32> {
    Ok(seq(&paper["documents"])?
        .iter()
        .map(|d| documents::arxiv(paper, d))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .filter(|r| r.id == id)
        .filter_map(|r| r.version)
        .max()
        .unwrap_or(0))
}
pub(crate) fn install_revision(
    root: &Path,
    c: &mut Value,
    key: &str,
    id: &str,
    version: u32,
    feed: &str,
    replace: bool,
) -> Result<()> {
    let dir = local(root, text(&c["papers"][key]["directory"])?)?;
    let staged = tempfile::NamedTempFile::new_in(&dir)?;
    curl(
        root,
        &format!("https://arxiv.org/pdf/{id}v{version}"),
        Some(staged.path()),
    )?;
    validate_pdf(root, staged.path())?;
    let reference = arxiv::Reference {
        id: id.to_owned(),
        version: Some(version),
    };
    let source_stage = tempfile::tempdir_in(dir)?;
    let extracted = source_stage.path().join("extracted");
    let source_hash = source::download(root, &reference, &extracted)?;
    if source_hash.is_none() {
        println!("{key}: no TeX source available for v{version}");
    }
    // arXiv makes HTML from the TeX source, so a revision without one has none.
    let html = match source_hash {
        Some(_) => crate::html::fetch(root, &reference)?,
        None => None,
    };
    // Capture the revision's actual metadata before older PDFs can be
    // pruned. The preferred citation remains the user's selected version.
    let paper = &c["papers"][key];
    let meta = arxiv::metadata_for(feed, &reference)?;
    let citation_path = local(root, text(&paper["citation"])?)?;
    let preferred = fs::read_to_string(&citation_path)?;
    let cite_key = crate::bib::single(&preferred, "preferred citation")?.key;
    let mut history = crate::citations::History::load(root, paper)?;
    let mut with_revision = paper.clone();
    with_revision["documents"]
        .as_sequence_mut()
        .context("Expected documents")?
        .push(serde_yaml::to_value(
            serde_json::json!({"source":reference.pdf_url()}),
        )?);
    history.add(
        &crate::add::bibtex(&cite_key, &meta),
        Some(&format!("{}v{version}", reference.url())),
        &with_revision,
    )?;
    let archive_path = crate::citations::history_path(root, paper)?;
    let archive_before = if archive_path.exists() {
        Some(fs::read(&archive_path)?)
    } else {
        None
    };
    crate::citations::install(root, paper, &history, &preferred)?;
    if let Err(error) = install_pdf(
        root,
        c,
        key,
        id,
        version,
        staged,
        source_hash.as_deref().map(|h| (extracted.as_path(), h)),
        html.as_ref().map(Option::as_deref),
        replace,
    ) {
        crate::citations::restore(&archive_path, archive_before.as_deref())?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save;
    use std::io::Write;
    #[test]
    fn atom_versions_and_api_errors() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>http://arxiv.org/abs/2211.15899v12</id></entry></feed>"#;
        assert_eq!(latest(xml).unwrap()["2211.15899"], 12);
        assert!(
            latest(&xml.replace(
                "http://arxiv.org/abs/2211.15899v12",
                "http://arxiv.org/api/errors#missing_id"
            ))
            .is_err()
        );
        assert!(latest("not XML").is_err());
        assert_eq!(
            arxiv_id("https://arxiv.org/abs/hep-th/9901001v2").unwrap(),
            "hep-th/9901001"
        );
    }
    fn fixture() -> (tempfile::TempDir, Value) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("paper")).unwrap();
        fs::write(dir.path().join("paper/old.pdf"), b"old preprint").unwrap();
        fs::write(dir.path().join("paper/published.pdf"), b"published").unwrap();
        let c: Value=serde_yaml::from_str(r#"{papers: {a: {title: Example, sources: {arxiv: "https://arxiv.org/abs/2211.15899"}, directory: paper, documents: [{path: paper/old.pdf, version: 'arXiv v1, date'}, {path: paper/published.pdf, version: published}]}}}"#).unwrap();
        save(dir.path(), &c).unwrap();
        (dir, c)
    }
    fn staged(root: &Path) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new_in(root.join("paper")).unwrap();
        f.write_all(b"new preprint").unwrap();
        f
    }
    #[test]
    fn retention_replacement_and_published_preservation() {
        for replace in [false, true] {
            let (root, mut c) = fixture();
            install_pdf(
                root.path(),
                &mut c,
                "a",
                "2211.15899",
                2,
                staged(root.path()),
                None,
                None,
                replace,
            )
            .unwrap();
            assert_eq!(root.path().join("paper/old.pdf").exists(), !replace);
            assert_eq!(
                fs::read(root.path().join("paper/published.pdf")).unwrap(),
                b"published"
            );
            assert_eq!(
                seq(&c["papers"]["a"]["documents"]).unwrap().len(),
                if replace { 2 } else { 3 }
            );
            assert_eq!(
                serde_yaml::from_str::<Value>(
                    &fs::read_to_string(root.path().join("catalogue.yaml")).unwrap()
                )
                .unwrap(),
                c
            );
        }
    }
    #[test]
    fn existing_destination_and_catalogue_failure_preserve_originals() {
        let (root, mut c) = fixture();
        let before = fs::read(root.path().join("catalogue.yaml")).unwrap();
        fs::write(
            root.path()
                .join("paper/Example - preprint - arXiv 2211.15899v2.pdf"),
            b"user file",
        )
        .unwrap();
        assert!(
            install_pdf(
                root.path(),
                &mut c,
                "a",
                "2211.15899",
                2,
                staged(root.path()),
                None,
                None,
                true
            )
            .is_err()
        );
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            before
        );
        assert_eq!(
            fs::read(
                root.path()
                    .join("paper/Example - preprint - arXiv 2211.15899v2.pdf")
            )
            .unwrap(),
            b"user file"
        );
        fs::remove_file(root.path().join("catalogue.yaml")).unwrap();
        fs::create_dir(root.path().join("catalogue.yaml")).unwrap();
        assert!(
            install_pdf(
                root.path(),
                &mut c,
                "a",
                "2211.15899",
                3,
                staged(root.path()),
                None,
                None,
                true
            )
            .is_err()
        );
        assert!(
            !root
                .path()
                .join("paper/Example - preprint - arXiv 2211.15899v3.pdf")
                .exists()
        );
        assert!(root.path().join("paper/old.pdf").exists());
    }
}
