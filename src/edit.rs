//! Catalogue edits: relationships, record editing, renaming and removal of papers.
use crate::{
    add, atomic_write, clean, flow, local, map, repository::Role, save, seq, text, validate,
};
use anyhow::{Context, Result, bail, ensure};
use serde_yaml::{Mapping, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, IsTerminal, Write},
    path::{Path, PathBuf},
    process::Command,
};

fn paper_exists(c: &Value, id: &str) -> Result<()> {
    crate::catalogue::require(map(&c["papers"])?, "paper", id)
}
/// Save a catalogue-only change, refusing if catalogue.yaml changed underneath us.
fn commit(root: &Path, c: &mut Value, next: Value) -> Result<()> {
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    validate(root, &next)?;
    save(root, &next)?;
    *c = next;
    Ok(())
}
fn list_mut<'a>(next: &'a mut Value, id: &str, field: &str) -> Result<&'a mut Vec<Value>> {
    next["papers"][id][field]
        .as_sequence_mut()
        .with_context(|| format!("Expected {field} list for {id}"))
}

pub fn add_methods(
    root: &Path,
    catalogue: &mut Value,
    paper: &str,
    names: &[String],
) -> Result<()> {
    paper_exists(catalogue, paper)?;
    let existing = &catalogue["papers"][paper]["methods"];
    let entries = if existing.is_null() {
        &[][..]
    } else {
        seq(existing)?.as_slice()
    };
    let methods = crate::catalogue::normalize_methods(
        entries
            .iter()
            .map(text)
            .chain(names.iter().map(|name| Ok(name.as_str()))),
    )?;
    let updated = serde_yaml::to_value(&methods)?;
    if *existing == updated {
        println!("Methods already recorded for {paper}.");
        return Ok(());
    }
    let mut next = catalogue.clone();
    next["papers"][paper]["methods"] = updated;
    commit(root, catalogue, next)?;
    println!("Methods for {paper}: {}", methods.join(", "));
    Ok(())
}

pub fn link(
    root: &Path,
    c: &mut Value,
    paper: &str,
    repo: &str,
    role: Option<Role>,
    dry_run: bool,
) -> Result<()> {
    paper_exists(c, paper)?;
    crate::catalogue::require(map(&c["repositories"])?, "repository", repo)?;
    let mut next = c.clone();
    let links = list_mut(&mut next, paper, "implementations")?;
    match links
        .iter_mut()
        .find(|l| l["repository"].as_str() == Some(repo))
    {
        Some(existing) => match role {
            Some(role) if existing["role"].as_str() != Some(role.as_str()) => {
                existing["role"] = role.as_str().into();
            }
            _ => {
                println!(
                    "{paper} already links {repo} ({}); no changes.",
                    existing["role"].as_str().unwrap_or("no role")
                );
                return Ok(());
            }
        },
        None => {
            let mut entry = Mapping::new();
            entry.insert("repository".into(), repo.into());
            entry.insert(
                "role".into(),
                role.unwrap_or(Role::Reference).as_str().into(),
            );
            links.push(Value::Mapping(entry));
        }
    }
    let role = role.unwrap_or(Role::Reference).as_str();
    if dry_run {
        validate(root, &next)?;
        println!("Would attach {repo} to {paper} ({role}).");
    } else {
        commit(root, c, next)?;
        println!("{paper} → {repo} ({role})");
    }
    Ok(())
}

pub fn detach(root: &Path, c: &mut Value, paper: &str, repo: &str, dry_run: bool) -> Result<()> {
    paper_exists(c, paper)?;
    let mut next = c.clone();
    let links = list_mut(&mut next, paper, "implementations")?;
    let before = links.len();
    links.retain(|l| l["repository"].as_str() != Some(repo));
    ensure!(links.len() < before, "{paper} does not link {repo}");
    if dry_run {
        validate(root, &next)?;
        println!("Would detach {repo} from {paper}.");
        return Ok(());
    }
    commit(root, c, next)?;
    println!("{paper} no longer links {repo}; the repository stays registered.");
    Ok(())
}

