//! Catalogue access, validation and flow-style YAML persistence.
use crate::{arxiv, documents, repository, source};
use anyhow::{Context, Result, bail, ensure};
use serde_yaml::{Mapping, Value};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// `n` and the noun's singular or plural form: "1 paper", "2 papers".
pub(crate) fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
pub(crate) fn text(v: &Value) -> Result<&str> {
    v.as_str().context("Expected a string in catalogue")
}
pub(crate) fn map(v: &Value) -> Result<&Mapping> {
    v.as_mapping().context("Expected a mapping in catalogue")
}
pub(crate) fn seq(v: &Value) -> Result<&Vec<Value>> {
    v.as_sequence().context("Expected a sequence in catalogue")
}
/// Method lookup is case-insensitive, and the first spelling is used for display.
pub(crate) fn normalize_methods<'a>(
    names: impl IntoIterator<Item = Result<&'a str>>,
) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    let mut methods = Vec::new();
    for name in names {
        let name = name?.trim();
        ensure!(!name.is_empty(), "Method names must not be empty");
        if seen.insert(name.to_lowercase()) {
            methods.push(name.to_owned());
        }
    }
    Ok(methods)
}

pub(crate) fn local(root: &Path, path: &str) -> Result<PathBuf> {
    ensure!(
        !Path::new(path).is_absolute(),
        "Expected relative path: {path}"
    );
    let p = root
        .join(path)
        .canonicalize()
        .with_context(|| format!("Missing path: {path}"))?;
    ensure!(p.starts_with(root), "Path escapes repository: {path}");
    Ok(p)
}
pub(crate) fn validate(root: &Path, c: &Value) -> Result<()> {
    let repos = map(&c["repositories"])?;
    let papers = map(&c["papers"])?;
    let mut paths = HashSet::new();
    for (_, r) in repos {
        let p = local(root, text(&r["path"])?)?;
        ensure!(
            p.is_dir() && p != root && paths.insert(p),
            "Invalid or duplicate code path"
        );
        ensure!(
            text(&r["url"])?.starts_with("https://")
                || repository::Repository::parse(text(&r["url"])?).is_ok(),
            "Expected HTTPS repository URL or GitHub SSH URL"
        );
    }
    let mut documents = HashSet::new();
    let mut source_dirs = HashSet::new();
    for (_, p) in papers {
        for field in ["directory", "citation"] {
            local(root, text(&p[field])?)?;
        }
        ensure!(
            p["venue"].is_null() || p["venue"].as_str().is_some_and(|v| !v.trim().is_empty()),
            "venue must be a non-empty string"
        );
        ensure!(
            p["provisional"].is_null() || p["provisional"].as_bool() == Some(true),
            "provisional must be true, or absent for an ID that is settled"
        );
        match p["type"].as_str() {
            None => ensure!(
                p["type"].is_null(),
                "type must be book or web, or absent for a paper"
            ),
            Some("book") => {}
            Some("web") => {
                let url = p["sources"]["web"]
                    .as_str()
                    .context("A web page needs its URL as sources.web")?;
                crate::web::normalize(url)?;
                let date = |field: &str| {
                    p[field]
                        .as_str()
                        .filter(|d| crate::web::iso_date(d).as_deref() == Some(*d))
                };
                ensure!(
                    date("accessed").is_some(),
                    "A web page needs the date it was accessed, as YYYY-MM-DD"
                );
                ensure!(
                    p["published"].is_null() || date("published").is_some(),
                    "A web page's published date is YYYY-MM-DD"
                );
            }
            Some(other) => {
                anyhow::bail!("type must be book or web, or absent for a paper, not {other}")
            }
        }
        for d in seq(&p["documents"])? {
            if !d["arxiv"].is_null() || !d["tex_source"].is_null() || !d["html"].is_null() {
                let reference =
                    documents::arxiv(p, d)?.context("TeX source and HTML require an arXiv PDF")?;
                source::validate(root, p, d, &reference)?;
                crate::html::validate(root, p, d, &reference)?;
            }
            if !d["venue"].is_null() {
                ensure!(
                    d["venue"].as_str().is_some_and(|v| !v.trim().is_empty()),
                    "Document venue must be a non-empty string"
                );
                ensure!(
                    documents::is_published(p, d)?,
                    "Only published (non-arXiv) PDFs have a venue: {}",
                    text(&d["path"])?
                );
            }
            let path = local(root, text(&d["path"])?)?;
            ensure!(
                documents.insert(path),
                "Document path is shared or duplicated"
            );
            if !d["tex_source"].is_null() {
                ensure!(
                    source_dirs.insert(local(root, text(&d["tex_source"]["path"])?)?),
                    "TeX source path is shared or duplicated"
                );
            }
            if let Some(path) = d["html"]["path"].as_str() {
                ensure!(
                    documents.insert(local(root, path)?),
                    "HTML path is shared or duplicated"
                );
            }
        }
        for i in seq(&p["implementations"])? {
            ensure!(
                repos.contains_key(&i["repository"]),
                "Unknown implementation repository"
            );
        }
        for r in seq(&p["related"])? {
            ensure!(papers.contains_key(r), "Unknown related paper");
        }
    }
    Ok(())
}
/// Up to three IDs in `m` spelled like `id`, closest first.
pub(crate) fn similar(m: &Mapping, id: &str) -> Vec<String> {
    let id = id.to_lowercase();
    let mut scored: Vec<(f64, &str)> = m
        .keys()
        .filter_map(Value::as_str)
        .map(|k| (strsim::jaro_winkler(&id, &k.to_lowercase()), k))
        .filter(|(score, _)| *score > 0.8)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored
        .into_iter()
        .take(3)
        .map(|(_, k)| k.to_owned())
        .collect()
}
/// "; did you mean a, b or c?" for the IDs in `m` spelled like `id`, or nothing.
pub(crate) fn suggest(m: &Mapping, id: &str) -> String {
    match similar(m, id).as_slice() {
        [] => String::new(),
        [one] => format!("; did you mean {one}?"),
        [rest @ .., last] => format!("; did you mean {} or {last}?", rest.join(", ")),
    }
}
/// Fail unless `m` has `id`; `kind` names what it holds, such as "paper".
pub(crate) fn require(m: &Mapping, kind: &str, id: &str) -> Result<()> {
    ensure!(
        m.contains_key(Value::String(id.into())),
        "Unknown {kind} ID: {id}{}",
        suggest(m, id)
    );
    Ok(())
}
pub(crate) fn select(m: &Mapping, ids: Vec<String>) -> Result<Vec<String>> {
    let ids = if ids.is_empty() {
        m.keys()
            .map(|v| text(v).map(str::to_owned))
            .collect::<Result<Vec<_>>>()?
    } else {
        ids
    };
    let mut seen = HashSet::new();
    for id in &ids {
        ensure!(
            m.contains_key(Value::String(id.clone())),
            "Unknown catalogue ID: {id}{}",
            suggest(m, id)
        );
    }
    Ok(ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect())
}
// JSON quoting is valid in YAML flow collections; preserve mapping order and unknown fields.
pub(crate) fn flow(v: &Value, level: usize) -> Result<String> {
    let indent = "  ".repeat(level);
    let next = "  ".repeat(level + 1);
    Ok(match v {
        Value::Mapping(m) if !m.is_empty() => format!(
            "{{\n{}\n{indent}}}",
            m.iter()
                .map(|(k, v)| Ok(format!(
                    "{next}{}: {}",
                    serde_json::to_string(text(k)?)?,
                    flow(v, level + 1)?
                )))
                .collect::<Result<Vec<_>>>()?
                .join(",\n")
        ),
        Value::Sequence(s) if !s.is_empty() => format!(
            "[\n{}\n{indent}]",
            s.iter()
                .map(|v| Ok(format!("{next}{}", flow(v, level + 1)?)))
                .collect::<Result<Vec<_>>>()?
                .join(",\n")
        ),
        Value::Mapping(_) => "{}".into(),
        Value::Sequence(_) => "[]".into(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Tagged(_) => {
            serde_json::to_string(v)?
        }
    })
}
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut staged =
        tempfile::NamedTempFile::new_in(path.parent().context("No parent directory")?)?;
    staged
        .as_file()
        .set_permissions(fs::metadata(path)?.permissions())?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}
