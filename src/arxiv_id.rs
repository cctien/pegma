//! Parse arXiv paper links offline.
use anyhow::{Context, Result, ensure};

/// An arXiv paper identifier and optional revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arxiv {
    /// Base identifier, including the category for legacy IDs.
    pub id: String,
    /// Explicit revision, or `None` for the latest version.
    pub version: Option<u32>,
}
impl Arxiv {
    /// Parse an abstract, PDF or HTML URL without fetching the paper.
    ///
    /// # Errors
    ///
    /// Returns an error for unsupported hosts, malformed IDs or invalid revisions.
    pub fn parse(url: &str) -> Result<Self> {
        let rest = url
            .trim()
            .strip_prefix("https://")
            .or_else(|| url.trim().strip_prefix("http://"))
            .context("Expected an arXiv URL, e.g. https://arxiv.org/abs/2305.17310")?;
        let (host, path) = rest
            .split_once('/')
            .context("arXiv URL has no paper path")?;
        ensure!(
            matches!(host, "arxiv.org" | "www.arxiv.org" | "export.arxiv.org"),
            "Only arxiv.org paper URLs are supported"
        );
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let (kind, identifier) = path
            .split_once('/')
            .context("Expected /abs/, /pdf/, or /html/ followed by an arXiv ID")?;
        ensure!(
            matches!(kind, "abs" | "pdf" | "html"),
            "Expected an arXiv /abs/, /pdf/, or /html/ URL"
        );
        let identifier = if kind == "pdf" {
            identifier.strip_suffix(".pdf").unwrap_or(identifier)
        } else {
            identifier
        };
        let (id, version) = if let Some((base, v)) = identifier
            .rsplit_once('v')
            .filter(|(_, v)| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        {
            let version: u32 = v.parse().context("Invalid arXiv version")?;
            ensure!(version > 0, "arXiv versions start at v1");
            (base, Some(version))
        } else {
            (identifier, None)
        };
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let valid = if let Some((category, number)) = id.split_once('/') {
            !category.is_empty()
                && category
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'.')
                && number.len() == 7
                && digits(number)
        } else if let Some((date, number)) = id.split_once('.') {
            date.len() == 4 && digits(date) && matches!(number.len(), 4 | 5) && digits(number)
        } else {
            false
        };
        ensure!(valid, "Invalid arXiv identifier: {id}");
        let date = id.rsplit('/').next().unwrap_or(id);
        let month: u8 = date[2..4].parse()?;
        ensure!(
            (1..=12).contains(&month),
            "Invalid month in arXiv identifier"
        );
        Ok(Self {
            id: id.to_owned(),
            version,
        })
    }
    /// Identifier including the revision when specified.
    pub fn identifier(&self) -> String {
        match self.version {
            Some(v) => format!("{}v{v}", self.id),
            None => self.id.clone(),
        }
    }
    /// Canonical abstract URL for the work across all revisions.
    pub fn url(&self) -> String {
        format!("https://arxiv.org/abs/{}", self.id)
    }
    /// PDF URL preserving the requested revision.
    pub fn pdf_url(&self) -> String {
        format!("https://arxiv.org/pdf/{}", self.identifier())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalize_modern_legacy_and_versioned_urls() {
        for url in [
            "https://arxiv.org/abs/2305.17310v2",
            "http://www.arxiv.org/pdf/2305.17310v2.pdf?download=1",
            "https://arxiv.org/html/2305.17310v2#S1",
        ] {
            assert_eq!(
                Arxiv::parse(url).unwrap(),
                Arxiv {
                    id: "2305.17310".into(),
                    version: Some(2)
                }
            );
        }
        assert_eq!(
            Arxiv::parse("https://arxiv.org/abs/solv-int/9901001")
                .unwrap()
                .id,
            "solv-int/9901001"
        );
        assert_eq!(
            Arxiv::parse("https://arxiv.org/pdf/hep-th/9901001v12.pdf")
                .unwrap()
                .version,
            Some(12)
        );
        for url in [
            "2305.17310",
            "https://arxiv.org.evil/abs/2305.17310",
            "https://arxiv.org@evil/abs/2305.17310",
            "file:///abs/2305.17310",
            "https://arxiv.org/abs/../../../tmp/x",
            "https://arxiv.org/abs/2313.12345",
            "https://arxiv.org/abs/2305.17310v0",
            "https://arxiv.org/abs/2305.17310vfoo",
            "https://arxiv.org/abs/2305.17310%0a",
        ] {
            assert!(Arxiv::parse(url).is_err(), "{url}");
        }
    }
}
