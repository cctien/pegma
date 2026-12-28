//! Document identity and the shared, portable PDF naming convention.
use crate::{arxiv::Reference, paper_id, text};
use anyhow::{Context, Result, ensure};
use serde_yaml::Value;

pub fn preprint_filename(title: &str, reference: &Reference) -> Result<String> {
    let revision = reference
        .version
        .context("PDF filename requires an arXiv revision")?;
    ensure!(revision > 0, "arXiv revisions start at v1");
    ensure!(
        Reference::parse(&reference.pdf_url())? == *reference,
        "Invalid arXiv identity"
    );
    let suffix = format!(
        " - preprint - arXiv {}v{revision}.pdf",
        reference.id.replace('/', "-")
    );
    titled_filename(title, &suffix)
}

/// The published counterpart of a preprint's name: `<title> - published - <venue>.pdf`.
pub fn published_filename(title: &str, venue: &str) -> Result<String> {
    let venue = portable(venue);
    ensure!(!venue.is_empty(), "A published PDF needs a venue");
    titled_filename(title, &format!(" - published - {venue}.pdf"))
}

/// A book's PDF: `<title> - book - <label>.pdf`, the label being its edition,
/// publisher and year.
pub fn book_filename(title: &str, label: &str) -> Result<String> {
    let label = portable(label);
    ensure!(
        !label.is_empty(),
        "A book PDF needs a label, such as its publisher and year"
    );
    titled_filename(title, &format!(" - book - {label}.pdf"))
}
/// Whether a catalogue entry is a book rather than a paper.
pub fn is_book(paper: &Value) -> bool {
    paper["type"].as_str() == Some("book")
}
pub fn is_web(paper: &Value) -> bool {
    paper["type"].as_str() == Some("web")
}
/// The name of a non-arXiv PDF of `paper`, labelled by venue (or, for a book,
/// its edition and publisher).
pub fn named_filename(paper: &Value, title: &str, label: &str) -> Result<String> {
    if is_book(paper) {
        book_filename(title, label)
    } else {
        published_filename(title, label)
    }
}
/// Whether a document is a published (non-arXiv) PDF.
pub fn is_published(paper: &Value, document: &Value) -> Result<bool> {
    Ok(text(&document["path"])?
        .to_ascii_lowercase()
        .ends_with(".pdf")
        && arxiv(paper, document)?.is_none())
}

/// Prefer the last non-arXiv PDF or newest arXiv revision according to user preferences.
pub fn reading_pdf(paper: &Value) -> Result<Option<&Value>> {
    let prefer_arxiv = crate::policy::get()?.reading_version == crate::policy::Reading::Arxiv;
    choose_pdf(paper, prefer_arxiv)
}
fn choose_pdf(paper: &Value, prefer_arxiv: bool) -> Result<Option<&Value>> {
    let mut published = None;
    let mut newest: Option<(u32, &Value)> = None;
    for document in crate::seq(&paper["documents"])? {
        if !text(&document["path"])?
            .to_ascii_lowercase()
            .ends_with(".pdf")
        {
            continue;
        }
        match arxiv(paper, document)?.and_then(|r| r.version) {
            Some(version) if newest.is_none_or(|(v, _)| version > v) => {
                newest = Some((version, document));
            }
            Some(_) => {}
            None => published = Some(document),
        }
    }
    let newest = newest.map(|(_, d)| d);
    Ok(if prefer_arxiv {
        newest.or(published)
    } else {
        published.or(newest)
    })
}

/// Replace path separators and reserved punctuation; collapse whitespace.
pub fn portable(text: &str) -> String {
    let mut cleaned = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            cleaned.push(' ');
        } else if "<>:\"/\\|?*".contains(c) {
            cleaned.push_str(" - ");
        } else if !c.is_control() {
            cleaned.push(c);
        }
    }
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    cleaned.trim_matches([' ', '.', '-']).to_owned()
}

/// A readable filename: the title, shortened at a word boundary, then a fixed suffix.
pub fn titled_filename(title: &str, suffix: &str) -> Result<String> {
    let budget = 200usize
        .checked_sub(suffix.len())
        .filter(|n| *n > 0)
        .context("Filename suffix is too long")?;
    let cleaned = portable(title);
    let title = if cleaned.is_empty() {
        "Untitled"
    } else {
        cleaned.as_str()
    };
    let title = if title.len() > budget {
        let mut end = budget;
        while !title.is_char_boundary(end) {
            end -= 1;
        }
        let prefix = &title[..end];
        let end = prefix.rfind(' ').filter(|i| *i > 0).unwrap_or(end);
        title[..end].trim_end_matches([' ', '.', '-'])
    } else {
        title
    };
    ensure!(!title.is_empty(), "No room for a title in the PDF filename");
    Ok(format!("{title}{suffix}"))
}

pub fn metadata(reference: &Reference) -> Value {
    let mut value = serde_yaml::Mapping::new();
    value.insert("id".into(), reference.id.clone().into());
    value.insert(
        "version".into(),
        reference.version.expect("versioned document").into(),
    );
    Value::Mapping(value)
}

fn label_version(d: &Value) -> Result<Option<u32>> {
    let Some(label) = d["version"]
        .as_str()
        .and_then(|s| s.strip_prefix("arXiv v"))
    else {
        return Ok(None);
    };
    let n: u32 = label
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or("")
        .parse()
        .context("Invalid legacy arXiv version label")?;
    ensure!(n > 0, "arXiv revisions start at v1");
    Ok(Some(n))
}

