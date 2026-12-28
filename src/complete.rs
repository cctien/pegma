//! Dynamic shell completion: `pegma completion <shell>` prints a script that asks
//! pegma (as `COMPLETE=<shell> pegma -- …`) for candidates, including catalogue IDs.
use anyhow::{Context, Result};
use clap::CommandFactory;
use clap_complete::{CompletionCandidate, env::Shells};
use serde_yaml::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// Print the registration script for the installed binary.
pub fn registration(shell: &str) -> Result<()> {
    let bash = shell == "bash";
    let shells = Shells::builtins();
    let shell = shells.completer(shell).context("Unsupported shell")?;
    // The binary's own path, so completion bypasses wrappers such as version-manager shims.
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().context("Non-UTF8 pegma path")?;
    let mut out = Vec::new();
    shell.write_registration("COMPLETE", "pegma", "pegma", exe, &mut out)?;
    if bash {
        // Readline leaves spaces unquoted by default. Enabling filename
        // quoting for *every* candidate appends / to IDs matching directories.
        // Bash 4.4 introduced function-local shell options and nosort.
        out.extend_from_slice(
            br#"
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
    _pegma_complete() {
        local -
        set -f
        _clap_complete_pegma "$@"
        if [[ ${BLE_VERSION-} ]]; then
            # ble.sh already quotes words. A catalogue ID can also name a directory.
            compopt -o ble/no-mark-directories 2>/dev/null || :
            return
        fi
        local value
        for value in "${COMPREPLY[@]}"; do
            if [[ $value == *[![:alnum:]_./:+,=@%-]* ]]; then
                compopt -o filenames
                break
            fi
        done
    }
    complete -o nospace -o bashdefault -o nosort -F _pegma_complete pegma
fi
"#,
        );
    }
    std::io::stdout().write_all(&out)?;
    Ok(())
}

// Completion must never fail loudly: an unreadable catalogue yields no candidates.
// clap_complete invokes candidates without a parsed command. Reuse the CLI
// parser on the completed words before the cursor, tolerating unfinished flags.
fn context() -> Option<clap::ArgMatches> {
    let mut words: Vec<_> = std::env::args_os().skip(2).collect();
    let cursor = std::env::var("_CLAP_COMPLETE_INDEX")
        .ok()
        .and_then(|i| i.parse().ok())
        .unwrap_or(words.len().saturating_sub(1));
    words.truncate(cursor);
    crate::Cli::command()
        .ignore_errors(true)
        .try_get_matches_from(words)
        .ok()
}

fn root(args: &clap::ArgMatches, whole_store: bool) -> Option<PathBuf> {
    let mut cwd = std::env::current_dir().ok()?;
    if let Some(dir) = args.get_one::<PathBuf>("directory") {
        cwd = cwd.join(dir).canonicalize().ok()?;
    }
    let collection = crate::discover_root(&cwd)
        .ok()
        .or_else(|| match crate::shelf::search::find(&cwd).ok()? {
            crate::shelf::search::Search::Found(root) => Some(root),
            crate::shelf::search::Search::Unconfigured
            | crate::shelf::search::Search::Missing(_) => None,
        });
    let explicit = args.get_one::<PathBuf>("store").map(|path| cwd.join(path));
    if whole_store
        || args.get_flag("in_store")
        || (explicit.is_some() && !crate::shelf::has_manifest(collection.as_deref()?).ok()?)
    {
        crate::store::locate(explicit.as_deref(), collection.as_deref()).ok()
    } else {
        collection
    }
}

fn catalogue(root: &Path) -> Option<Value> {
    serde_yaml::from_str(&fs::read_to_string(root.join("catalogue.yaml")).ok()?).ok()
}
fn candidates(whole_store: bool, section: &str, help: &str) -> Vec<CompletionCandidate> {
    let Some(catalogue) = context().and_then(|args| catalogue(&root(&args, whole_store)?)) else {
        return Vec::new();
    };
    let Some(entries) = catalogue[section].as_mapping() else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(id, entry)| {
            let candidate =
                CompletionCandidate::new(id.as_str().filter(|s| !s.chars().any(char::is_control))?);
            Some(match entry[help].as_str() {
                Some(help) => candidate.help(Some(crate::show::plain(help).into())),
                None => candidate,
            })
        })
        .collect()
}
pub fn papers() -> Vec<CompletionCandidate> {
    candidates(false, "papers", "title")
}
pub fn repositories() -> Vec<CompletionCandidate> {
    candidates(false, "repositories", "url")
}
// Store IDs, for commands that draw from the whole store (`pegma include`).
pub fn store_papers() -> Vec<CompletionCandidate> {
    candidates(true, "papers", "title")
}
pub fn store_repositories() -> Vec<CompletionCandidate> {
    candidates(true, "repositories", "url")
}
/// The store's shelf IDs, from its definitions, with their titles.
pub fn shelves() -> Vec<CompletionCandidate> {
    let Some(store) = context().and_then(|args| root(&args, true)) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(store.join("shelves")) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let id = path
                .file_stem()?
                .to_str()
                .filter(|_| path.extension().is_some_and(|e| e == "yaml"))?
                .to_owned();
            let title = serde_yaml::from_str::<Value>(&fs::read_to_string(&path).ok()?)
                .ok()
                .and_then(|definition| definition["title"].as_str().map(str::to_owned));
            Some(CompletionCandidate::new(id).help(title.map(|t| crate::show::plain(&t).into())))
        })
        .collect()
}