/// Write a store's catalogue. A shelf's is generated by `pegma refresh` alone, so
/// writing it here would be lost at the next sync.
pub(crate) fn save(root: &Path, c: &Value) -> Result<()> {
    ensure!(
        !root.join(crate::shelf::MANIFEST).is_file(),
        "{} is a shelf, whose catalogue.yaml `pegma refresh` generates; change the store instead",
        root.display()
    );
    refuse_new_clashes(root, c)?;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    writeln!(tmp, "{}", flow(c, 0)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist(root.join("catalogue.yaml"))?;
    Ok(())
}
/// Refuse to save two records holding one identifier, unless the saved catalogue
/// already had that clash, which `pegma merge` resolves.
fn refuse_new_clashes(root: &Path, c: &Value) -> Result<()> {
    let clashes = crate::identity::clashes(c)?;
    if clashes.is_empty() {
        return Ok(());
    }
    let before = match fs::read_to_string(root.join("catalogue.yaml")) {
        Ok(body) => crate::identity::clashes(&serde_yaml::from_str(&body)?)?,
        Err(_) => Vec::new(),
    };
    for (id, holders) in clashes {
        let known = before
            .iter()
            .any(|(old, keys)| *old == id && holders.iter().all(|k| keys.contains(k)));
        ensure!(
            known,
            "{} would each hold {id}, so one work would be catalogued twice; if they are one, run pegma merge",
            holders.join(" and ")
        );
    }
    Ok(())
}
pub(crate) fn arxiv_id(url: &str) -> Option<String> {
    arxiv::Reference::parse(url)
        .ok()
        .map(|reference| reference.id)
}
pub(crate) fn paper_id(p: &Value) -> Option<String> {
    p["sources"]
        .as_mapping()?
        .values()
        .filter_map(Value::as_str)
        .find_map(arxiv_id)
}
pub(crate) fn discover_root(start: &Path) -> Result<PathBuf> {
    let start = start.canonicalize()?;
    for directory in start.ancestors() {
        if directory.join("catalogue.yaml").is_file() {
            return Ok(directory.to_path_buf());
        }
    }
    bail!("No catalogue.yaml here or above; run inside a store or shelf, or pass -C <directory>")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saving_refuses_a_new_identifier_clash() {
        let dir = tempfile::tempdir().unwrap();
        let catalogue = |papers: &str| -> Value {
            serde_yaml::from_str(&format!("{{repositories: {{}}, papers: {{{papers}}}}}")).unwrap()
        };
        let a = r#"a: {sources: {arxiv: "https://arxiv.org/abs/2305.17310"}}"#;
        let b = r#"b: {sources: {paper_record: "https://doi.org/10.48550/arXiv.2305.17310"}}"#;
        save(dir.path(), &catalogue(a)).unwrap();
        let both = catalogue(&format!("{a}, {b}"));
        let error = save(dir.path(), &both).unwrap_err().to_string();
        assert!(
            error.contains("a and b would each hold arXiv 2305.17310"),
            "{error}"
        );
        // A clash already saved, as a Git merge can bring, does not block other changes.
        fs::write(dir.path().join("catalogue.yaml"), flow(&both, 0).unwrap()).unwrap();
        let mut edited = both.clone();
        edited["papers"]["a"]["title"] = "A".into();
        save(dir.path(), &edited).unwrap();
    }
    #[test]
    fn unknown_ids_suggest_near_misses() {
        let m: Mapping =
            serde_yaml::from_str("{grit: 1, graphormer: 2, graphormer-gd: 3, pna: 4}").unwrap();
        assert_eq!(suggest(&m, "GRTI"), "; did you mean grit?");
        assert_eq!(
            suggest(&m, "graphormr"),
            "; did you mean graphormer or graphormer-gd?"
        );
        assert_eq!(suggest(&m, "zzzz"), "");
        assert_eq!(
            require(&m, "paper", "grt").unwrap_err().to_string(),
            "Unknown paper ID: grt; did you mean grit?"
        );
        require(&m, "paper", "pna").unwrap();
    }
    #[test]
    fn a_shelf_catalogue_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let c: Value = serde_yaml::from_str("{repositories: {}, papers: {}}").unwrap();
        save(dir.path(), &c).unwrap();
        std::fs::write(dir.path().join(crate::shelf::MANIFEST), "{}").unwrap();
        let error = save(dir.path(), &c).unwrap_err().to_string();
        assert!(error.contains("is a shelf"), "{error}");
    }
    #[test]
    fn discovers_collection_without_build_directory() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("code/project/src");
        fs::create_dir_all(&nested).unwrap();
        assert!(discover_root(&nested).is_err());
        fs::write(dir.path().join("catalogue.yaml"), "{}").unwrap();
        assert_eq!(
            discover_root(&nested).unwrap(),
            dir.path().canonicalize().unwrap()
        );
        fs::write(dir.path().join("code/catalogue.yaml"), "{}").unwrap();
        assert_eq!(
            discover_root(&nested).unwrap(),
            dir.path().join("code").canonicalize().unwrap()
        );
    }
    #[test]
    fn flow_roundtrip_and_duplicate_rejection() {
        let c: Value = serde_yaml::from_str(
            r#"{papers: {a: {title: "A: B, C", documents: [], note: "line\nbreak"}}, unknown: 42}"#,
        )
        .unwrap();
        let rendered = flow(&c, 0).unwrap();
        assert_eq!(serde_yaml::from_str::<Value>(&rendered).unwrap(), c);
        assert!(serde_yaml::from_str::<Value>("{papers: {}, papers: {}}").is_err());
    }
}