/// Structured identity is authoritative; old catalogues can use document URLs or
/// an arXiv version label together with the paper's arXiv source.
pub fn arxiv(paper: &Value, document: &Value) -> Result<Option<Reference>> {
    if !text(&document["path"])?
        .to_ascii_lowercase()
        .ends_with(".pdf")
    {
        return Ok(None);
    }
    let source = document["source"]
        .as_str()
        .and_then(|s| Reference::parse(s).ok());
    let structured = &document["arxiv"];
    let reference = if !structured.is_null() {
        let id = text(&structured["id"]).context("arxiv.id must be an unversioned identifier")?;
        let n = structured["version"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .context("arxiv.version must be a positive integer")?;
        let parsed = Reference::parse(&format!("https://arxiv.org/abs/{id}"))?;
        ensure!(
            parsed.version.is_none() && parsed.id == id,
            "arxiv.id must be unversioned"
        );
        Reference {
            id: id.into(),
            version: Some(n),
        }
    } else {
        let label = label_version(document)?;
        if source.is_none() && label.is_none() {
            return Ok(None);
        }
        if let (Some(a), Some(b)) = (source.as_ref().and_then(|s| s.version), label) {
            ensure!(a == b, "Document source and arXiv version label disagree");
        }
        let id = source
            .as_ref()
            .map(|s| s.id.clone())
            .or_else(|| paper_id(paper))
            .context("Cannot identify arXiv PDF: missing arXiv ID")?;
        let version = source
            .as_ref()
            .and_then(|s| s.version)
            .or(label)
            .context("Cannot identify arXiv PDF: missing revision")?;
        Reference {
            id,
            version: Some(version),
        }
    };
    if let Some(source) = source {
        ensure!(
            source.id == reference.id
                && source.version.is_none_or(|v| Some(v) == reference.version),
            "Structured arXiv identity disagrees with document source"
        );
    }
    if let Some(id) = paper_id(paper) {
        ensure!(id == reference.id, "Document and paper arXiv IDs disagree");
    }
    Ok(Some(reference))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readable_portable_and_bounded_names() {
        let r = Reference::parse("https://arxiv.org/abs/1706.03762v7").unwrap();
        assert_eq!(
            preprint_filename("Attention Is All You Need", &r).unwrap(),
            "Attention Is All You Need - preprint - arXiv 1706.03762v7.pdf"
        );
        assert_eq!(
            preprint_filename("  A:\n B/ C?\u{0} café... ", &r).unwrap(),
            "A - B - C - café - preprint - arXiv 1706.03762v7.pdf"
        );
        for title in [
            "界".repeat(300),
            "long title ".repeat(100),
            "...".into(),
            "CON".into(),
        ] {
            let name = preprint_filename(&title, &r).unwrap();
            assert!(name.len() <= 200);
            assert!(name.ends_with(" - preprint - arXiv 1706.03762v7.pdf"));
            assert!(!name.contains(['/', ':', '\\']));
        }
        assert_eq!(
            published_filename("Attention Is All You Need", "NeurIPS 2017").unwrap(),
            "Attention Is All You Need - published - NeurIPS 2017.pdf"
        );
        assert!(published_filename("Title", " / ").is_err());
        let legacy = Reference::parse("https://arxiv.org/abs/hep-th/9901001v12").unwrap();
        assert!(
            preprint_filename("Legacy", &legacy)
                .unwrap()
                .ends_with("arXiv hep-th-9901001v12.pdf")
        );
    }
    #[test]
    fn papers_are_read_in_their_published_pdf_else_their_newest_revision() {
        let p: Value = serde_yaml::from_str(
            "{sources: {arxiv: 'https://arxiv.org/abs/1706.03762'}, documents: [
              {path: v2.pdf, version: 'arXiv v2'}, {path: v7.pdf, version: 'arXiv v7'},
              {path: v5.pdf, version: 'arXiv v5'}, {path: notes.md, version: notes}]}",
        )
        .unwrap();
        let read = |p: &Value| {
            reading_pdf(p)
                .unwrap()
                .map(|d| d["path"].as_str().unwrap().to_owned())
        };
        assert_eq!(read(&p).as_deref(), Some("v7.pdf"));
        let mut q = p.clone();
        q["documents"].as_sequence_mut().unwrap().insert(
            0,
            serde_yaml::from_str("{path: pub.pdf, version: ICML, venue: ICML}").unwrap(),
        );
        assert_eq!(read(&q).as_deref(), Some("pub.pdf"));
        q["documents"] = serde_yaml::from_str("[]").unwrap();
        assert_eq!(read(&q), None);
    }
    #[test]
    fn structured_and_legacy_identity_without_filename_parsing() {
        let p: Value =
            serde_yaml::from_str("{sources: {arxiv: 'https://arxiv.org/abs/1706.03762'}}").unwrap();
        let mut d: Value =
            serde_yaml::from_str("{path: arbitrary.pdf, version: 'arXiv v7, date'}").unwrap();
        let r = arxiv(&p, &d).unwrap().unwrap();
        assert_eq!(r.version, Some(7));
        d["arxiv"] = metadata(&r);
        d["version"] = "Human description".into();
        assert_eq!(arxiv(&p, &d).unwrap(), Some(r));
        d["arxiv"]["version"] = 0.into();
        assert!(arxiv(&p, &d).is_err());
        d["arxiv"] = Value::Null;
        assert!(arxiv(&p, &d).unwrap().is_none());
        d["version"] = "arXiv v3".into();
        d["source"] = "https://arxiv.org/pdf/1706.03762v7".into();
        assert!(arxiv(&p, &d).is_err());
        d["source"] = "https://arxiv.org/pdf/2305.17310v3".into();
        assert!(arxiv(&p, &d).is_err());
    }
}
