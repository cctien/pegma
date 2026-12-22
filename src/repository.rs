//! GitHub repository imports as Git submodules, rolled back if any step fails.
use super::{clean, map, run, save, seq, submodule, text, validate};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde_yaml::{Mapping, Value};
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Role {
    Reference,
    Official,
}
impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Official => "official",
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct Repository {
    pub url: String,
    identity: String,
}
impl Repository {
    pub fn parse(url: &str) -> Result<Self> {
        let url = url.trim();
        let (path, ssh) = if let Some(path) = url.strip_prefix("git@github.com:") {
            (path, true)
        } else if let Some(path) = url.strip_prefix("ssh://git@github.com/") {
            (path, true)
        } else {
            let rest = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .context("Expected a GitHub repository URL")?;
            let (host, path) = rest
                .split_once('/')
                .context("Missing GitHub owner and repository")?;
            ensure!(
                matches!(host, "github.com" | "www.github.com"),
                "Only GitHub repositories are supported"
            );
            (path, false)
        };
        let path = path.strip_suffix('/').unwrap_or(path);
        let (owner, name) = path
            .split_once('/')
            .context("Expected github.com/owner/repository")?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        ensure!(
            !owner.is_empty()
                && owner.len() <= 39
                && owner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !owner.starts_with('-')
                && !owner.ends_with('-'),
            "Invalid GitHub owner"
        );
        ensure!(
            !name.is_empty()
                && name.len() <= 100
                && !matches!(name, "." | "..")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "Expected a GitHub repository URL, not a branch, file, or issue URL"
        );
        let identity = format!("{owner}/{name}").to_ascii_lowercase();
        let url = if ssh {
            format!("git@github.com:{owner}/{name}.git")
        } else {
            format!("https://github.com/{owner}/{name}.git")
        };
        Ok(Self { url, identity })
    }
    pub fn id(&self) -> String {
        self.identity.replace('/', "_")
    }

    /// Case-insensitive `owner/name`, independent of URL form.
    pub fn identity(&self) -> &str {
        &self.identity
    }
}
pub(crate) fn migrated_ids(
    catalogue: &Value,
) -> Result<(Value, std::collections::BTreeMap<String, String>)> {
    let mut replacements = std::collections::BTreeMap::new();
    let mut owners = std::collections::BTreeMap::new();
    let mut repositories = Mapping::new();
    for (old, entry) in map(&catalogue["repositories"])? {
        let old = text(old)?;
        let url = text(&entry["url"])?;
        let new = Repository::parse(url).map_or_else(|_| old.to_owned(), |repo| repo.id());
        if let Some(previous) = owners.insert(new.clone(), old.to_owned()) {
            anyhow::bail!(
                "Repository IDs {previous} and {old} both map to {new}. Resolve the conflicting records before migrating"
            );
        }
        if old != new {
            replacements.insert(old.to_owned(), new.clone());
        }
        repositories.insert(new.into(), entry.clone());
    }
    let mut next = catalogue.clone();
    next["repositories"] = repositories.into();
    for paper in next["papers"]
        .as_mapping_mut()
        .context("Expected papers mapping")?
        .values_mut()
    {
        if let Some(links) = paper["implementations"].as_sequence_mut() {
            for link in links {
                if let Some(new) = replacements.get(text(&link["repository"])?) {
                    link["repository"] = new.as_str().into();
                }
            }
        }
    }
    Ok((next, replacements))
}

#[derive(Default)]
pub(crate) struct Import<'a> {
    pub paper: Option<&'a str>,
    pub role: Option<Role>,
    pub dry_run: bool,
}

