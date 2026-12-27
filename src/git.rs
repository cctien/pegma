//! Git commands and the collection write lock.
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

/// Pegma's private state shared by all worktrees of this repository.
pub(crate) fn private_dir(root: &Path) -> Result<std::path::PathBuf> {
    let git_dir = run(
        root,
        &[
            "git",
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ],
    )?;
    Ok(Path::new(git_dir.trim()).join("pegma"))
}

pub(crate) fn run(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new(args[0])
        .args(&args[1..])
        .current_dir(root)
        .output()
        .with_context(|| format!("Cannot run {}", args[0]))?;
    ensure!(
        output.status.success(),
        "{} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

/// Run Git with its terminal streams so progress and errors appear as they happen.
pub(crate) fn stream(root: &Path, args: &[&str]) -> Result<()> {
    let status = Command::new("git")
        .args(args)
        .current_dir(root)
        .status()
        .context("Cannot run git")?;
    ensure!(status.success(), "Git failed with {status}");
    Ok(())
}

/// Uncommitted changes, one `git status --porcelain` line each. Build artifacts
/// such as `__pycache__` inside code submodules do not count.
pub(crate) fn changes(root: &Path) -> Result<Vec<String>> {
    Ok(run(
        root,
        &[
            "git",
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--ignore-submodules=untracked",
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect())
}
pub(crate) fn clean(root: &Path) -> Result<()> {
    ensure!(
        changes(root)?.is_empty(),
        "Commit or stash changes in {} before updating",
        root.display()
    );
    Ok(())
}
pub(crate) fn has_upstream(root: &Path) -> bool {
    run(root, &["git", "rev-parse", "--abbrev-ref", "@{u}"]).is_ok()
}
/// Whether the last fetched upstream has commits outside the local branch.
pub(crate) fn upstream_ahead(root: &Path) -> Result<bool> {
    Ok(has_upstream(root)
        && !run(root, &["git", "rev-list", "-n", "1", "HEAD..@{upstream}"])?
            .trim()
            .is_empty())
}
/// Minimum file size in bytes for automatic Git LFS tracking.
pub(crate) const LARGE: u64 = 50 * 1024 * 1024;

/// Files of at least LARGE bytes that Git LFS does not store: all of them, or
/// only those not yet committed.
pub(crate) fn large_outside_lfs(root: &Path, uncommitted: bool) -> Result<Vec<(String, u64)>> {
    let args: &[&str] = if uncommitted {
        &[
            "git",
            "ls-files",
            "-z",
            "--modified",
            "--others",
            "--exclude-standard",
        ]
    } else {
        &[
            "git",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ]
    };
    large_paths(root, run(root, args)?.split('\0').filter(|p| !p.is_empty()))
}

fn large_paths<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<(String, u64)>> {
    let mut out = Vec::new();
    for path in paths {
        let Ok(meta) = std::fs::symlink_metadata(root.join(path)) else {
            continue;
        };
        if !meta.is_file() || meta.len() < LARGE {
            continue;
        }
        let filter = run(root, &["git", "check-attr", "filter", "--", path])?;
        if !filter.trim_end().ends_with(": lfs") && !out.iter().any(|(p, _)| p == path) {
            out.push((path.to_owned(), meta.len()));
        }
    }
    Ok(out)
}
/// Have Git LFS store the large files about to be committed (those under `only`,
/// when given), or refuse, saying how, when git-lfs is missing.
pub(crate) fn track_large(root: &Path, only: Option<&str>, message: &str) -> Result<()> {
    let mut large = large_outside_lfs(root, true)?;
    if let Some(dir) = only {
        large.retain(|(p, _)| p.starts_with(&format!("{dir}/")));
    }
    configure_lfs(root, &large, message).map(|_| ())
}

fn configure_lfs(root: &Path, large: &[(String, u64)], message: &str) -> Result<bool> {
    if large.is_empty() {
        return Ok(false);
    }
    let list: Vec<String> = large
        .iter()
        .map(|(p, n)| format!("{p} ({} MB)", n / (1024 * 1024)))
        .collect();
    if run(root, &["git", "lfs", "version"]).is_err() {
        let quoted: Vec<String> = large.iter().map(|(p, _)| format!("'{p}'")).collect();
        anyhow::bail!(
            "Too large to commit without Git LFS: {}. Install git-lfs, then in {}: git lfs install --local && git lfs track --filename {} && git add -- .gitattributes && pegma commit -m '{message}'",
            list.join(", "),
            root.display(),
            quoted.join(" ")
        );
    }
    // Pegma's pre-push hook runs Git LFS's, which would otherwise refuse to install.
    if crate::publish::guards_push(root) {
        run(root, &["git", "lfs", "install", "--local", "--skip-repo"])?;
    } else {
        run(root, &["git", "lfs", "install", "--local"])?;
    }
    for (path, _) in large {
        run(root, &["git", "lfs", "track", "--filename", path])?;
    }
    println!("Stored with Git LFS: {}", list.join(", "));
    Ok(true)
}
/// Every change in `root` as (status, path), untracked files listed one by one and
/// untracked files inside submodules left out; a rename gives its new path.
pub(crate) fn entries(root: &Path) -> Result<Vec<(String, String)>> {
    let listing = run(
        root,
        &[
            "git",
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=untracked",
        ],
    )?;
    let mut out = Vec::new();
    let mut fields = listing.split('\0').filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        let (status, path) = field.split_at_checked(3).context("Bad git status output")?;
        if status.starts_with(['R', 'C']) {
            fields.next();
        }
        out.push((status.trim().to_owned(), path.to_owned()));
    }
    Ok(out)
}
/// `git status --porcelain` lines for `paths` alone (literal paths, untracked files
/// included, untracked files inside submodules not).
pub(crate) fn changes_in(root: &Path, paths: &[&str]) -> Result<Vec<String>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "git",
        "--no-optional-locks",
        "--literal-pathspecs",
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--ignore-submodules=untracked",
        "--",
    ];
    args.extend(paths);
    Ok(run(root, &args)?.lines().map(str::to_owned).collect())
}
/// Commit the current state of `paths` alone, leaving every other change, staged or
/// not, as it is; returns whether there was anything to commit.
pub(crate) fn commit_paths(root: &Path, paths: &[&str], message: &str) -> Result<bool> {
    // `commit --only` refuses a path Git does not know, such as one never created.
    let mut changed = Vec::new();
    for path in paths {
        if !changes_in(root, &[path])?.is_empty() {
            changed.push(*path);
        }
    }
    if changed.is_empty() {
        return Ok(false);
    }
    let mut add = vec!["git", "--literal-pathspecs", "add", "-A", "--"];
    add.extend(&changed);
    run(root, &add)?;
    let mut only = vec!["--only", "--"];
    only.extend(&changed);
    commit(root, message, &only)?;
    Ok(true)
}
/// Commit every change in `root`, which the caller knows were all its own; returns
/// whether there was anything to commit.
pub(crate) fn commit_all(root: &Path, message: &str) -> Result<bool> {
    if changes(root)?.is_empty() {
        return Ok(false);
    }
    track_large(root, None, message)?;
    run(root, &["git", "add", "-A"])?;
    commit(root, message, &[])?;
    Ok(true)
}
/// Commit tracked changes and files explicitly added to the index.
pub(crate) fn commit_tracked<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a str>,
    message: &str,
) -> Result<()> {
    let large = large_paths(root, paths)?;
    if configure_lfs(root, &large, message)? {
        run(root, &["git", "add", "--", ".gitattributes"])?;
    }
    run(root, &["git", "add", "-u"])?;
    commit(root, message, &[])
}
/// The trailer that marks a commit Pegma made, which `pegma push` looks for.
pub(crate) const TRAILER: &str = "Committed-by: pegma";
/// Set on Git commands Pegma runs, so its hooks let them through.
pub(crate) const MARK: &str = "PEGMA";
/// Commit what is staged (or `extra`'s paths), marked as Pegma's.
pub(crate) fn commit(root: &Path, message: &str, extra: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .args([
            "--literal-pathspecs",
            "commit",
            "-q",
            "-m",
            message,
            "-m",
            TRAILER,
        ])
        .args(extra)
        .current_dir(root)
        .env(MARK, "commit")
        .output()
        .context("Cannot run git commit")?;
    ensure!(
        output.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
// Git's private directory holds the persistent advisory lock, keeping it out of
// collection contents. The OS releases it even if the process is interrupted.
pub(crate) fn collection_lock(root: &Path) -> Result<fs::File> {
    let path = run(root, &["git", "rev-parse", "--git-path", "pegma.lock"])?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(path.trim()))
        .context("Cannot open collection write lock")?;
    file.try_lock()
        .context("Another Pegma update is running; retry when it finishes")?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn commit_paths_leaves_other_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::submodule::tests::init(root);
        for f in ["mine", "theirs", "gone"] {
            std::fs::write(root.join(f), "1").unwrap();
        }
        run(root, &["git", "add", "-A"]).unwrap();
        run(root, &["git", "commit", "-qm", "base"]).unwrap();
        std::fs::write(root.join("mine"), "2").unwrap();
        std::fs::write(root.join("theirs"), "2").unwrap();
        run(root, &["git", "add", "theirs"]).unwrap();
        std::fs::remove_file(root.join("gone")).unwrap();
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/new.md"), "n").unwrap();
        let paths = ["mine", "gone", "notes", "never-made"];
        assert!(commit_paths(root, &paths, "Mine").unwrap());
        assert!(!commit_paths(root, &paths, "Again").unwrap());
        assert_eq!(changes(root).unwrap(), ["M  theirs"]);
        let files = run(root, &["git", "show", "--name-only", "--format="]).unwrap();
        assert_eq!(files, "gone\nmine\nnotes/new.md\n");
    }
    #[test]
    fn large_files_go_to_git_lfs_or_the_commit_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::submodule::tests::init(root);
        crate::submodule::tests::commit(root, "small");
        // A sparse file: large on paper, instant to make.
        std::fs::File::create(root.join("book.pdf"))
            .unwrap()
            .set_len(LARGE + 1)
            .unwrap();
        assert_eq!(large_outside_lfs(root, true).unwrap()[0].0, "book.pdf");
        assert!(track_large(root, Some("papers"), "m").is_ok());
        if run(root, &["git", "lfs", "version"]).is_ok() {
            assert!(commit_all(root, "Add a book").unwrap());
            let attributes = std::fs::read_to_string(root.join(".gitattributes")).unwrap();
            assert!(attributes.contains("book.pdf filter=lfs"), "{attributes}");
            assert!(large_outside_lfs(root, false).unwrap().is_empty());
        } else {
            let error = commit_all(root, "Add a book").unwrap_err().to_string();
            assert!(error.contains("Install git-lfs"), "{error}");
            assert!(
                error.contains("git lfs track --filename 'book.pdf'"),
                "{error}"
            );
        }
    }
}
