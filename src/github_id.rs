//! Parse GitHub repository links offline.
use anyhow::{Context, Result, ensure};

/// A GitHub repository with a normalized clone URL.
#[derive(Debug, PartialEq, Eq)]
pub struct GitHub {
    /// HTTPS or SSH clone URL, preserving the input transport for SSH.
    pub url: String,
    identity: String,
}
impl GitHub {
    /// Parse an HTTP, HTTPS or SSH GitHub repository address.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid names, other hosts or paths inside a repository.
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
    /// Lowercase catalogue ID in `owner_repository` form.
    pub fn id(&self) -> String {
        self.identity.replace('/', "_")
    }

    /// Case-insensitive `owner/name`, independent of URL form.
    pub fn identity(&self) -> &str {
        &self.identity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_urls_normalize_without_losing_ssh_transport() {
        let https = GitHub::parse("https://github.com/Owner/Pearl-PE.git/").unwrap();
        for url in [
            "https://www.github.com/owner/pearl-pe",
            "git@github.com:OWNER/PEARL-PE.git",
            "ssh://git@github.com/Owner/Pearl-PE",
        ] {
            assert_eq!(GitHub::parse(url).unwrap().identity, https.identity);
        }
        assert_eq!(https.id(), "owner_pearl-pe");
        assert_eq!(
            GitHub::parse("git@github.com:Owner/Pearl-PE").unwrap().url,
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
            assert!(GitHub::parse(url).is_err(), "{url}");
        }
    }
}
