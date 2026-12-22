//! The text of PDFs, as Poppler's `pdftotext` extracts it in reading order, with
//! a form feed ending each page. Extraction takes about a tenth of a second per
//! PDF, so texts are cached by the PDF's SHA-256 in the store's Git directory,
//! `pegma/text/<sha256>.txt`, where every shelf finds them; each collection's
//! `pegma/text.json` maps a PDF's path, size and modification time to its hash,
//! so an unchanged PDF is not read again. The cache is derived data: it is
//! written without a lock, each file staged and renamed into place, so two
//! commands extracting at once write the same bytes.
use crate::run;
use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::UNIX_EPOCH,
};

/// A directory in a collection's Git directory.
fn private(root: &Path, name: &str) -> Result<PathBuf> {
    let path = run(root, &["git", "rev-parse", "--git-path", name])?;
    Ok(root.join(path.trim()))
}

/// The PDF's size and modification time, which say whether it changed.
fn stamp(path: &Path) -> Result<(u64, u128)> {
    let metadata = fs::metadata(path).with_context(|| format!("Cannot read {}", path.display()))?;
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    Ok((metadata.len(), modified))
}

pub(crate) fn sha256(path: &Path) -> Result<String> {
    sha256_reader(fs::File::open(path)?)
}

pub(crate) fn sha256_reader(mut reader: impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Extract `pdf`'s text to `text`, staged beside it.
fn extract(pdf: &Path, text: &Path) -> Result<()> {
    let staged = tempfile::NamedTempFile::new_in(text.parent().context("No text directory")?)?;
    let output = Command::new("pdftotext")
        .args(["-enc", "UTF-8", "-q"])
        .arg(pdf)
        .arg(staged.path())
        .output()
        .context("Cannot run pdftotext; install Poppler")?;
    ensure!(
        output.status.success(),
        "pdftotext failed on {}: {}",
        pdf.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    staged.persist(text)?;
    Ok(())
}

/// The extracted text file of each PDF in `pdfs` (paths relative to `root`),
/// extracting those not cached, in parallel; `None` for a PDF that could not be
/// read, which is reported. `store` holds the cache.
pub fn texts(root: &Path, store: &Path, pdfs: &[String]) -> Result<Vec<Option<PathBuf>>> {
    if pdfs.is_empty() {
        return Ok(Vec::new());
    }
    let directory = private(store, "pegma/text")?;
    fs::create_dir_all(&directory)?;
    let index_path = private(root, "pegma/text.json")?;
    let mut index: serde_json::Map<String, serde_json::Value> = fs::read(&index_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let before = index.clone();
    let mut hashes = Vec::new();
    for pdf in pdfs {
        let full = root.join(pdf);
        let Ok((size, modified)) = stamp(&full) else {
            eprintln!("Cannot read {pdf}; its text is not searched");
            hashes.push(None);
            continue;
        };
        let known = &index.get(pdf.as_str()).cloned().unwrap_or_default();
        let hash = match known["sha256"].as_str() {
            Some(hash) if known["size"] == size && known["modified"] == modified.to_string() => {
                hash.to_owned()
            }
            _ => {
                let hash = sha256(&full)?;
                index.insert(
                    pdf.clone(),
                    json!({"size": size, "modified": modified.to_string(), "sha256": hash}),
                );
                hash
            }
        };
        hashes.push(Some(hash));
    }
    let missing: BTreeMap<&str, &str> = pdfs
        .iter()
        .zip(&hashes)
        .filter_map(|(pdf, hash)| Some((hash.as_deref()?, pdf.as_str())))
        .filter(|(hash, _)| !directory.join(format!("{hash}.txt")).is_file())
        .collect();
    let failed = Mutex::new(Vec::new());
    if !missing.is_empty() {
        let progress = std::io::stderr().is_terminal();
        let queue = Mutex::new(missing.iter());
        let done = Mutex::new(0usize);
        let workers = std::thread::available_parallelism().map_or(4, usize::from);
        std::thread::scope(|scope| {
            for _ in 0..workers.min(missing.len()) {
                scope.spawn(|| {
                    loop {
                        let next = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                        let Some((hash, pdf)) = next else { break };
                        let text = directory.join(format!("{hash}.txt"));
                        if let Err(error) = extract(&root.join(pdf), &text) {
                            failed
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(format!("{error:#}"));
                        }
                        let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
                        *done += 1;
                        if progress {
                            eprint!("\rExtracting PDF text: {done}/{}", missing.len());
                        }
                    }
                });
            }
        });
        if progress {
            eprintln!();
        }
    }
    for error in failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        eprintln!("{error}; its text is not searched");
    }
    if index != before {
        fs::create_dir_all(index_path.parent().context("No Git directory")?)?;
        crate::store::write(&index_path, &serde_json::to_vec(&index)?)?;
    }
    Ok(hashes
        .into_iter()
        .map(|hash| {
            let text = directory.join(format!("{}.txt", hash?));
            text.is_file().then_some(text)
        })
        .collect())
}

/// The page of each line of extracted text, from 1, and the line without the
/// form feed that ends the page before it; the form feed ending the last page
/// starts none.
pub fn pages(text: &str) -> Vec<(usize, &str)> {
    let mut page = 1;
    text.trim_end_matches(['\x0c', '\n'])
        .lines()
        .map(|line| {
            let trimmed = line.trim_start_matches('\x0c');
            page += line.len() - trimmed.len();
            (page, trimmed)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn form_feeds_end_pages() {
        assert_eq!(
            pages("one\ntwo\n\x0cthree\n\x0c\x0cfive\n\x0c"),
            [(1, "one"), (1, "two"), (2, "three"), (4, "five")]
        );
    }
}