pub fn relate(
    root: &Path,
    c: &mut Value,
    paper: &str,
    others: &[String],
    both: bool,
) -> Result<()> {
    paper_exists(c, paper)?;
    let mut next = c.clone();
    let mut pairs = Vec::new();
    for other in others {
        paper_exists(c, other)?;
        ensure!(other != paper, "A paper cannot be related to itself");
        pairs.push((paper.to_owned(), other.clone()));
        if both {
            pairs.push((other.clone(), paper.to_owned()));
        }
    }
    let mut added = Vec::new();
    for (from, to) in pairs {
        let related = list_mut(&mut next, &from, "related")?;
        if !related.iter().any(|r| r.as_str() == Some(&to)) {
            related.push(to.clone().into());
            added.push(format!("{from} → {to}"));
        }
    }
    if added.is_empty() {
        println!("Already related; no changes.");
        return Ok(());
    }
    commit(root, c, next)?;
    println!("Related: {}", added.join(", "));
    Ok(())
}

pub fn unrelate(root: &Path, c: &mut Value, paper: &str, others: &[String]) -> Result<()> {
    paper_exists(c, paper)?;
    let mut next = c.clone();
    let mut removed = Vec::new();
    for other in others {
        paper_exists(c, other)?;
        for (from, to) in [(paper, other.as_str()), (other.as_str(), paper)] {
            let related = list_mut(&mut next, from, "related")?;
            let before = related.len();
            related.retain(|r| r.as_str() != Some(to));
            if related.len() < before {
                removed.push(format!("{from} → {to}"));
            }
        }
    }
    ensure!(!removed.is_empty(), "No such relationships");
    commit(root, c, next)?;
    println!("Removed: {}", removed.join(", "));
    Ok(())
}

/// Run $VISUAL, $EDITOR or vi on a file and wait for it to exit.
pub fn launch_editor(paths: &[impl AsRef<Path>]) -> Result<()> {
    run_editor(&editor(), paths)
}
fn editor() -> String {
    std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".into())
}
/// Run the editor command on files and wait for it to exit.
fn run_editor(editor: &str, paths: &[impl AsRef<Path>]) -> Result<()> {
    // The editor setting may carry arguments, as with `code --wait`.
    let status = Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$@\""))
        .arg("sh")
        .args(paths.iter().map(AsRef::as_ref))
        .status()
        .with_context(|| format!("Cannot run editor {editor}"))?;
    ensure!(status.success(), "Editor exited with {status}");
    Ok(())
}

fn ask(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    eprint!("{question} [Y/n] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(!answer.trim().to_ascii_lowercase().starts_with('n'))
}

/// Edit one paper record in $VISUAL or $EDITOR, validating before saving.
pub fn edit(root: &Path, c: &mut Value, paper: &str) -> Result<()> {
    edit_with(root, c, paper, &editor(), ask)
}

/// `edit` with the editor and the retry prompt supplied, so tests neither change
/// the environment nor wait on a terminal.
fn edit_with(
    root: &Path,
    c: &mut Value,
    paper: &str,
    editor: &str,
    mut ask: impl FnMut(&str) -> Result<bool>,
) -> Result<()> {
    paper_exists(c, paper)?;
    let mut file = tempfile::Builder::new()
        .prefix(&format!("pegma-{paper}-"))
        .suffix(".yaml")
        .tempfile()?;
    writeln!(file, "{}", flow(&c["papers"][paper], 0)?)?;
    file.as_file().sync_all()?;
    loop {
        run_editor(editor, &[file.path()]).context("Catalogue unchanged")?;
        let attempt = (|| -> Result<Value> {
            let mut record: Value = serde_yaml::from_str(&fs::read_to_string(file.path())?)?;
            ensure!(record.is_mapping(), "The paper record must be a mapping");
            if let Some(methods) = record
                .get_mut("methods")
                .filter(|methods| !methods.is_null())
            {
                *methods = serde_yaml::to_value(crate::catalogue::normalize_methods(
                    seq(methods)?.iter().map(text),
                )?)?;
            }
            let mut next = c.clone();
            next["papers"][paper] = record;
            validate(root, &next)?;
            Ok(next)
        })();
        match attempt {
            Ok(next) if next == *c => {
                println!("No changes.");
                return Ok(());
            }
            Ok(next) => {
                commit(root, c, next)?;
                println!("Saved {paper}.");
                return Ok(());
            }
            Err(error) => {
                eprintln!("Invalid record: {error:#}");
                if !ask("Edit again?")? {
                    bail!("Edit discarded; catalogue unchanged");
                }
            }
        }
    }
}

pub(crate) fn under(path: &str, dir: &str) -> bool {
    path == dir || path.starts_with(&format!("{dir}/"))
}
pub(crate) fn moved(path: &str, from: &str, to: &str) -> String {
    if under(path, from) {
        format!("{to}{}", &path[from.len()..])
    } else {
        path.to_owned()
    }
}
pub(crate) fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    out.push(dir.strip_prefix(root)?.to_path_buf());
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            walk(root, &entry.path(), out)?;
        } else {
            out.push(entry.path().strip_prefix(root)?.to_path_buf());
        }
    }
    Ok(())
}

