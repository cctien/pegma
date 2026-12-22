//! Hydrate Git LFS pointers already present in a pulled store checkout.
use crate::git;
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

pub(crate) fn is_pointer(bytes: &[u8]) -> bool {
    bytes.len() < 1024
        && bytes.starts_with(b"version https://git-lfs.github.com/spec/v1\n")
        && bytes.split(|byte| *byte == b'\n').any(|line| {
            line.strip_prefix(b"oid sha256:")
                .is_some_and(|oid| oid.len() == 64 && oid.iter().all(u8::is_ascii_hexdigit))
        })
}

fn pointers(root: &Path) -> Result<Vec<String>> {
    let tracked = git::run(root, &["git", "ls-files", "-z"])?;
    let mut pending = Vec::new();
    for path in tracked.split('\0').filter(|path| !path.is_empty()) {
        let file = root.join(path);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot inspect {}", file.display()));
            }
        };
        // Git LFS pointer files are shorter than 1024 bytes, even with extensions.
        if !metadata.is_file() || metadata.len() >= 1024 {
            continue;
        }
        let bytes = fs::read(&file).with_context(|| format!("Cannot read {}", file.display()))?;
        if !is_pointer(&bytes) {
            continue;
        }
        let attribute = git::run(root, &["git", "check-attr", "-z", "filter", "--", path])?;
        if attribute.split('\0').nth(2) == Some("lfs") {
            pending.push(path.to_owned());
        }
    }
    Ok(pending)
}

/// Recover objects left as pointers when the current checkout skipped Git LFS downloads.
pub(crate) fn hydrate(root: &Path) -> Result<()> {
    if pointers(root)?.is_empty() {
        return Ok(());
    }
    git::run(root, &["git", "lfs", "version"])
        .with_context(|| format!("{} contains Git LFS pointers; install Git LFS and run `git lfs install` before pulling again", root.display()))?;
    ensure!(
        ["filter.lfs.process", "filter.lfs.clean"]
            .into_iter()
            .any(|key| {
                git::run(root, &["git", "config", "--get", key])
                    .is_ok_and(|value| !value.trim().is_empty())
            }),
        "Git LFS filters are missing in {}; run `git lfs install` before pulling again",
        root.display()
    );
    println!("Download missing Git LFS files in {}", root.display());
    git::stream(root, &["lfs", "pull"])
        .with_context(|| format!("Cannot download Git LFS files in {}", root.display()))?;
    let pending = pointers(root)?;
    ensure!(
        pending.is_empty(),
        "{} still contains Git LFS pointers: {}. Check Git LFS fetch filters and run `pegma pull` again",
        root.display(),
        pending.join(", ")
    );
    Ok(())
}
