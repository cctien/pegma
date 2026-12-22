//! Download and safely unpack an arXiv revision's author source bundle, and
//! fill in what catalogued revisions lack: their sources and arXiv HTML.
use crate::{arxiv::Reference, local, map, save, select, seq, text};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Component, Path},
};

const MAX_DOWNLOAD: u64 = 100 * 1024 * 1024;
const MAX_UNPACKED: u64 = 300 * 1024 * 1024;
const MAX_FILES: usize = 2000;

pub fn relative_dir(paper: &Value, reference: &Reference) -> Result<String> {
    let base = text(&paper["directory"])?.trim_end_matches('/');
    let id = reference.id.replace('/', "-");
    Ok(format!(
        "{base}/source/arxiv-{id}v{}",
        reference.version.context("Source needs a revision")?
    ))
}

pub fn url(reference: &Reference) -> String {
    format!("https://arxiv.org/src/{}", reference.identifier())
}

fn safe_path(path: &Path) -> Result<()> {
    ensure!(!path.as_os_str().is_empty(), "Empty source path");
    ensure!(
        path.components().any(|c| matches!(c, Component::Normal(_)))
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "Unsafe source path: {}",
        path.display()
    );
    Ok(())
}

fn unpack_tar(bytes: &[u8], destination: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(bytes);
    let mut total = 0u64;
    let mut count = 0usize;
    for item in archive.entries()? {
        let mut entry = item?;
        let path = entry.path()?.into_owned();
        let kind = entry.header().entry_type();
        if kind.is_dir() && path.components().all(|c| matches!(c, Component::CurDir)) {
            continue;
        }
        safe_path(&path)?;
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Source archive contains a link or special file: {}",
            path.display()
        );
        count += 1;
        ensure!(count <= MAX_FILES, "Source archive has too many entries");
        if kind.is_dir() {
            fs::create_dir_all(destination.join(path))?;
            continue;
        }
        total = total
            .checked_add(entry.size())
            .context("Source size overflow")?;
        ensure!(
            total <= MAX_UNPACKED,
            "Source archive is too large when extracted"
        );
        let target = destination.join(path);
        ensure!(
            !target.exists(),
            "Duplicate source archive path: {}",
            target.display()
        );
        fs::create_dir_all(target.parent().context("Source has no parent")?)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(target)?;
        std::io::copy(&mut entry, &mut output)?;
    }
    ensure!(count > 0, "Source archive is empty");
    Ok(())
}

fn unpack(bytes: &[u8], destination: &Path) -> Result<()> {
    let content = if bytes.starts_with(&[0x1f, 0x8b]) {
        let decoder = GzDecoder::new(bytes);
        let mut limited = decoder.take(MAX_UNPACKED + 1);
        let mut data = Vec::new();
        limited.read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 <= MAX_UNPACKED,
            "Expanded source is too large"
        );
        data
    } else {
        ensure!(bytes.len() as u64 <= MAX_UNPACKED, "Source is too large");
        bytes.to_vec()
    };
    if content.len() >= 262 && &content[257..262] == b"ustar" {
        unpack_tar(&content, destination)
    } else {
        ensure!(!content.is_empty(), "Source is empty");
        fs::write(destination.join("main.tex"), content)?;
        Ok(())
    }
}

/// A 404 means the revision has no downloadable source (for example a PDF-only paper).
pub fn download(root: &Path, reference: &Reference, destination: &Path) -> Result<Option<String>> {
    let archive = tempfile::NamedTempFile::new_in(root)?;
    if !crate::net::fetch_with(
        root,
        &url(reference),
        archive.path(),
        &["--max-filesize", &MAX_DOWNLOAD.to_string()],
    )? {
        return Ok(None);
    }
    let size = archive.as_file().metadata()?.len();
    ensure!(
        size > 0 && size <= MAX_DOWNLOAD,
        "Source download has invalid size: {size}"
    );
    let bytes = fs::read(archive.path())?;
    fs::create_dir_all(destination)?;
    unpack(&bytes, destination)?;
    Ok(Some(
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    ))
}

pub fn metadata(path: &str, reference: &Reference, sha256: &str) -> Value {
    let mut m = Mapping::new();
    m.insert("path".into(), path.into());
    m.insert("url".into(), url(reference).into());
    m.insert("sha256".into(), sha256.into());
    Value::Mapping(m)
}

pub fn validate(root: &Path, paper: &Value, document: &Value, reference: &Reference) -> Result<()> {
    let source = &document["tex_source"];
    if source.is_null() {
        return Ok(());
    }
    let path = text(&source["path"])?;
    ensure!(
        path == relative_dir(paper, reference)?,
        "TeX source path and PDF revision disagree"
    );
    let resolved = local(root, path)?;
    ensure!(
        resolved.is_dir(),
        "TeX source path is not a directory: {path}"
    );
    ensure!(
        text(&source["url"])? == url(reference),
        "TeX source URL and PDF revision disagree"
    );
    let hash = text(&source["sha256"])?;
    ensure!(
        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid source archive SHA-256"
    );
    Ok(())
}

