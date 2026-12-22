//! Coordinate refreshes and fast-forward pulls for a store and its checked-out shelves.
use crate::{
    git, lfs,
    shelf::{self, Refresh, Shelf, ShelfCommit},
    store::Collection,
    submodule,
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeSet, fs, path::Path};

/// Require the collection to be its own Git checkout before operating on its branch.
pub(crate) fn require_checkout(root: &Path) -> Result<()> {
    let top = git::run(root, &["git", "rev-parse", "--show-toplevel"])?;
    ensure!(
        Path::new(top.trim()).canonicalize()? == root,
        "{} is not the root of its Git checkout",
        root.display()
    );
    Ok(())
}

/// Run an operation on each local shelf registered with the store.
/// A local shelf used as the invocation context can participate before its first refresh.
pub(crate) fn each_shelf(
    collection: &Collection,
    action: &str,
    mut operation: impl FnMut(&Shelf) -> Result<()>,
) -> Result<()> {
    let store = collection.store();
    let current = collection.shelf();
    let paths: BTreeSet<_> = shelf::registry(store)?
        .into_iter()
        .chain(current.map(|shelf| shelf.root.clone()))
        .collect();
    let mut seen = BTreeSet::new();
    let mut failures = Vec::new();
    for path in paths {
        let result = (|| -> Result<()> {
            let root = match path.canonicalize() {
                Ok(root) => root,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    println!(
                        "Skipped {} because its local shelf directory is missing.",
                        path.display()
                    );
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            };
            if !seen.insert(root.clone()) {
                return Ok(());
            }
            if let Some(shelf) = current.filter(|shelf| shelf.root == root) {
                return operation(shelf);
            }
            let Some(shelf) = Shelf::open(&root, None)? else {
                println!(
                    "Skipped {} because it has no shelf manifest.",
                    root.display()
                );
                return Ok(());
            };
            ensure!(
                shelf.store == store,
                "local shelf now uses store {}",
                shelf.store.display()
            );
            operation(&shelf)
        })();
        if let Err(error) = result {
            failures.push(format!("{}: {error:#}", path.display()));
        }
    }
    if !failures.is_empty() {
        bail!(
            "Some shelves could not be {action}:\n  - {}",
            failures.join("\n  - ")
        );
    }
    if seen.is_empty() {
        println!("No local shelves registered for {}.", store.display());
    }
    Ok(())
}

pub(crate) fn lock(root: &Path, dry_run: bool) -> Result<Option<fs::File>> {
    if dry_run {
        return Ok(None);
    }
    git::collection_lock(root).map(Some)
}

fn refresh_shelf(shelf: &Shelf, opts: &Refresh, message: &str) -> Result<()> {
    if opts.dry_run {
        return shelf.refresh_with(opts);
    }
    let commit = ShelfCommit::begin(&shelf.root)?;
    shelf.refresh_with(opts)?;
    println!("{} is up to date with the store", shelf.root.display());
    commit.finish(message)
}

pub(crate) fn refresh_all(collection: &Collection, opts: &Refresh, message: &str) -> Result<()> {
    let _store_lock = lock(collection.store(), opts.dry_run)?;
    each_shelf(collection, "refreshed", |shelf| {
        let _shelf_lock = lock(&shelf.root, opts.dry_run)?;
        git::clean(&shelf.root)?;
        println!("Refresh {}{}", shelf.root.display(), preview(opts.dry_run));
        refresh_shelf(shelf, opts, message)
    })
}

pub(crate) fn refresh_current(shelf: &Shelf, opts: &Refresh, message: &str) -> Result<()> {
    let _store_lock = lock(&shelf.store, opts.dry_run)?;
    let _shelf_lock = lock(&shelf.root, opts.dry_run)?;
    refresh_shelf(shelf, opts, message)
}

fn preview(dry_run: bool) -> &'static str {
    if dry_run { " (preview)" } else { "" }
}

/// The pull leaves Git to check the latest remote ancestry after fetching.
fn fast_forward(root: &Path, dry_run: bool) -> Result<()> {
    git::clean(root)?;
    ensure!(
        git::has_upstream(root),
        "{} has no upstream branch",
        root.display()
    );
    if dry_run {
        println!(
            "Fast-forward {} from its upstream (preview)",
            root.display()
        );
        return Ok(());
    }
    println!("Pulling {} from its upstream", root.display());
    git::stream(
        root,
        &[
            "-c",
            "http.lowSpeedLimit=1",
            "-c",
            "http.lowSpeedTime=30",
            "pull",
            "--ff-only",
            "--no-rebase",
            "--no-autostash",
            "--recurse-submodules=no",
        ],
    )
    .with_context(|| format!("Cannot fast-forward {} from its upstream", root.display()))?;
    println!("Updated {} from its upstream", root.display());
    Ok(())
}

pub(crate) fn pull(
    collection: &Collection,
    all_shelves: bool,
    dry_run: bool,
    message: &str,
) -> Result<()> {
    let store = collection.store();
    require_checkout(store)?;
    let _store_lock = lock(store, dry_run)?;
    // Catch local shelf changes before pulling the store for a single-shelf request.
    let current = collection.shelf().filter(|_| !all_shelves);
    let _shelf_lock = if let Some(shelf) = current {
        let held = lock(&shelf.root, dry_run)?;
        git::clean(&shelf.root)?;
        held
    } else {
        None
    };
    fast_forward(store, dry_run)?;
    let store_only = current.is_none() && !all_shelves;
    if dry_run {
        let code = if store_only {
            "all pinned code"
        } else {
            "initialised code"
        };
        println!(
            "Update {code} in {} to the store's pinned revisions (preview)",
            store.display()
        );
        println!(
            "Download any missing Git LFS files in {} (preview)",
            store.display()
        );
    } else {
        lfs::hydrate(store)?;
        println!("Updating pinned code in {}", store.display());
        submodule::update_pins(store, store_only)?;
    }
    let refresh = |shelf: &Shelf| -> Result<()> {
        if dry_run {
            println!(
                "Refresh {} from the updated store (preview)",
                shelf.root.display()
            );
            return Ok(());
        }
        println!("Refreshing {} from the store", shelf.root.display());
        refresh_shelf(shelf, &Refresh::default(), message)
    };
    if all_shelves {
        each_shelf(collection, "refreshed", |shelf| {
            let _shelf_lock = lock(&shelf.root, dry_run)?;
            git::clean(&shelf.root)?;
            refresh(shelf)
        })
    } else if let Some(shelf) = current {
        refresh(shelf)
    } else {
        Ok(())
    }
}
