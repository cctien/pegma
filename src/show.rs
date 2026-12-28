//! Read-only view of a paper and its resolved catalogue relationships.
use super::{bib::Metadata, map, seq, store::tilde, text};
use anyhow::{Context, Result};
use serde_yaml::Value;
use std::{fmt::Write, path::Path};

pub(crate) fn plain(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
fn list(value: &Value) -> Result<String> {
    Ok(seq(value)?
        .iter()
        .map(|v| text(v).map(plain))
        .collect::<Result<Vec<_>>>()?
        .join(", "))
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Compact,
    Full,
}

/// `store` is `root` itself unless `root` is a shelf.
#[allow(clippy::too_many_arguments)]
pub fn render(
    root: &Path,
    store: &Path,
    catalogue: &Value,
    id: &str,
    detail: Detail,
    metadata: &Metadata,
    cited_by: Option<&str>,
    updates: &[String],
) -> Result<String> {
    let papers = map(&catalogue["papers"])?;
    crate::catalogue::require(papers, "paper", id)?;
    let paper = &papers[id];
    let mut out = String::new();
    let full = detail == Detail::Full;
    writeln!(out, "{}\n{}", plain(text(&paper["title"])?), plain(id))?;
    if full {
        if root == store {
            writeln!(out, "Store: {}", plain(&tilde(root)))?;
        } else {
            writeln!(
                out,
                "Shelf: {} (store {})",
                plain(&tilde(root)),
                plain(&tilde(store))
            )?;
        }
    }
    if !metadata.authors.is_empty() {
        let authors = &metadata.authors;
        let names = if !full && authors.len() > 3 {
            format!("{} et al.", authors[0])
        } else {
            authors.join(", ")
        };
        writeln!(out, "Authors: {}", plain(&names))?;
    }
    if let Some(year) = metadata.year {
        writeln!(out, "Year: {year}")?;
    }
    if let Some(label) = cited_by {
        writeln!(out, "Cited by: {label}")?;
    }
    for item in updates {
        writeln!(out, "Update: {}", plain(item))?;
    }
    let methods = list(&paper["methods"])?;
    if !methods.is_empty() {
        writeln!(out, "Methods: {methods}")?;
    }
    if crate::documents::is_book(paper) {
        match paper["isbn"].as_str() {
            Some(isbn) => writeln!(out, "Book, ISBN {}", plain(isbn))?,
            None => writeln!(out, "Book")?,
        }
        if let Some(label) = paper["venue"].as_str() {
            writeln!(out, "Published: {}", plain(label))?;
        }
    } else if crate::documents::is_web(paper) {
        match paper["site"].as_str() {
            Some(site) => writeln!(out, "Web page, {}", plain(site))?,
            None => writeln!(out, "Web page")?,
        }
        if let Some(date) = paper["published"].as_str() {
            writeln!(out, "Published: {}", plain(date))?;
        }
        if let Some(date) = paper["accessed"].as_str() {
            writeln!(out, "Accessed: {}", plain(date))?;
        }
    } else if let Some(venue) = paper["venue"].as_str() {
        writeln!(out, "Venue: {}", plain(venue))?;
    }
    let path = |file: &str| plain(&root.join(file).to_string_lossy());
    if full {
        writeln!(out, "Directory: {}", path(text(&paper["directory"])?))?;
        writeln!(out, "Citation: {}", path(text(&paper["citation"])?))?;
    }

    let documents = seq(&paper["documents"])?;
    if full || !documents.is_empty() {
        writeln!(out, "\nDocuments:")?;
        if documents.is_empty() {
            writeln!(
                out,
                "  No local documents. Download with: pegma update-papers {}",
                plain(id)
            )?;
        }
        for document in documents {
            if full {
                full_document(&mut out, root, document, &path)?;
            } else {
                writeln!(out, "  {}", compact_document(document)?)?;
            }
        }
    }

    let implementations = seq(&paper["implementations"])?;
    let status = paper["implementation_status"].as_str();
    if full || !implementations.is_empty() || status.is_some() {
        writeln!(out, "\nCode:")?;
    }
    if full && implementations.is_empty() {
        writeln!(out, "  No linked repositories.")?;
    }
    for implementation in implementations {
        let repo_id = text(&implementation["repository"])?;
        writeln!(
            out,
            "  {} ({})",
            plain(repo_id),
            plain(text(&implementation["role"])?)
        )?;
        if full {
            let repo = map(&catalogue["repositories"])?
                .get(repo_id)
                .with_context(|| format!("Unknown repository: {repo_id}"))?;
            writeln!(out, "    {}", path(text(&repo["path"])?))?;
            let remote = text(&repo["url"])?;
            if remote != crate::picker::browse_url(remote) {
                writeln!(out, "    Remote: {}", plain(remote))?;
            }
        }
    }
    if let Some(status) = status {
        writeln!(out, "  {}", plain(status))?;
    }
    writeln!(out, "\nLinks:")?;
    if !full {
        out.push_str(&crate::urls::for_show(catalogue, paper)?);
        return Ok(out);
    }

    let links = crate::urls::full(catalogue, paper)?;
    out.push_str(&links.render());
    let mut heading = false;
    for (kind, url) in map(&paper["sources"])? {
        let url = text(url)?;
        if !links.contains(url) {
            if !heading {
                writeln!(out, "\nOther sources:")?;
                heading = true;
            }
            writeln!(out, "  {}: {}", plain(text(kind)?), plain(url))?;
        }
    }
    let related = seq(&paper["related"])?;
    if !related.is_empty() {
        writeln!(out, "\nRelated papers:")?;
        for related_id in related {
            let related_id = text(related_id)?;
            let related_paper = papers
                .get(Value::String(related_id.into()))
                .with_context(|| format!("Unknown related paper: {related_id}"))?;
            writeln!(
                out,
                "  {} — {}",
                plain(related_id),
                plain(text(&related_paper["title"])?)
            )?;
        }
    }
    if let Some(summary) = paper["abstract"].as_str() {
        writeln!(out, "\nAbstract:\n  {}", plain(summary))?;
    }
    Ok(out)
}

pub(crate) fn version_label(document: &Value) -> Result<String> {
    if document["version"].is_null()
        && let Some(version) = document["arxiv"]["version"].as_u64()
    {
        return Ok(format!("arXiv v{version}"));
    }
    Ok(plain(text(&document["version"])?))
}

fn compact_document(document: &Value) -> Result<String> {
    let mut parts = vec![version_label(document)?];
    let path = Path::new(text(&document["path"])?);
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        parts.push("PDF".to_owned());
    }
    if document["tex_source"]["path"].is_string() {
        parts.push("TeX".to_owned());
    }
    if document["html"]["path"].is_string() {
        parts.push("HTML".to_owned());
    } else if document["html"]["url"].is_string() {
        parts.push("HTML online".to_owned());
    }
    Ok(parts.join(" · "))
}

