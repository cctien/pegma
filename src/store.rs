//! The store holds the user's complete collection, and every shelf draws from it.
//!
//! This module finds the store (`--store`, a shelf's manifest, or user
//! configuration), creates or adopts it, and resolves where a command runs:
//! the store itself, or a shelf of it (`Collection`).
use crate::{
    run,
    shelf::{MANIFEST, Shelf, has_manifest, read_manifest},
    validate,
};
use anyhow::{Context, Result, ensure};
use serde_yaml::Value;
use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

const EMPTY: &str = "{\n  \"repositories\": {},\n  \"papers\": {}\n}\n";

pub(crate) fn load(root: &Path) -> Result<Value> {
    let path = root.join("catalogue.yaml");
    serde_yaml::from_str(
        &fs::read_to_string(&path).with_context(|| format!("Cannot read {}", path.display()))?,
    )
    .with_context(|| format!("Cannot parse {}", path.display()))
}
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut staged =
        tempfile::NamedTempFile::new_in(path.parent().context("No parent directory")?)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}
pub(crate) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Cannot read {}", path.display())),
    }
}
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}
/// `path`, written as `~/…` when under the home directory.
pub(crate) fn tilde(path: &Path) -> String {
    match home().and_then(|h| path.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}
pub(crate) fn config_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(".config")))?;
    Some(base.join("pegma/config.toml"))
}
fn expand(path: &str, base: &Path) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => base.join(path),
    }
}
pub(crate) fn read_config(file: &Path) -> Result<toml::Table> {
    let Some(bytes) = read_optional(file)? else {
        return Ok(toml::Table::new());
    };
    let parse = || -> Result<_> { Ok(std::str::from_utf8(&bytes)?.parse()?) };
    parse().with_context(|| format!("Invalid {}", file.display()))
}

fn configured_store() -> Result<Option<PathBuf>> {
    let Some(file) = config_file() else {
        return Ok(None);
    };
    let config = read_config(&file)?;
    let Some(store) = config.get("store") else {
        return Ok(None);
    };
    let store = store
        .as_str()
        .filter(|path| !path.is_empty())
        .with_context(|| format!("{}: store must be a nonempty path", file.display()))?;
    Ok(Some(expand(
        store,
        file.parent().context("No configuration directory")?,
    )))
}

fn collection_store(root: &Path) -> Result<Option<PathBuf>> {
    let path = root.join(MANIFEST);
    if !has_manifest(root)? {
        return Ok(Some(root.to_path_buf()));
    }
    let manifest = read_manifest(root)?;
    let Some(store) = manifest.get("store").filter(|store| !store.is_null()) else {
        return Ok(None);
    };
    let store = store
        .as_str()
        .filter(|path| !path.is_empty())
        .with_context(|| format!("{}: store must be a nonempty path", path.display()))?;
    Ok(Some(expand(store, root)))
}

fn validate_store(path: &Path) -> Result<PathBuf> {
    let store = path
        .canonicalize()
        .with_context(|| format!("Store not found: {}", path.display()))?;
    ensure!(
        store.join("catalogue.yaml").is_file(),
        "Not a Pegma store (no catalogue.yaml): {}",
        store.display()
    );
    ensure!(
        !has_manifest(&store)?,
        "Not a Pegma store (found shelf manifest {MANIFEST}): {}",
        store.display()
    );
    Ok(store)
}

/// The explicit store, the enclosing collection's store, or the user configuration.
pub(crate) fn locate(explicit: Option<&Path>, collection: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        return validate_store(path);
    }
    if let Some(root) = collection
        && let Some(store) = collection_store(root)?
    {
        return validate_store(&store);
    }
    let store = configured_store()?
        .context("No Pegma store configured: create one with `pegma store init <directory>`, set PEGMA_STORE, or pass --store")?;
    validate_store(&store)
}
pub(crate) fn relative(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut path = PathBuf::new();
    for _ in common..from.len() {
        path.push(Component::ParentDir);
    }
    for part in &to[common..] {
        path.push(part);
    }
    path
}

// Creating the store -----------------------------------------------------------

fn save_config(store: &Path) -> Result<()> {
    let file = config_file().context("Cannot find the user configuration directory")?;
    fs::create_dir_all(file.parent().context("No parent")?)?;
    let mut config = read_config(&file)?;
    store.to_str().context("Non-UTF8 store path")?;
    // Written as ~/… under the home directory, so the file reads the same on any machine.
    config.insert("store".into(), tilde(store).into());
    write(&file, toml::to_string(&config)?.as_bytes())?;
    println!("Default store recorded in {}", file.display());
    Ok(())
}
const README: &str = "# Pegma store

The complete collection of papers and code that Pegma shelves draw from.
`pegma refresh` updates a local shelf from its definition in the store.

- `catalogue.yaml`: bibliographic metadata and abstracts for every paper, the
  repositories, and paper–code links.
- `papers/<id>/`: imported documents, source bundles, and citations.
- `code/<repository>/`: upstream repositories as Git submodules.
- `shelves/<id>.yaml`: paper and repository selections for each shelf.