struct Plan {
    id: String,
    path: String,
    next: Value,
    new: bool,
    changed: bool,
}
fn plan(root: &Path, c: &Value, args: &Import<'_>, repo: &Repository) -> Result<Plan> {
    let repos = map(&c["repositories"])?;
    let mut existing = Vec::new();
    for (id, entry) in repos {
        if Repository::parse(text(&entry["url"])?).is_ok_and(|r| r.identity == repo.identity) {
            existing.push(text(id)?.to_owned());
        }
    }
    ensure!(
        existing.len() <= 1,
        "Repository URL is registered under multiple IDs; resolve the duplicate catalogue entries first"
    );
    let new = existing.is_empty();
    let id = existing.pop().unwrap_or_else(|| repo.id());
    let path = if new {
        format!("code/{id}")
    } else {
        text(&c["repositories"][&id]["path"])?.to_owned()
    };
    if new {
        ensure!(
            !repos.contains_key(Value::String(id.clone())),
            "Repository ID {id} is already used by another URL. Run `pegma migrate-code-ids --dry-run` to inspect existing IDs"
        );
        ensure!(
            root.join(&path).symlink_metadata().is_err(),
            "Repository destination {path} already exists. Move it out of the way before importing"
        );
        if let Ok(metadata) = root.join("code").symlink_metadata() {
            ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                "code/ must be a real directory for code imports"
            );
        }
    }
    let mut next = c.clone();
    if new {
        let mut entry = Mapping::new();
        entry.insert("path".into(), path.clone().into());
        entry.insert("url".into(), repo.url.clone().into());
        next["repositories"]
            .as_mapping_mut()
            .context("Expected repositories mapping")?
            .insert(id.clone().into(), Value::Mapping(entry));
    }
    if let Some(paper) = args.paper {
        crate::catalogue::require(map(&c["papers"])?, "paper", paper)?;
        let links = next["papers"][paper]["implementations"]
            .as_sequence_mut()
            .context("Expected implementations list")?;
        if let Some(link) = links
            .iter_mut()
            .find(|link| link["repository"].as_str() == Some(&id))
        {
            if let Some(role) = args.role {
                link["role"] = role.as_str().into();
            }
        } else {
            let mut link = Mapping::new();
            link.insert("repository".into(), id.clone().into());
            link.insert(
                "role".into(),
                args.role.unwrap_or(Role::Reference).as_str().into(),
            );
            links.push(Value::Mapping(link));
        }
    }
    let changed = next != *c;
    Ok(Plan {
        id,
        path,
        next,
        new,
        changed,
    })
}
pub(crate) fn preview_path(root: &Path, catalogue: &Value, repo: &Repository) -> Result<String> {
    Ok(plan(root, catalogue, &Import::default(), repo)?.path)
}
fn default_branch(root: &Path, url: &str) -> Result<String> {
    Ok(crate::code::remote_head(root, url)?.0)
}
/// Register (or link) a repository; returns its ID.
pub(crate) fn add(
    root: &Path,
    c: &mut Value,
    args: &Import<'_>,
    repo: &Repository,
) -> Result<String> {
    let plan = plan(root, c, args, repo)?;
    let id = plan.id.clone();
    if !plan.changed {
        println!("{id} is already registered with the requested relationships; no changes.");
        return Ok(id);
    }
    if !args.dry_run {
        clean(root)?;
    }
    let branch = if plan.new {
        Some(default_branch(root, &repo.url)?)
    } else {
        None
    };
    println!(
        "{}: {} at {}",
        if plan.new { "Import" } else { "Link" },
        plan.id,
        plan.path
    );
    if let Some(branch) = &branch {
        println!("Upstream: {} ({branch}); Git submodule", repo.url);
    }
    if let Some(paper) = args.paper {
        let links = seq(&plan.next["papers"][paper]["implementations"])?;
        let link = links
            .iter()
            .find(|link| link["repository"].as_str() == Some(&plan.id))
            .context("Missing planned relationship")?;
        println!("Paper: {paper} (role: {})", text(&link["role"])?);
    }
    if args.dry_run {
        println!("Preview only; no files or commits changed.");
        return Ok(id);
    }
    apply(root, c, plan, &repo.url)?;
    Ok(id)
}
fn apply(root: &Path, c: &mut Value, plan: Plan, fetch_url: &str) -> Result<()> {
    clean(root)?;
    let toplevel = run(root, &["git", "rev-parse", "--show-toplevel"])?;
    ensure!(
        Path::new(toplevel.trim()).canonicalize()? == root.canonicalize()?,
        "Code imports require catalogue.yaml at the Git repository root"
    );
    let head = run(root, &["git", "rev-parse", "HEAD"])?;
    let original = fs::read(root.join("catalogue.yaml"))?;
    ensure!(
        serde_yaml::from_slice::<Value>(&original)? == *c,
        "Catalogue changed; retry the import"
    );
    // Resolve identity before fetching. Do not silently invent authors for commits.
    run(root, &["git", "config", "--get", "user.name"])
        .context("Set git user.name before importing code")?;
    run(root, &["git", "config", "--get", "user.email"])
        .context("Set git user.email before importing code")?;
    let url = text(&plan.next["repositories"][&plan.id]["url"])?.to_owned();
    let result = (|| -> Result<()> {
        if plan.new {
            submodule::adopt(root, &plan.id, &plan.path, &url, fetch_url, None)?;
        }
        validate(root, &plan.next)?;
        save(root, &plan.next)?;
        run(root, &["git", "add", "--", "catalogue.yaml"])?;
        crate::git::commit(
            root,
            &format!("Register {} code and paper relationships", plan.id),
            &[],
        )?;
        Ok(())
    })();
    if let Err(error) = result {
        // The tree was clean, so resetting discards only this import.
        run(root, &["git", "reset", "-q", "--hard", head.trim()]).ok();
        if plan.new {
            fs::remove_dir_all(root.join(&plan.path)).ok();
            fs::remove_dir(root.join("code")).ok();
            if let Ok(module) = submodule::module_dir(root, &plan.id) {
                fs::remove_dir_all(module).ok();
            }
        }
        return Err(error);
    }
    *c = plan.next;
    println!(
        "{} saved in {} (Git commits created; not pushed).",
        plan.id, plan.path
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const REPO: &str = "https://github.com/Owner/Example";
    fn args() -> Import<'static> {
        Import {
            paper: Some("paper-a"),
            ..Default::default()
        }
    }
    fn init(path: &Path) {
        fs::create_dir_all(path).unwrap();
        run(path, &["git", "init", "-q", "-b", "main"]).unwrap();
        run(path, &["git", "config", "user.name", "Pegma Test"]).unwrap();
        run(
            path,
            &["git", "config", "user.email", "test@example.invalid"],
        )
        .unwrap();
        run(path, &["git", "config", "commit.gpgsign", "false"]).unwrap();
    }
    fn commit(path: &Path) {
        run(path, &["git", "add", "."]).unwrap();
        run(path, &["git", "commit", "-qm", "Fixture"]).unwrap();
    }
    fn collection() -> (tempfile::TempDir, Value) {
        let dir = tempfile::tempdir().unwrap();
        init(dir.path());
        fs::create_dir_all(dir.path().join("papers/a")).unwrap();
        fs::write(dir.path().join("papers/a/citation.bib"), "citation").unwrap();
        fs::write(dir.path().join("papers/a/README.md"), "notes").unwrap();
        let c: Value = serde_yaml::from_str("{repositories: {}, papers: {paper-a: {title: A, directory: papers/a, citation: papers/a/citation.bib, methods: [], sources: {}, documents: [], implementations: [], related: []}}, custom: preserved}").unwrap();
        save(dir.path(), &c).unwrap();
        commit(dir.path());
        (dir, c)
    }
    #[test]
    fn github_urls_normalize_without_losing_ssh_transport() {
        let https = Repository::parse("https://github.com/Owner/Pearl-PE.git/").unwrap();
        for url in [
            "https://www.github.com/owner/pearl-pe",
            "git@github.com:OWNER/PEARL-PE.git",
            "ssh://git@github.com/Owner/Pearl-PE",
        ] {
            assert_eq!(Repository::parse(url).unwrap().identity, https.identity);
        }
        assert_eq!(https.id(), "owner_pearl-pe");
        assert_eq!(
            Repository::parse("git@github.com:Owner/Pearl-PE")
                .unwrap()
                .url,
            "git@github.com:Owner/Pearl-PE.git"
        );
        for url in [
            "https://github.com/owner/repo/tree/main",
            "https://github.com/owner/repo?tab=readme",
            "https://github.com/owner/repo/issues/1",
            "https://github.com.evil/owner/repo",
            "https://github.com@evil/owner/repo",
            "https://github.com/owner/..",
            "https://github.com/owner/%2e%2e",
            "file:///tmp/repo",
        ] {
            assert!(Repository::parse(url).is_err(), "{url}");
        }
    }
    #[test]
    fn real_submodule_import_links_and_can_be_updated() {
        let upstream = tempfile::tempdir().unwrap();
        init(upstream.path());
        fs::write(upstream.path().join("README.md"), "original upstream").unwrap();
        commit(upstream.path());
        let (root, mut c) = collection();
        let repo = Repository::parse(REPO).unwrap();
        let plan = plan(root.path(), &c, &args(), &repo).unwrap();
        let branch = default_branch(root.path(), upstream.path().to_str().unwrap()).unwrap();
        apply(root.path(), &mut c, plan, upstream.path().to_str().unwrap()).unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("code/owner_example/README.md")).unwrap(),
            "original upstream"
        );
        assert_eq!(c["custom"], "preserved");
        assert_eq!(
            c["papers"]["paper-a"]["implementations"][0]["role"],
            "reference"
        );
        clean(root.path()).unwrap();
        assert!(
            submodule::pinned(root.path(), "code/owner_example")
                .unwrap()
                .is_some()
        );
        assert_eq!(
            run(
                root.path(),
                &[
                    "git",
                    "config",
                    "-f",
                    ".gitmodules",
                    "--get",
                    "submodule.owner_example.path"
                ],
            )
            .unwrap()
            .trim(),
            "code/owner_example"
        );
        fs::write(upstream.path().join("new.txt"), "next version").unwrap();
        commit(upstream.path());
        submodule::update(
            root.path(),
            "code/owner_example",
            upstream.path().to_str().unwrap(),
            &branch,
        )
        .unwrap();
        run(root.path(), &["git", "commit", "-qam", "Update"]).unwrap();
        assert!(root.path().join("code/owner_example/new.txt").is_file());
        let original_head = run(root.path(), &["git", "rev-parse", "HEAD"]).unwrap();
        assert!(!plan_for(root.path(), &c, &args(), &repo).changed);
        let mut official = args();
        official.role = Some(Role::Official);
        let plan = plan_for(root.path(), &c, &official, &repo);
        assert!(!plan.new);
        // Existing-repository relationships need no upstream access.
        apply(root.path(), &mut c, plan, "/nonexistent/upstream").unwrap();
        assert_ne!(
            original_head,
            run(root.path(), &["git", "rev-parse", "HEAD"]).unwrap()
        );
        assert_eq!(
            c["papers"]["paper-a"]["implementations"][0]["role"],
            "official"
        );
        assert!(!plan_for(root.path(), &c, &args(), &repo).changed); // no implicit downgrade
    }
    fn plan_for(root: &Path, c: &Value, args: &Import<'_>, repo: &Repository) -> Plan {
        plan(root, c, args, repo).unwrap()
    }
    #[test]
    fn invalid_links_collisions_and_failed_fetch_leave_collection_unchanged() {
        let (root, mut c) = collection();
        let original = fs::read(root.path().join("catalogue.yaml")).unwrap();
        let head = run(root.path(), &["git", "rev-parse", "HEAD"]).unwrap();
        let repo = Repository::parse(REPO).unwrap();
        let mut unknown = args();
        unknown.paper = Some("missing");
        assert!(plan(root.path(), &c, &unknown, &repo).is_err());
        let plan = plan(root.path(), &c, &args(), &repo).unwrap();
        assert!(apply(root.path(), &mut c, plan, "/nonexistent/upstream").is_err());
        assert_eq!(
            run(root.path(), &["git", "rev-parse", "HEAD"]).unwrap(),
            head
        );
        assert_eq!(
            fs::read(root.path().join("catalogue.yaml")).unwrap(),
            original
        );
        assert!(!root.path().join("code").exists());
        clean(root.path()).unwrap();
        fs::create_dir_all(root.path().join("code/owner_example")).unwrap();
        assert!(super::plan(root.path(), &c, &args(), &repo).is_err());
    }
}
