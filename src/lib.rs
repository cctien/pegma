//! Read Pegma catalogues and normalize paper and repository links offline.
//!
//! A store contains the full collection. A shelf has its own generated
//! catalogue with just the selected works. Pass either directory explicitly.
//!
//! ```no_run
//! use pegma::Catalogue;
//!
//! let catalogue = Catalogue::open("graph-study")?;
//! for paper in catalogue.search("transformer") {
//!     println!("{}  {}", paper.id, paper.title);
//! }
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! Parsing a link needs no checkout or network connection.
//!
//! ```
//! use pegma::{Arxiv, GitHub};
//!
//! let paper = Arxiv::parse("https://arxiv.org/pdf/2309.00976v2.pdf")?;
//! assert_eq!(paper.identifier(), "2309.00976v2");
//! let code = GitHub::parse("git@github.com:Owner/Model.git")?;
//! assert_eq!(code.id(), "owner_model");
//! # Ok::<(), anyhow::Error>(())
//! ```
#![deny(missing_docs)]

mod arxiv_id;
mod github_id;

pub use arxiv_id::Arxiv;
pub use github_id::GitHub;

use anyhow::{Context, Result};
use serde_yaml::Value;
use std::{fs, path::Path};

/// A read-only snapshot of the paper metadata in a store or shelf.
#[derive(Debug)]
pub struct Catalogue {
    papers: Vec<Paper>,
}

/// Searchable metadata for a paper, book or web page.
#[derive(Debug)]
#[non_exhaustive]
pub struct Paper {
    /// Catalogue ID used by commands such as `pegma show`.
    pub id: String,
    /// Title as recorded in the catalogue.
    pub title: String,
    /// Method names in catalogue order.
    pub methods: Vec<String>,
    /// Publication venue, when known.
    pub venue: Option<String>,
}

impl Catalogue {
    /// Read `catalogue.yaml` directly under `root`, without inspecting linked files.
    ///
    /// # Errors
    ///
    /// Fails on unreadable YAML, a missing papers mapping or a non-string ID or title.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let path = root.as_ref().join("catalogue.yaml");
        let contents =
            fs::read_to_string(&path).with_context(|| format!("Cannot read {}", path.display()))?;
        Self::parse(&contents).with_context(|| format!("Cannot parse {}", path.display()))
    }

    /// Read metadata from YAML in memory. This does not validate a checkout.
    ///
    /// ```
    /// let c = pegma::Catalogue::parse("papers: {grit: {title: Graph Transformer}}")?;
    /// assert_eq!(c.search("graph").next().map(|p| p.id.as_str()), Some("grit"));
    /// # Ok::<(), anyhow::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Fails on malformed YAML or missing paper IDs or titles.
    pub fn parse(yaml: &str) -> Result<Self> {
        let value: Value = serde_yaml::from_str(yaml)?;
        let records = value["papers"]
            .as_mapping()
            .context("Expected a papers mapping")?;
        let mut papers = Vec::with_capacity(records.len());
        for (key, record) in records {
            let id = key.as_str().context("Expected a paper ID")?;
            papers.push(Paper {
                id: id.to_owned(),
                title: record["title"]
                    .as_str()
                    .with_context(|| format!("Expected a title for {id}"))?
                    .to_owned(),
                methods: record["methods"]
                    .as_sequence()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                venue: record["venue"].as_str().map(str::to_owned),
            });
        }
        Ok(Self { papers })
    }

    /// All works in catalogue order.
    pub fn papers(&self) -> &[Paper] {
        &self.papers
    }

    /// Match a case-insensitive substring as in `pegma list QUERY`.
    pub fn search(&self, query: &str) -> impl Iterator<Item = &Paper> {
        let query = Query::new(query);
        self.papers
            .iter()
            .filter(move |p| query.matches(&p.id, &p.title, &p.methods, p.venue.as_deref()))
    }
}

/// A case-insensitive text query reusable across many records.
pub struct Query(String);

impl Query {
    /// Prepare a literal substring for matching.
    pub fn new(text: &str) -> Self {
        Self(text.to_lowercase())
    }

    /// Search a work's ID, title, method names and venue.
    pub fn matches(&self, id: &str, title: &str, methods: &[String], venue: Option<&str>) -> bool {
        format!(
            "{id}\n{title}\n{}\n{}",
            methods.join("\n"),
            venue.unwrap_or_default()
        )
        .to_lowercase()
        .contains(&self.0)
    }
}