Change metadata with Pegma commands, from here or from any shelf. On another
machine, `git clone --recurse-submodules` restores the store with its code.
";
/// Create the store in `dir` (or adopt an existing collection) and make it the default.
pub(crate) fn store_init(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let dir = dir.canonicalize()?;
    ensure!(
        !has_manifest(&dir)?,
        "{} is a shelf, not a store",
        dir.display()
    );
    if dir.join("catalogue.yaml").is_file() {
        validate(&dir, &load(&dir)?)?;
        println!("Using the collection in {} as the store", dir.display());
    } else {
        if run(&dir, &["git", "rev-parse", "--show-toplevel"])
            .map(|top| Path::new(top.trim()) != dir)
            .unwrap_or(true)
        {
            run(&dir, &["git", "init", "-q"])?;
        }
        fs::write(dir.join("catalogue.yaml"), EMPTY)?;
        if !dir.join("README.md").exists() {
            fs::write(dir.join("README.md"), README)?;
        }
        run(&dir, &["git", "add", "--", "catalogue.yaml", "README.md"])?;
        match crate::git::commit(&dir, "Create Pegma store", &[]) {
            Ok(_) => println!("Created a store in {}", dir.display()),
            Err(_) => println!(
                "Created a store in {}; commit it once git user.name and user.email are set",
                dir.display()
            ),
        }
    }
    crate::publish::guard(&dir, true)?;
    save_config(&dir)
}

/// Clone only into a missing or empty destination. Report whether a clone was needed.
pub(crate) fn clone_missing(destination: &Path, source: &str, dry_run: bool) -> Result<bool> {
    match fs::symlink_metadata(destination) {
        Ok(_) if destination.join("catalogue.yaml").is_file() => return Ok(false),
        Ok(metadata) => ensure!(
            metadata.is_dir() && fs::read_dir(destination)?.next().is_none(),
            "Store clone destination must be empty: {}",
            destination.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot inspect {}", destination.display()));
        }
    }
    if dry_run {
        println!("Clone the store into {} (preview)", destination.display());
        return Ok(true);
    }
    let parent = destination
        .parent()
        .context("Store destination has no parent")?;
    fs::create_dir_all(parent)?;
    let staged = tempfile::Builder::new()
        .prefix(".pegma-store-")
        .tempdir_in(parent)?;
    println!("Cloning the store into {}", destination.display());
    crate::git::stream(
        &std::env::current_dir()?,
        &[
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=30",
            "clone",
            "--no-recurse-submodules",
            "--",
            source,
            staged.path().to_str().context("Non-UTF8 store path")?,
        ],
    )
    .with_context(|| format!("Cannot clone the store into {}", destination.display()))?;
    let staged_root = validate_store(staged.path())?;
    let catalogue = load(&staged_root)?;
    validate(&staged_root, &catalogue)?;
    crate::shelf::definitions::check(&staged_root, &catalogue)?;
    crate::lfs::hydrate(&staged_root)?;
    place_checkout(&staged_root, destination)
        .with_context(|| format!("Cannot place the store in {}", destination.display()))?;
    println!("Cloned the store into {}", destination.display());
    Ok(true)
}

pub(crate) fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

pub(crate) fn place_checkout(staged: &Path, dir: &Path) -> Result<()> {
    match fs::symlink_metadata(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(move_new(staged, dir)?);
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) => ensure!(
            metadata.is_dir() && fs::read_dir(dir)?.next().is_none(),
            "Checkout destination must be an empty directory"
        ),
    }
    // Preserve the directory itself when it is the caller's working directory.
    let mut entries = fs::read_dir(staged)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<Vec<_>>>()?;
    // Discovery uses the catalogue to identify the collection.
    entries.sort_by_key(|entry| entry == "catalogue.yaml");
    for (index, entry) in entries.iter().enumerate() {
        if let Err(error) = move_new(&staged.join(entry), &dir.join(entry)) {
            for moved in entries[..index].iter().rev() {
                move_new(&dir.join(moved), &staged.join(moved))
                    .with_context(|| format!("Cannot undo checkout placement after {error}"))?;
            }
            return Err(error.into());
        }
    }
    Ok(())
}
/// Where a command runs: the store itself, or a shelf viewing it. A collection
/// without a manifest is a store.
pub(crate) enum Collection {
    Store(PathBuf),
    Shelf(Shelf),
}
impl Collection {
    /// The nearest store or shelf at or above `cwd`; with `--in-store`, the store
    /// (of that shelf, if any).
    pub fn resolve(explicit: Option<&Path>, in_store: bool, cwd: &Path) -> Result<Self> {
        if in_store {
            let collection = crate::discover_root(cwd).ok();
            return Ok(Self::Store(locate(explicit, collection.as_deref())?));
        }
        let root = crate::discover_root(cwd)?;
        Ok(match Shelf::open(&root, explicit)? {
            Some(shelf) => Self::Shelf(shelf),
            None => Self::Store(locate(explicit, Some(&root))?),
        })
    }
    /// Where reading commands run: the shelf's view, or the store.
    pub fn root(&self) -> &Path {
        match self {
            Self::Store(root) => root,
            Self::Shelf(shelf) => &shelf.root,
        }
    }
    pub fn store(&self) -> &Path {
        match self {
            Self::Store(root) => root,
            Self::Shelf(shelf) => &shelf.store,
        }
    }
    pub fn shelf(&self) -> Option<&Shelf> {
        match self {
            Self::Store(_) => None,
            Self::Shelf(shelf) => Some(shelf),
        }
    }
    pub fn require_shelf(&self) -> Result<&Shelf> {
        self.shelf().with_context(|| {
            format!("Not in a shelf (no {MANIFEST}); create one with `pegma shelf create <id>`")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_paths_between_directories() {
        assert_eq!(
            relative(Path::new("/a/b/p"), Path::new("/a/b/s")),
            PathBuf::from("../s")
        );
        assert_eq!(
            relative(Path::new("/a/p"), Path::new("/a/p/s")),
            PathBuf::from("s")
        );
    }
}