pub fn backfill(root: &Path, catalogue: &mut Value, dry: bool, ids: Vec<String>) -> Result<()> {
    let keys = select(map(&catalogue["papers"])?, ids)?;
    for key in keys {
        let paper = &catalogue["papers"][&key];
        let revisions: Vec<_> = seq(&paper["documents"])?
            .iter()
            .enumerate()
            .filter_map(|(i, d)| match crate::documents::arxiv(paper, d) {
                Ok(Some(r)) if d["tex_source"].is_null() => Some(Ok((i, r))),
                Ok(_) => None,
                Err(e) => Some(Err(e)),
            })
            .collect::<Result<_>>()?;
        for (index, reference) in revisions {
            let path = relative_dir(&catalogue["papers"][&key], &reference)?;
            println!(
                "{key}: {} -> {path}{}",
                reference.identifier(),
                if dry { " (preview)" } else { "" }
            );
            if dry {
                continue;
            }
            let before = fs::read(root.join("catalogue.yaml"))?;
            ensure!(
                serde_yaml::from_slice::<Value>(&before)? == *catalogue,
                "catalogue.yaml changed; retry source import"
            );
            let destination = root.join(&path);
            ensure!(
                !destination.exists(),
                "Source destination already exists: {path}"
            );
            let parent = destination.parent().context("Source has no parent")?;
            fs::create_dir_all(parent)?;
            let staged = tempfile::tempdir_in(parent)?;
            let extracted = staged.path().join("extracted");
            let Some(hash) = download(root, &reference, &extracted)? else {
                println!(
                    "{key}: no TeX source available for {}",
                    reference.identifier()
                );
                continue;
            };
            fs::rename(&extracted, &destination)?;
            let mut next = catalogue.clone();
            next["papers"][&key]["documents"][index]["tex_source"] =
                metadata(&path, &reference, &hash);
            if let Err(error) = crate::validate(root, &next) {
                fs::remove_dir_all(&destination)?;
                return Err(error);
            }
            if !matches!(fs::read(root.join("catalogue.yaml")), Ok(current) if current == before) {
                fs::remove_dir_all(&destination)?;
                anyhow::bail!("catalogue.yaml changed during source import; retry");
            }
            if let Err(error) = save(root, &next) {
                fs::remove_dir_all(&destination)?;
                return Err(error);
            }
            *catalogue = next;
        }
        html_backfill(root, catalogue, dry, &key)?;
    }
    Ok(())
}

/// Fetch arXiv HTML for a paper's revisions that have TeX source and no `html`
/// yet; arXiv converts more papers over time, so one without is asked again.
fn html_backfill(root: &Path, catalogue: &mut Value, dry: bool, key: &str) -> Result<()> {
    let paper = &catalogue["papers"][key];
    let revisions: Vec<_> = seq(&paper["documents"])?
        .iter()
        .enumerate()
        .filter(|(_, d)| !d["tex_source"].is_null() && d["html"].is_null())
        .map(|(i, d)| {
            crate::documents::arxiv(paper, d)?
                .map(|r| (i, r))
                .context("TeX source requires an arXiv PDF")
        })
        .collect::<Result<_>>()?;
    for (index, reference) in revisions {
        let path = crate::html::relative_path(&catalogue["papers"][key], &reference)?;
        println!(
            "{key}: {} HTML -> {path}{}",
            reference.identifier(),
            if dry { " (preview)" } else { "" }
        );
        if dry {
            continue;
        }
        let before = fs::read(root.join("catalogue.yaml"))?;
        ensure!(
            serde_yaml::from_slice::<Value>(&before)? == *catalogue,
            "catalogue.yaml changed; retry source import"
        );
        let Some(markdown) = crate::html::fetch(root, &reference)? else {
            println!("{key}: arXiv has no HTML for {}", reference.identifier());
            continue;
        };
        let destination = root.join(&path);
        if markdown.is_none() {
            println!(
                "{key}: arXiv's HTML for {} converted poorly; its link is kept, not its text",
                reference.identifier()
            );
        }
        if let Some(markdown) = &markdown {
            crate::html::install(&destination, markdown)?;
        }
        let undo = || -> Result<()> {
            if markdown.is_some() {
                crate::html::uninstall(&destination)?;
            }
            Ok(())
        };
        let mut next = catalogue.clone();
        next["papers"][key]["documents"][index]["html"] =
            crate::html::metadata(&reference, markdown.as_ref().map(|_| path.as_str()));
        if let Err(error) = crate::validate(root, &next) {
            undo()?;
            return Err(error);
        }
        if !matches!(fs::read(root.join("catalogue.yaml")), Ok(current) if current == before) {
            undo()?;
            anyhow::bail!("catalogue.yaml changed during source import; retry");
        }
        if let Err(error) = save(root, &next) {
            undo()?;
            return Err(error);
        }
        *catalogue = next;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_archive_preserves_files_and_rejects_links() {
        let root = tempfile::tempdir().unwrap();
        let mut builder = tar::Builder::new(Vec::new());
        let body = b"\\documentclass{article}\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "paper/main.tex", &body[..])
            .unwrap();
        unpack_tar(&builder.into_inner().unwrap(), root.path()).unwrap();
        assert_eq!(fs::read(root.path().join("paper/main.tex")).unwrap(), body);

        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_link_name("/tmp/escape").unwrap();
        header.set_cksum();
        builder.append_data(&mut header, "link", &[][..]).unwrap();
        assert!(unpack_tar(&builder.into_inner().unwrap(), root.path()).is_err());
        assert!(!root.path().join("link").exists());
        assert!(safe_path(Path::new("../escape")).is_err());
        assert!(safe_path(Path::new("/escape")).is_err());
    }
}