pub(crate) struct DefinitionEdit {
    pub path: PathBuf,
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

struct Plan {
    next: Value,
    edits: Vec<DefinitionEdit>,
    directories: Vec<(String, String)>,
}

fn directory_move(paper: &Value, id: &str) -> Result<Option<(String, String)>> {
    add::key(id).map_err(anyhow::Error::msg)?;
    let source = text(&paper["directory"])?.trim_end_matches('/');
    let destination = Path::new(source).with_file_name(id);
    let destination = destination.to_str().context("Non-UTF8 paper destination")?;
    Ok((source != destination).then(|| (source.to_owned(), destination.to_owned())))
}

fn plan_paths(root: &Path, mut next: Value, directories: Vec<(String, String)>) -> Result<Plan> {
    let mut paths = BTreeMap::new();
    let mut destinations = BTreeSet::new();
    for (from, to) in &directories {
        let source = local(root, from)?;
        ensure!(
            source != root && source == root.join(from),
            "Paper directory must be a real subdirectory of the store: {from}"
        );
        ensure!(
            destinations.insert(to.to_lowercase()),
            "Several paper directories would move to {to}"
        );
        crate::rename::vacant(&root.join(to), Some(&source))
            .with_context(|| format!("Paper directory destination {to} is occupied"))?;
        let mut entries = Vec::new();
        walk(root, &source, &mut entries)?;
        for path in entries {
            let text = path.to_str().context("Non-UTF8 path")?;
            let destination = PathBuf::from(moved(text, from, to));
            ensure!(
                paths.insert(path, destination).is_none(),
                "Paper directories overlap at {from}"
            );
        }
    }
    let relocate_field = |field: &mut Value| -> Result<()> {
        if let Some(path) = field.as_str()
            && let Some(destination) = paths.get(Path::new(path.trim_end_matches('/')))
        {
            *field = destination.to_str().context("Non-UTF8 destination")?.into();
        }
        Ok(())
    };
    for record in next["papers"]
        .as_mapping_mut()
        .context("Expected papers")?
        .values_mut()
    {
        for field in ["directory", "citation"] {
            relocate_field(&mut record[field])?;
        }
        for document in record["documents"]
            .as_sequence_mut()
            .context("Expected documents")?
        {
            relocate_field(&mut document["path"])?;
            for field in ["tex_source", "html"] {
                if let Some(path) = document
                    .get_mut(field)
                    .and_then(|attachment| attachment.get_mut("path"))
                {
                    relocate_field(path)?;
                }
            }
        }
    }
    Ok(Plan {
        next,
        edits: Vec::new(),
        directories,
    })
}

fn plan_mv(root: &Path, c: &Value, old: &str, new: &str, keep_directory: bool) -> Result<Plan> {
    paper_exists(c, old)?;
    add::key(new).map_err(anyhow::Error::msg)?;
    if old != new {
        add::require_unused_id(c, new)?;
    }
    let paper = &c["papers"][old];
    let directories = if keep_directory {
        Vec::new()
    } else {
        directory_move(paper, new)?.into_iter().collect()
    };
    let mut record = paper.clone();
    if old != new
        && let Some(fields) = record.as_mapping_mut()
    {
        fields.remove("provisional");
    }
    let mut papers = Mapping::new();
    for (key, value) in map(&c["papers"])? {
        let mut value = value.clone();
        let key = if text(key)? == old {
            value = record.clone();
            Value::String(new.into())
        } else {
            key.clone()
        };
        if let Some(related) = value["related"].as_sequence_mut() {
            for r in related.iter_mut() {
                if r.as_str() == Some(old) {
                    *r = new.into();
                }
            }
        }
        papers.insert(key, value);
    }
    let mut next = c.clone();
    next["papers"] = Value::Mapping(papers);
    plan_paths(root, next, directories)
}

pub(crate) fn migrate_paper_ids(root: &Path, catalogue: &mut Value, dry_run: bool) -> Result<()> {
    let mut replacements = BTreeMap::new();
    let mut owners = BTreeMap::new();
    let mut directories = Vec::new();
    let mut next_papers = Mapping::new();
    for (key, paper) in map(&catalogue["papers"])? {
        let old = text(key)?;
        let inferred = crate::infer_ids::proposed(root, paper, false)
            .with_context(|| format!("Cannot infer the ID for {old}"))?;
        let new = inferred.id;
        if let Some(other) = owners.insert(new.clone(), old) {
            bail!(
                "Papers {other} and {old} both infer {new}. Resolve the collision before migrating"
            );
        }
        if old != new {
            replacements.insert(old.to_owned(), new.clone());
        }
        let mut record = paper.clone();
        if !inferred.provisional {
            record
                .as_mapping_mut()
                .context("Expected a paper record")?
                .remove("provisional");
        } else if old != new {
            record["provisional"] = true.into();
        }
        directories.extend(directory_move(paper, &new)?);
        next_papers.insert(new.into(), record);
    }
    for record in next_papers.values_mut() {
        for related in record["related"]
            .as_sequence_mut()
            .context("Expected related papers")?
        {
            if let Some(new) = replacements.get(text(related)?) {
                *related = new.as_str().into();
            }
        }
    }
    let mut next = catalogue.clone();
    next["papers"] = next_papers.into();
    if next == *catalogue && directories.is_empty() {
        println!("Paper IDs and directories already match the title-based rule.");
        return Ok(());
    }
    let mut plan = plan_paths(root, next, directories)?;
    plan.edits
        .extend(crate::shelf::definitions::plan_paper_renames(
            root,
            catalogue,
            &plan.next,
            &replacements,
        )?);
    for (old, new) in &replacements {
        println!("Paper ID: {old} -> {new}");
    }
    println!(
        "{} paper IDs, {} paper directories",
        replacements.len(),
        plan.directories.len()
    );
    apply_move(root, catalogue, plan, dry_run)
}

pub(crate) fn migrate_paper_directories(
    root: &Path,
    catalogue: &mut Value,
    dry_run: bool,
) -> Result<()> {
    let directories = map(&catalogue["papers"])?
        .iter()
        .map(|(id, paper)| directory_move(paper, text(id)?))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    if directories.is_empty() {
        println!("Paper directory names already match the catalogue IDs.");
        return Ok(());
    }
    let plan = plan_paths(root, catalogue.clone(), directories)?;
    println!("{} paper directories", plan.directories.len());
    apply_move(root, catalogue, plan, dry_run)
}

fn mv(
    root: &Path,
    c: &mut Value,
    old: &str,
    new: &str,
    keep_directory: bool,
    dry: bool,
) -> Result<()> {
    let plan = plan_mv(root, c, old, new, keep_directory)?;
    if plan.next == *c {
        println!("Paper ID is already {new}.");
        return Ok(());
    }
    if old != new {
        println!("Paper ID: {old} -> {new}");
    }
    apply_move(root, c, plan, dry)?;
    if !dry && old != new {
        println!("Renamed {old} to {new}.");
    }
    Ok(())
}

fn apply_move(root: &Path, catalogue: &mut Value, plan: Plan, dry_run: bool) -> Result<()> {
    for (from, to) in &plan.directories {
        println!("Directory: {from} -> {to}");
    }
    for edit in &plan.edits {
        println!("Update: {}", edit.path.strip_prefix(root)?.display());
    }
    if dry_run {
        println!("Preview only; no files changed.");
        return Ok(());
    }
    clean(root)?;
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *catalogue,
        "catalogue.yaml changed; retry"
    );
    let mut written = Vec::new();
    let mut renamed = Vec::new();
    let outcome = (|| -> Result<()> {
        for edit in &plan.edits {
            ensure!(
                fs::read(&edit.path)? == edit.before,
                "{} changed; retry",
                edit.path.display()
            );
            atomic_write(&edit.path, &edit.after)?;
            written.push(edit);
        }
        for (from, to) in &plan.directories {
            crate::store::move_new(&root.join(from), &root.join(to))?;
            renamed.push((from, to));
        }
        validate(root, &plan.next)?;
        save(root, &plan.next)
    })();
    if let Err(error) = outcome {
        for (from, to) in renamed.into_iter().rev() {
            crate::store::move_new(&root.join(to), &root.join(from))
                .context("Rename failed and could not be undone; restore with git")?;
        }
        for edit in written {
            atomic_write(&edit.path, &edit.before)?;
        }
        return Err(error.context("Rename failed; changes rolled back"));
    }
    *catalogue = plan.next;
    Ok(())
}

