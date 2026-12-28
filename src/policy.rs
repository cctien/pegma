//! Read user preferences once per invocation, independently of catalogue data.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Reading {
    #[default]
    Published,
    Arxiv,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub reading_version: Reading,
    pub updates: Updates,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Updates {
    pub keep_revisions: bool,
    pub recent_days: u32,
    pub preprint_days: u32,
    pub published_days: u32,
    pub archive_days: u32,
    pub website_days: u32,
    pub daily_requests: u32,
    pub per_run: u32,
    pub websites: Vec<String>,
    pub repositories: BTreeMap<String, Tracking>,
}
#[derive(Default, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tracking {
    #[default]
    Branch,
    Tags,
    Pinned,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            keep_revisions: false,
            recent_days: 1,
            preprint_days: 14,
            published_days: 30,
            archive_days: 90,
            website_days: 14,
            daily_requests: 200,
            per_run: 40,
            websites: vec![],
            repositories: BTreeMap::new(),
        }
    }
}
fn read() -> Result<Preferences> {
    let Some(file) = crate::store::config_file() else {
        return Ok(Preferences::default());
    };
    let settings: Preferences = crate::store::read_config(&file)?
        .try_into()
        .with_context(|| format!("Invalid preferences in {}", file.display()))?;
    let u = &settings.updates;
    ensure!(
        [
            u.recent_days,
            u.preprint_days,
            u.published_days,
            u.archive_days,
            u.website_days,
            u.daily_requests,
            u.per_run
        ]
        .iter()
        .all(|&v| v > 0),
        "Update intervals and budgets must be positive"
    );
    Ok(settings)
}
pub fn get() -> Result<&'static Preferences> {
    static SETTINGS: OnceLock<Result<Preferences, String>> = OnceLock::new();
    SETTINGS
        .get_or_init(|| read().map_err(|e| format!("{e:#}")))
        .as_ref()
        .map_err(|message| anyhow::anyhow!("{message}"))
}
