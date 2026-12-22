//! Suggest code repositories mentioned by a paper; nothing is imported automatically.
use crate::{local, map, repository::Repository, select, seq, text};
use anyhow::Result;
use serde_yaml::Value;
use std::{collections::BTreeMap, fs, path::Path};

/// Links that conference style files carry in every paper.
const TEMPLATES: &[&str] = &["goodfeli/dlbook_notation"];

#[derive(Debug, Default)]
pub struct Candidate {
    pub url: String,
    pub places: Vec<String>,
    /// Every mention sits inside a TeX comment.
    pub commented: bool,
}

/// GitHub repository links found in text, keyed by normalized identity.
#[derive(Debug, Default)]
pub struct Candidates(pub BTreeMap<String, Candidate>);
impl Candidates {
    /// `tex` enables TeX escapes (`\_`) and `%` comments.
    pub fn scan(&mut self, content: &str, origin: &str, tex: bool) {
        for (number, line) in content.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            let comment = tex.then(|| comment_start(line)).flatten();
            let mut from = 0;
            while let Some(found) = lower[from..].find("github.com/") {
                let start = from + found;
                from = start + "github.com/".len();
                let mut path = String::new();
                let mut chars = line[from..].chars().peekable();
                while let Some(c) = chars.next() {
                    if tex && c == '\\' && chars.peek() == Some(&'_') {
                        continue;
                    }
                    if c.is_alphanumeric() || "-_./".contains(c) {
                        path.push(c);
                    } else {
                        break;
                    }
                }
                let mut parts = path.split('/').filter(|p| !p.is_empty());
                let (Some(owner), Some(name)) = (parts.next(), parts.next()) else {
                    continue;
                };
                let name = name.trim_end_matches('.');
                let Ok(repo) = Repository::parse(&format!("https://github.com/{owner}/{name}"))
                else {
                    continue;
                };
                if TEMPLATES.contains(&repo.identity()) {
                    continue;
                }
                let place = if tex || origin.ends_with(".md") {
                    format!("{origin}:{}", number + 1)
                } else {
                    origin.to_owned()
                };
                let commented = comment.is_some_and(|c| c < start);
                let entry = self
                    .0
                    .entry(repo.identity().to_owned())
                    .or_insert_with(|| Candidate {
                        url: repo.url.trim_end_matches(".git").to_owned(),
                        places: Vec::new(),
                        commented: true,
                    });
                entry.commented &= commented;
                if !entry.places.contains(&place) {
                    entry.places.push(place);
                }
            }
        }
    }
    pub fn scan_tex(&mut self, root: &Path, dir: &Path) -> Result<()> {
        let mut files = Vec::new();
        collect_tex(dir, &mut files)?;
        files.sort();
        for file in files {
            let Ok(bytes) = fs::read(&file) else {
                continue;
            };
            let origin = file
                .strip_prefix(root)
                .unwrap_or(&file)
                .display()
                .to_string();
            self.scan(&String::from_utf8_lossy(&bytes), &origin, true);
        }
        Ok(())
    }
}
fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    (0..bytes.len()).find(|&i| {
        bytes[i] == b'%' && bytes[..i].iter().rev().take_while(|b| **b == b'\\').count() % 2 == 0
    })
}
fn collect_tex(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_tex(&entry.path(), out)?;
        } else if kind.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("tex"))
        {
            out.push(entry.path());
        }
    }
    Ok(())
}

