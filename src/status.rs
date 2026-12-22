//! One summary of pending collection work, with the command for each item.
use crate::{bib, check, code, counted, documents, list, map, paper_id, run, seq, text};
use anyhow::Result;
use serde_yaml::Value;
use std::path::Path;

/// `command` takes the IDs; `all` is the equivalent command without them.
fn line(out: &mut String, label: &str, ids: &[String], command: &str, all: Option<&str>) {
    if ids.is_empty() {
        return;
    }
    let command = match all {
        Some(all) if ids.len() > 8 => all.to_owned(),
        _ if command.contains("{ids}") => command.replace("{ids}", &ids.join(" ")),
        _ => command.to_owned(),
    };
    let shown = if ids.len() > 8 {
        format!("{}, … (+{})", ids[..8].join(", "), ids.len() - 8)
    } else {
        ids.join(", ")
    };
    out.push_str(&format!("{label} ({}): {shown}\n  {command}\n", ids.len()));
}

/// Offline items: citations, sources, documents, code links and check warnings.
pub fn local(root: &Path, c: &Value) -> Result<String> {
    let mut out = String::new();
    let (mut upgrade, mut tex, mut no_pdf, mut no_code, mut venue) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut provisional = Vec::new();
    for (key, paper) in map(&c["papers"])? {
        let key = text(key)?.to_owned();
        if paper["provisional"].as_bool() == Some(true) {
            provisional.push(key.clone());
        }
        if bib::upgradeable(root, paper)? {
            upgrade.push(key.clone());
        }
        let mut pdfs = 0;
        for d in seq(&paper["documents"])? {
            if text(&d["path"])?.to_ascii_lowercase().ends_with(".pdf") {
                pdfs += 1;
            }
            if documents::arxiv(paper, d)?.is_some()
                && d["tex_source"].is_null()
                && !tex.contains(&key)
            {
                tex.push(key.clone());
            }
        }
        // A web page has no PDF, and seldom code.
        let web = documents::is_web(paper);
        if pdfs == 0 && !web {
            no_pdf.push(key.clone());
        }
        if seq(&paper["implementations"])?.is_empty() && !web {
            no_code.push(key.clone());
        }
        if paper_id(paper).is_some() && paper["venue"].is_null() && !list::has_published(paper)? {
            venue.push(key.clone());
        }
    }
    line(
        &mut out,
        "Provisional IDs, to keep or rename",
        &provisional,
        "pegma name {ids}, or correct the metadata and run pegma mv <id>",
        Some("pegma list --provisional"),
    );
    line(
        &mut out,
        "Citations to upgrade",
        &upgrade,
        "pegma bib --upgrade {ids}",
        Some("pegma bib --upgrade"),
    );
    line(
        &mut out,
        "arXiv PDFs without TeX source",
        &tex,
        "pegma sources {ids}",
        Some("pegma sources"),
    );
    line(
        &mut out,
        "Papers without a PDF",
        &no_pdf,
        "pegma update-papers {ids}",
        None,
    );
    line(
        &mut out,
        "Papers without linked code",
        &no_code,
        "pegma find-code",
        None,
    );
    line(
        &mut out,
        "Preprints without a recorded venue",
        &venue,
        "pegma venues --dry-run",
        None,
    );
    let warnings = check::warnings(root, c)?;
    if !warnings.is_empty() {
        out.push_str(&format!(
            "Check warnings: {}\n  pegma check\n",
            warnings.len()
        ));
    }
    Ok(out)
}

fn remote(root: &Path, c: &Value, store: &Path) -> Result<String> {
    let mut out = String::new();
    let repos: Vec<(String, String, String)> = map(&c["repositories"])?
        .iter()
        .filter_map(|(k, r)| {
            Some((
                k.as_str()?.to_owned(),
                r["url"].as_str()?.to_owned(),
                r["path"].as_str()?.to_owned(),
            ))
        })
        .collect();
    // ls-remote is network-bound; query a few repositories at a time.
    let mut results = Vec::new();
    for chunk in repos.chunks(8) {
        std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|(id, url, path)| {
                    scope.spawn(move || {
                        let head = code::remote_head(root, url).map(|(_, sha)| sha);
                        (
                            id.clone(),
                            crate::submodule::pinned(store, path).ok().flatten(),
                            head,
                        )
                    })
                })
                .collect();
            for handle in handles {
                if let Ok(result) = handle.join() {
                    results.push(result);
                }
            }
        });
    }
    let (mut behind, mut failed, mut lines) = (Vec::new(), Vec::new(), Vec::new());
    for (id, split, head) in results {
        match (split, head) {
            (Some(split), Ok(head)) if split != head => {
                lines.push(format!(
                    "  {id}: {} → {}",
                    &split[..7.min(split.len())],
                    &head[..7]
                ));
                behind.push(id);
            }
            (_, Err(_)) => failed.push(id),
            _ => {}
        }
    }
    if !behind.is_empty() {
        out.push_str(&format!("Code behind upstream ({}):\n", behind.len()));
        for l in &lines {
            out.push_str(&format!("{l}\n"));
        }
        out.push_str(&format!("  pegma code {}\n", behind.join(" ")));
    }
    if !failed.is_empty() {
        out.push_str(&format!("Upstream unreachable: {}\n", failed.join(", ")));
    }
    Ok(out)
}

/// `store` holds the code submodules; it is `root` itself unless `root` is a shelf.
pub fn status(root: &Path, c: &Value, offline: bool, store: &Path) -> Result<()> {
    let changes = run(root, &["git", "status", "--porcelain"])?
        .lines()
        .count();
    println!(
        "{}, {}; {}",
        counted(map(&c["papers"])?.len(), "paper", "papers"),
        counted(map(&c["repositories"])?.len(), "repository", "repositories"),
        match changes {
            0 => "working tree clean".to_owned(),
            n => format!("{n} uncommitted change(s)"),
        }
    );
    let mut report = String::new();
    if !offline {
        report.push_str(&remote(root, c, store)?);
    }
    report.push_str(&local(root, c)?);
    if report.is_empty() {
        println!("Nothing pending.");
    } else {
        print!("{report}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_id_lists_are_shortened() {
        let mut out = String::new();
        let ids: Vec<_> = (0..10).map(|i| i.to_string()).collect();
        line(&mut out, "Label", &ids, "cmd {ids}", Some("cmd"));
        assert_eq!(out, "Label (10): 0, 1, 2, 3, 4, 5, 6, 7, … (+2)\n  cmd\n");
        let mut out = String::new();
        line(&mut out, "Label", &ids[..2], "cmd {ids}", Some("cmd"));
        assert_eq!(out, "Label (2): 0, 1\n  cmd 0 1\n");
    }
}