fn full_document(
    output: &mut String,
    root: &Path,
    document: &Value,
    resolved: &impl Fn(&str) -> String,
) -> Result<()> {
    writeln!(
        output,
        "  {} — {}",
        resolved(text(&document["path"])?),
        version_label(document)?
    )?;
    if let Some(path) = document["tex_source"]["path"].as_str() {
        let on_disk = root.join(path);
        let main = on_disk
            .is_dir()
            .then(|| crate::tex::main(&on_disk))
            .transpose()?
            .flatten();
        match main {
            Some(main) => writeln!(
                output,
                "    TeX source: {} (main {})",
                resolved(path),
                plain(&on_disk.join(main).to_string_lossy())
            )?,
            None => writeln!(output, "    TeX source: {}", resolved(path))?,
        }
    }
    if let Some(path) = document["html"]["path"].as_str() {
        writeln!(output, "    HTML text: {}", resolved(path))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_different_paper_and_repository_names_and_related_titles() {
        let c: Value = serde_yaml::from_str(r#"{repositories: {Pearl-PE: {path: code/Pearl-PE, url: 'https://github.com/ehejin/Pearl-PE.git'}}, papers: {pearl: {title: 'Learning Efficient Positional Encodings', methods: [PEARL, R-PEARL], directory: papers/pearl, citation: papers/pearl/citation.bib, documents: [{path: papers/pearl/preprint-v1.pdf, version: 'arXiv v1'}, {path: papers/pearl/published.pdf, version: published}], implementations: [{repository: Pearl-PE, role: official}], sources: {arxiv: 'https://arxiv.org/abs/2502.01122'}, related: [rfp]}, rfp: {title: 'Random Feature Propagation'}}}"#).unwrap();
        let out = render(
            Path::new("/collection"),
            Path::new("/collection"),
            &c,
            "pearl",
            Detail::Full,
            &Metadata::default(),
            None,
            &[],
        )
        .unwrap();
        for expected in [
            "PEARL, R-PEARL",
            "code/Pearl-PE",
            "Pearl-PE (official)",
            "Store: /collection",
            "Directory: /collection/papers/pearl\n",
            "Citation: /collection/papers/pearl/citation.bib\n",
            "  /collection/papers/pearl/preprint-v1.pdf — arXiv v1\n",
            "  /collection/papers/pearl/published.pdf — published\n",
            "https://arxiv.org/abs/2502.01122",
            "rfp — Random Feature Propagation",
        ] {
            assert!(out.contains(expected), "{expected}");
        }
        assert!(
            render(
                Path::new("/collection"),
                Path::new("/collection"),
                &c,
                "Pearl-PE",
                Detail::Full,
                &Metadata::default(),
                None,
                &[],
            )
            .unwrap_err()
            .to_string()
            .contains("Unknown paper ID")
        );
    }
    #[test]
    fn empty_documents_and_code_have_useful_messages() {
        let c: Value = serde_yaml::from_str(r#"{repositories: {}, papers: {paper: {title: "A\u001btitle", methods: [], directory: papers/paper, citation: papers/paper/citation.bib, documents: [], implementations: [], implementation_status: 'Official code pending', sources: {}, related: []}}}"#).unwrap();
        let out = render(
            Path::new("/collection"),
            Path::new("/collection"),
            &c,
            "paper",
            Detail::Full,
            &Metadata::default(),
            None,
            &[],
        )
        .unwrap();
        assert!(out.contains("pegma update-papers paper"));
        assert!(out.contains("No linked repositories."));
        assert!(out.contains("Official code pending"));
        assert!(!out.contains('\u{1b}'));
    }
}