/// Describe candidates relative to what the catalogue already registers.
pub fn describe(catalogue: &Value, paper: &str, found: &Candidates) -> Result<Vec<String>> {
    let mut registered = BTreeMap::new();
    for (id, repo) in map(&catalogue["repositories"])? {
        if let Ok(r) = Repository::parse(text(&repo["url"])?) {
            registered.insert(r.identity().to_owned(), text(id)?.to_owned());
        }
    }
    let linked: Vec<String> = catalogue["papers"][paper]["implementations"]
        .as_sequence()
        .map(|links| {
            links
                .iter()
                .filter_map(|l| l["repository"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let mut ordered: Vec<_> = found.0.iter().collect();
    // Uncommented, frequently mentioned links first.
    ordered.sort_by_key(|(_, c)| (c.commented, std::cmp::Reverse(c.places.len())));
    let mut lines = Vec::new();
    for (identity, candidate) in ordered {
        let mut places = candidate.places.clone();
        if places.len() > 3 {
            let more = places.len() - 3;
            places.truncate(3);
            places.push(format!("+{more} more"));
        }
        let status = match registered.get(identity) {
            Some(id) if linked.contains(id) => format!("linked as {id}"),
            Some(id) => format!(
                "registered as {id}; link: pegma attach {paper} {}",
                candidate.url
            ),
            None => format!(
                "import: pegma attach {paper} {} (add --role official if it is)",
                candidate.url
            ),
        };
        lines.push(format!(
            "  {}{}\n    found in {}\n    {status}",
            candidate.url,
            if candidate.commented {
                " (only in TeX comments)"
            } else {
                ""
            },
            places.join(", "),
        ));
    }
    Ok(lines)
}

/// Offline scan of abstracts and TeX sources; defaults to papers
/// without linked code.
pub fn find_code(root: &Path, catalogue: &Value, ids: Vec<String>) -> Result<()> {
    let explicit = !ids.is_empty();
    let mut any = false;
    for id in select(map(&catalogue["papers"])?, ids)? {
        let paper = &catalogue["papers"][&id];
        if !explicit && !seq(&paper["implementations"])?.is_empty() {
            continue;
        }
        any = true;
        let mut found = Candidates::default();
        if let Some(summary) = paper["abstract"].as_str() {
            found.scan(summary, "abstract", false);
        }
        for document in seq(&paper["documents"])? {
            if let Some(path) = document["tex_source"]["path"].as_str() {
                found.scan_tex(root, &local(root, path)?)?;
            }
        }
        println!("{id}: {}", text(&paper["title"])?);
        let lines = describe(catalogue, &id, &found)?;
        if lines.is_empty() {
            println!("  No GitHub links in the abstract or TeX source.");
        }
        for line in lines {
            println!("{line}");
        }
        if let Some(status) = paper["implementation_status"].as_str() {
            println!("  Status: {status}");
        }
    }
    if !any {
        println!("Every paper has linked code. Name paper IDs to scan them anyway.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_tex_escaped_urls_comments_and_dedupes() {
        let mut found = Candidates::default();
        found.scan(
            "Code: \\url{https://github.com/Owner/My\\_Repo}.\n% old: github.com/anon/hidden\nSee https://github.com/owner/my_repo/tree/main and github.com/owner.\n",
            "main.tex",
            true,
        );
        let repo = &found.0["owner/my_repo"];
        assert_eq!(repo.url, "https://github.com/Owner/My_Repo");
        assert_eq!(repo.places, ["main.tex:1", "main.tex:3"]);
        assert!(!repo.commented);
        assert!(found.0["anon/hidden"].commented);
        assert_eq!(found.0.len(), 2);
        let mut plain = Candidates::default();
        plain.scan("Code at https://github.com/a/b.", "abstract", false);
        assert_eq!(plain.0["a/b"].places, ["abstract"]);
        assert_eq!(comment_start("50\\% of % x"), Some(8));
    }
    #[test]
    fn describes_registration_state() {
        let c: Value = serde_yaml::from_str(r#"{repositories: {B: {path: code/B, url: "https://github.com/a/b.git"}}, papers: {p: {implementations: [{repository: B, role: official}]}, q: {implementations: []}}}"#).unwrap();
        let mut found = Candidates::default();
        found.scan(
            "https://github.com/A/B https://github.com/x/y",
            "abstract",
            false,
        );
        let p = describe(&c, "p", &found).unwrap().join("\n");
        assert!(p.contains("linked as B"));
        assert!(p.contains("pegma attach p https://github.com/x/y (add --role official"));
        let q = describe(&c, "q", &found).unwrap().join("\n");
        assert!(q.contains("registered as B; link: pegma attach q https://github.com/A/B"));
    }
}