pub(crate) fn infer_move(
    root: &Path,
    catalogue: &mut Value,
    old: &str,
    keep_directory: bool,
    dry_run: bool,
) -> Result<String> {
    paper_exists(catalogue, old)?;
    let new = crate::infer_ids::proposed(root, &catalogue["papers"][old], false)?.id;
    mv(root, catalogue, old, &new, keep_directory, dry_run)?;
    Ok(new)
}

/// Keep papers' provisional IDs, which Pegma chose, as they are.
pub fn name(root: &Path, c: &mut Value, ids: &[String]) -> Result<()> {
    let mut next = c.clone();
    for id in ids {
        paper_exists(c, id)?;
        let record = next["papers"][id.as_str()]
            .as_mapping_mut()
            .context("Expected a paper record")?;
        if record.remove("provisional").is_some() {
            println!("Kept {id} as its ID");
        } else {
            println!("{id} is already settled");
        }
    }
    commit(root, c, next)
}
pub fn rm(root: &Path, c: &mut Value, id: &str, code: bool, dry: bool) -> Result<()> {
    paper_exists(c, id)?;
    let paper = &c["papers"][id];
    let dir = text(&paper["directory"])?.trim_end_matches('/').to_owned();
    for (key, other) in map(&c["papers"])? {
        if text(key)? == id {
            continue;
        }
        for field in ["directory", "citation"] {
            ensure!(
                !under(text(&other[field])?, &dir),
                "{dir} is also used by paper {}; edit the catalogue by hand",
                text(key)?
            );
        }
    }
    let mut next = c.clone();
    next["papers"]
        .as_mapping_mut()
        .context("Expected papers")?
        .remove(id);
    let mut unrelated = Vec::new();
    for (key, other) in next["papers"].as_mapping_mut().context("Expected papers")? {
        if let Some(related) = other["related"].as_sequence_mut() {
            let before = related.len();
            related.retain(|r| r.as_str() != Some(id));
            if related.len() < before {
                unrelated.push(text(key)?.to_owned());
            }
        }
    }
    let mut orphans = Vec::new();
    for link in seq(&paper["implementations"])? {
        let repo = text(&link["repository"])?;
        let shared = map(&next["papers"])?.values().any(|p| {
            p["implementations"]
                .as_sequence()
                .is_some_and(|l| l.iter().any(|x| x["repository"].as_str() == Some(repo)))
        });
        if !shared {
            orphans.push((
                repo.to_owned(),
                text(&c["repositories"][repo]["path"])?.to_owned(),
            ));
        }
    }
    let mut remove = vec![dir.clone()];
    if code {
        for (repo, path) in &orphans {
            next["repositories"]
                .as_mapping_mut()
                .context("Expected repositories")?
                .remove(repo.as_str());
            remove.push(path.clone());
        }
    }
    println!("Remove paper {id} and {dir}/");
    if !unrelated.is_empty() {
        println!("Remove from related lists of: {}", unrelated.join(", "));
    }
    for (repo, path) in &orphans {
        if code {
            println!("Remove repository {repo} and {path}/ (no other paper links it)");
        } else {
            println!(
                "Keep repository {repo} ({path}); no other paper links it. Pass --code to remove it too."
            );
        }
    }
    if dry {
        println!("Preview only; no files changed.");
        return Ok(());
    }
    clean(root)?;
    commit(root, c, next)?;
    for path in &remove {
        if crate::submodule::pinned(root, path)?.is_some() {
            // Keeps the module's Git directory, so the removal can still be undone.
            crate::run(root, &["git", "rm", "-q", "-f", "--", path])?;
        } else {
            fs::remove_dir_all(local(root, path)?)?;
        }
    }
    println!("Removed {id}.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run;
    fn fixture() -> (tempfile::TempDir, Value) {
        let root = tempfile::tempdir().unwrap();
        run(root.path(), &["git", "init", "-q"]).unwrap();
        run(root.path(), &["git", "config", "user.name", "T"]).unwrap();
        run(
            root.path(),
            &["git", "config", "user.email", "t@example.invalid"],
        )
        .unwrap();
        for dir in ["papers/old/source/x", "papers/b", "code/R", "code/S"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        for (path, body) in [
            ("papers/old/citation.bib", "@misc{old, title={Old}}"),
            (
                "papers/old/README.md",
                "# old\n\n[Catalogue record](../../catalogue.yaml) (`papers.old`)\n[pdf](paper.pdf#page=2)\n",
            ),
            ("papers/old/paper.pdf", "pdf"),
            ("papers/old/source/x/main.tex", "tex"),
            ("papers/b/citation.bib", "@misc{b, title={B}}"),
            (
                "papers/b/README.md",
                "See [old](../old/README.md) and [its PDF](/papers/old/paper.pdf).\n",
            ),
            ("code/R/x", "r"),
            ("code/S/x", "s"),
        ] {
            fs::write(root.path().join(path), body).unwrap();
        }
        let c: Value = serde_yaml::from_str(r#"{repositories: {R: {path: code/R, url: "https://github.com/o/r.git"}, S: {path: code/S, url: "https://github.com/o/s.git"}}, papers: {
            old: {title: Old, directory: papers/old, citation: papers/old/citation.bib, sources: {}, documents: [{path: papers/old/paper.pdf, version: published, original_path: papers/old/paper.pdf}], implementations: [{repository: R, role: official}, {repository: S, role: reference}], related: [b]},
            b: {title: B, directory: papers/b, citation: papers/b/citation.bib, sources: {}, documents: [], implementations: [{repository: S, role: official}], related: [old]}}}"#).unwrap();
        save(root.path(), &c).unwrap();
        run(root.path(), &["git", "add", "."]).unwrap();
        run(root.path(), &["git", "commit", "-qm", "fixture"]).unwrap();
        (root, c)
    }
    #[test]
    fn relationships_are_edited_without_duplicates() {
        let (root, mut c) = fixture();
        link(root.path(), &mut c, "b", "R", None, false).unwrap();
        link(root.path(), &mut c, "b", "R", None, false).unwrap();
        link(root.path(), &mut c, "b", "R", Some(Role::Official), false).unwrap();
        assert_eq!(
            c["papers"]["b"]["implementations"]
                .as_sequence()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(c["papers"]["b"]["implementations"][1]["role"], "official");
        assert!(link(root.path(), &mut c, "b", "missing", None, false).is_err());
        detach(root.path(), &mut c, "b", "R", false).unwrap();
        assert!(detach(root.path(), &mut c, "b", "R", false).is_err());
        unrelate(root.path(), &mut c, "old", &["b".into()]).unwrap();
        assert!(
            c["papers"]["b"]["related"]
                .as_sequence()
                .unwrap()
                .is_empty()
        );
        relate(root.path(), &mut c, "old", &["b".into()], true).unwrap();
        assert_eq!(c["papers"]["b"]["related"][0], "old");
        assert!(relate(root.path(), &mut c, "old", &["old".into()], false).is_err());
        let saved: Value =
            serde_yaml::from_str(&fs::read_to_string(root.path().join("catalogue.yaml")).unwrap())
                .unwrap();
        assert_eq!(saved, c);
    }
    #[test]
    fn mv_updates_catalogue_paths_and_preserves_user_markdown() {
        let (root, mut c) = fixture();
        assert!(mv(root.path(), &mut c, "old", "b", false, true).is_err());
        assert!(mv(root.path(), &mut c, "old", "Bad Id", false, true).is_err());
        mv(root.path(), &mut c, "old", "renamed", false, false).unwrap();
        let r = root.path();
        assert!(!r.join("papers/old").exists());
        assert_eq!(
            fs::read_to_string(r.join("papers/renamed/source/x/main.tex")).unwrap(),
            "tex"
        );
        let p = &c["papers"]["renamed"];
        assert_eq!(p["citation"], "papers/renamed/citation.bib");
        assert_eq!(p["documents"][0]["path"], "papers/renamed/paper.pdf");
        assert_eq!(p["documents"][0]["original_path"], "papers/old/paper.pdf");
        assert_eq!(c["papers"]["b"]["related"][0], "renamed");
        assert_eq!(map(&c["papers"]).unwrap().keys().next().unwrap(), "renamed");
        let moved = fs::read_to_string(r.join("papers/renamed/README.md")).unwrap();
        assert!(moved.contains("[pdf](paper.pdf#page=2)"));
        assert_eq!(
            fs::read_to_string(r.join("papers/b/README.md")).unwrap(),
            "See [old](../old/README.md) and [its PDF](/papers/old/paper.pdf).\n"
        );
    }
    #[test]
    fn rm_removes_paper_references_and_optionally_orphaned_code() {
        let (root, mut c) = fixture();
        rm(root.path(), &mut c, "old", false, true).unwrap();
        assert!(root.path().join("papers/old").exists());
        rm(root.path(), &mut c, "old", true, false).unwrap();
        assert!(!root.path().join("papers/old").exists());
        assert!(!root.path().join("code/R").exists());
        assert!(root.path().join("code/S").exists());
        assert!(c["papers"]["old"].is_null());
        assert!(c["repositories"]["R"].is_null());
        assert!(
            c["papers"]["b"]["related"]
                .as_sequence()
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn edit_validates_and_saves() {
        let (root, mut c) = fixture();
        let script = root.path().join("editor.sh");
        fs::write(
            &script,
            "#!/bin/sh\nsed -i 's/\"title\": \"B\"/\"title\": \"Better\"/' \"$1\"\n",
        )
        .unwrap();
        run(root.path(), &["chmod", "+x", script.to_str().unwrap()]).unwrap();
        let editor = script.to_str().unwrap();
        edit_with(root.path(), &mut c, "b", editor, |_| Ok(false)).unwrap();
        assert_eq!(c["papers"]["b"]["title"], "Better");
        fs::write(
            &script,
            "#!/bin/sh\nsed -i 's/papers\\/b\\/citation.bib/missing.bib/' \"$1\"\n",
        )
        .unwrap();
        assert!(edit_with(root.path(), &mut c, "b", editor, |_| Ok(false)).is_err());
        assert_eq!(c["papers"]["b"]["title"], "Better");
    }
}
