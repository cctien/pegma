//! Merge a paper catalogued twice (say, once from arXiv and once from OpenReview)
//! into one: files, documents, sources, methods and links.
use crate::{atomic_write, bib, clean, edit, local, map, save, seq, text, validate};
use anyhow::{Context, Result, ensure};
use serde_yaml::{Mapping, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Plan {
    next: Value,
    /// File moves into the kept paper's directory, relative to the root.
    moves: Vec<(PathBuf, PathBuf)>,
    /// Files already present, byte for byte, in the kept paper's directory.
    duplicates: Vec<PathBuf>,
    /// The other paper's directory, removed once everything is in place.
    remove: String,
    /// The kept paper's citation file, replaced when the other one cites a venue.
    citation: Option<(PathBuf, String)>,
    history: (PathBuf, Vec<u8>),
    /// What the merge leaves out, reported.
    remarks: Vec<String>,
}

fn union(keep: &Value, other: &Value, skip: &[&str]) -> Value {
    let mut out: Vec<Value> = keep.as_sequence().cloned().unwrap_or_default();
    for value in other.as_sequence().into_iter().flatten() {
        if !out.contains(value) && !value.as_str().is_some_and(|v| skip.contains(&v)) {
            out.push(value.clone());
        }
    }
    out.retain(|v| !v.as_str().is_some_and(|v| skip.contains(&v)));
    Value::Sequence(out)
}

fn plan(root: &Path, c: &Value, keep: &str, other: &str) -> Result<Plan> {
    ensure!(keep != other, "Name two different papers");
    let papers = map(&c["papers"])?;
    for id in [keep, other] {
        crate::catalogue::require(papers, "paper", id)?;
    }
    let (k, o) = (&c["papers"][keep], &c["papers"][other]);
    let keep_dir = text(&k["directory"])?.trim_end_matches('/').to_owned();
    let other_dir = text(&o["directory"])?.trim_end_matches('/').to_owned();
    ensure!(
        !edit::under(&keep_dir, &other_dir) && !edit::under(&other_dir, &keep_dir),
        "{keep_dir} and {other_dir} overlap; merge by hand"
    );
    let mut remarks = Vec::new();

    // Every file of the other paper moves to the same place in the kept directory,
    // except its citation, which is merged.
    let other_citation = text(&o["citation"])?;
    let other_history = crate::citations::history_path(root, o)?;
    let keep_history = crate::citations::history_path(root, k)?;
    let mut files = Vec::new();
    edit::walk(root, &local(root, &other_dir)?, &mut files)?;
    let (mut moves, mut duplicates) = (Vec::new(), Vec::new());
    for file in files {
        let from = file.to_str().context("Non-UTF8 path")?.to_owned();
        if root.join(&file) == other_history || from == other_citation || root.join(&file).is_dir()
        {
            continue;
        }
        let to = edit::moved(&from, &other_dir, &keep_dir);
        let target = root.join(&to);
        if target.exists() {
            ensure!(
                fs::read(&target)? == fs::read(root.join(&from))?,
                "{to} already exists with different contents; merge by hand"
            );
            duplicates.push(file.clone());
        } else {
            moves.push((file.clone(), PathBuf::from(&to)));
        }
    }

    let mut record = k.clone();
    let mut documents = seq(&k["documents"])?.to_vec();
    for d in seq(&o["documents"])? {
        let mut d = d.clone();
        d["path"] = edit::moved(text(&d["path"])?, &other_dir, &keep_dir).into();
        for field in ["tex_source", "html"] {
            if let Some(path) = d[field]["path"].as_str().map(str::to_owned) {
                d[field]["path"] = edit::moved(&path, &other_dir, &keep_dir).into();
            }
        }
        if !documents.iter().any(|e| e["path"] == d["path"]) {
            documents.push(d);
        }
    }
    record["documents"] = Value::Sequence(documents);
    let mut sources: Mapping = k["sources"].as_mapping().cloned().unwrap_or_default();
    for (key, value) in o["sources"].as_mapping().into_iter().flatten() {
        match sources.get(key) {
            Some(existing) if existing != value => remarks.push(format!(
                "sources.{} keeps {}; {}'s {} is dropped",
                text(key)?,
                text(existing)?,
                other,
                text(value)?
            )),
            Some(_) => {}
            None => {
                sources.insert(key.clone(), value.clone());
            }
        }
    }
    record["sources"] = Value::Mapping(sources);
    record["methods"] = serde_yaml::to_value(crate::catalogue::normalize_methods(
        [&k["methods"], &o["methods"]]
            .into_iter()
            .filter_map(Value::as_sequence)
            .flatten()
            .map(text),
    )?)?;
    record["related"] = union(&k["related"], &o["related"], &[keep, other]);
    let mut implementations = seq(&k["implementations"])?.to_vec();
    for link in seq(&o["implementations"])? {
        if !implementations
            .iter()
            .any(|l| l["repository"] == link["repository"])
        {
            implementations.push(link.clone());
        }
    }
    record["implementations"] = Value::Sequence(implementations);
    for field in ["venue", "abstract"] {
        if record[field].is_null() && !o[field].is_null() {
            record[field] = o[field].clone();
        }
    }

    // A citation of the published version wins over a preprint's, under the kept key.
    let read = |path: &str| -> Option<bib::Entry> {
        let body = fs::read_to_string(local(root, path).ok()?).ok()?;
        bib::entries(&body).ok()?.into_iter().next()
    };
    let citation = match (read(text(&k["citation"])?), read(other_citation)) {
        (Some(mine), Some(theirs)) if mine.cites_preprint() && !theirs.cites_preprint() => {
            remarks.push(format!(
                "citation: {other}'s published citation, keyed {}",
                mine.key
            ));
            Some((
                PathBuf::from(text(&k["citation"])?),
                bib::upgraded(&mine, theirs).render(),
            ))
        }
        _ => None,
    };

    let mut history = crate::citations::History::load(root, k)?;
    history.absorb(&crate::citations::History::load(root, o)?)?;
    if let Some((_, body)) = &citation {
        let entry = bib::single(body, "merged preferred citation")?;
        let source = entry.get("url");
        history.preferred = history.add(body, source.as_deref(), &record)?;
    }
    let history = (keep_history, history.render()?);
    let mut papers = Mapping::new();
    for (key, value) in map(&c["papers"])? {
        let id = text(key)?;
        if id == other {
            continue;
        }
        let mut value = if id == keep {
            record.clone()
        } else {
            value.clone()
        };
        if id != keep && value["related"].is_sequence() {
            let mut related = Vec::new();
            for r in seq(&value["related"])? {
                let r = if r.as_str() == Some(other) {
                    Value::String(keep.into())
                } else {
                    r.clone()
                };
                if !related.contains(&r) {
                    related.push(r);
                }
            }
            value["related"] = Value::Sequence(related);
        }
        papers.insert(key.clone(), value);
    }
    let mut next = c.clone();
    next["papers"] = Value::Mapping(papers);

    Ok(Plan {
        next,
        moves,
        duplicates,
        remove: other_dir,
        citation,
        history,
        remarks,
    })
}

pub fn merge(root: &Path, c: &mut Value, keep: &str, other: &str, dry: bool) -> Result<()> {
    let plan = plan(root, c, keep, other)?;
    println!("Merge {other} into {keep}");
    for (from, to) in &plan.moves {
        println!("Move: {} -> {}", from.display(), to.display());
    }
    for file in &plan.duplicates {
        println!("Already in {keep}: {}", file.display());
    }
    for remark in &plan.remarks {
        println!("Note: {remark}");
    }
    println!("Remove {}/", plan.remove);
    if dry {
        println!("Preview only; no files changed.");
        return Ok(());
    }
    clean(root)?;
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "catalogue.yaml changed; retry"
    );
    let mut moved = Vec::new();
    let mut citation_before = None;
    let history_before = if plan.history.0.exists() {
        Some(fs::read(&plan.history.0)?)
    } else {
        None
    };
    let mut history_written = false;
    let outcome = (|| -> Result<()> {
        for (from, to) in &plan.moves {
            let to = root.join(to);
            fs::create_dir_all(to.parent().context("No parent")?)?;
            fs::rename(root.join(from), &to)?;
            moved.push((from, to));
        }
        if let Some((path, body)) = &plan.citation {
            let path = local(root, path.to_str().context("Non-UTF8 path")?)?;
            citation_before = Some((path.clone(), fs::read(&path)?));
            atomic_write(&path, body.as_bytes())?;
        }
        crate::citations::replace(&plan.history.0, &plan.history.1)?;
        history_written = true;
        validate(root, &plan.next)?;
        save(root, &plan.next)
    })();
    if let Err(error) = outcome {
        if history_written {
            crate::citations::restore(&plan.history.0, history_before.as_deref())?;
        }
        for (from, to) in moved.into_iter().rev() {
            fs::rename(&to, root.join(from))
                .context("Merge failed and could not be undone; restore with git")?;
        }
        if let Some((path, before)) = citation_before {
            atomic_write(&path, &before)?;
        }
        return Err(error.context("Merge failed; changes rolled back"));
    }
    fs::remove_dir_all(root.join(&plan.remove))
        .with_context(|| format!("Merged, but could not remove {}", plan.remove))?;
    *c = plan.next;
    println!("Merged {other} into {keep}.");
    Ok(())
}