fn suggestions(values: impl IntoIterator<Item = String>) -> Vec<CompletionCandidate> {
    values
        .into_iter()
        .filter(|v| !v.is_empty() && !v.chars().any(char::is_control))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(CompletionCandidate::new)
        .collect()
}

fn metadata(field: &str) -> Vec<CompletionCandidate> {
    let Some(c) = context().and_then(|args| catalogue(&root(&args, false)?)) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    for paper in c["papers"]
        .as_mapping()
        .into_iter()
        .flat_map(|m| m.values())
    {
        let value = &paper[field];
        if let Some(s) = value.as_str() {
            values.push(s.to_owned());
        } else if let Some(items) = value.as_sequence() {
            values.extend(items.iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    suggestions(values)
}
pub fn methods() -> Vec<CompletionCandidate> {
    metadata("methods")
}
pub fn venues() -> Vec<CompletionCandidate> {
    metadata("venue")
}

// A paper-specific option has useful completions only after an unambiguous term.
fn selected(
    f: impl FnOnce(&Path, &Value, &clap::ArgMatches) -> Option<Vec<String>>,
) -> Vec<CompletionCandidate> {
    let lookup = || {
        let args = context()?;
        let dir = root(&args, false)?;
        let c = catalogue(&dir)?;
        let (name, sub) = args.subcommand()?;
        let id = if name == "bib" {
            let mut ids = sub.get_many::<String>("ids")?;
            let id = ids.next()?;
            if ids.next().is_some() {
                return None;
            }
            id.clone()
        } else {
            let term = sub.try_get_one::<String>("term").ok()??;
            let mut matches = crate::locate::matches(&c, term).ok()?;
            if matches.len() != 1 {
                return None;
            }
            matches.pop()?
        };
        f(&dir, c["papers"].get(&id)?, sub)
    };
    suggestions(lookup().unwrap_or_default())
}
pub fn revisions() -> Vec<CompletionCandidate> {
    selected(|_, paper, _| {
        Some(
            paper["documents"]
                .as_sequence()?
                .iter()
                .filter_map(|doc| {
                    crate::documents::arxiv(paper, doc)
                        .ok()??
                        .version
                        .map(|n| n.to_string())
                })
                .collect(),
        )
    })
}
pub fn pdfs() -> Vec<CompletionCandidate> {
    selected(|_, paper, _| {
        Some(
            paper["documents"]
                .as_sequence()?
                .iter()
                .filter_map(|doc| doc["path"].as_str())
                .filter(|p| p.to_ascii_lowercase().ends_with(".pdf"))
                .map(str::to_owned)
                .collect(),
        )
    })
}
pub fn versions() -> Vec<CompletionCandidate> {
    selected(|dir, paper, _| {
        Some(
            crate::citations::History::load(dir, paper)
                .ok()?
                .records
                .into_keys()
                .collect(),
        )
    })
}
pub fn sections() -> Vec<CompletionCandidate> {
    selected(|dir, paper, sub| {
        let reading = sub.try_contains_id("outline").is_ok();
        if reading && (sub.get_flag("tex") || sub.contains_id("pdf")) {
            return None;
        }
        let crate::reading::Source::Html { path, .. } = crate::reading::html(paper).ok()?? else {
            return None;
        };
        let path = crate::local(dir, &path).ok()?;
        if !path.is_file() {
            return None;
        }
        let markdown = fs::read_to_string(path).ok()?;
        Some(
            crate::search::markdown_headings(markdown.lines())
                .into_iter()
                .filter_map(|(_, _, h)| {
                    let (title, anchor) = crate::html::anchor(&h);
                    (anchor.is_some() || reading).then(|| title.to_owned())
                })
                .collect(),
        )
    })
}
