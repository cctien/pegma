//! Check and commit changes in the store or a local shelf, and publish the store.
use crate::{
    catalogue::validate,
    check, git,
    git::{MARK, TRAILER, has_upstream},
    map, run, seq,
    shelf::Shelf,
    store::load,
    text,
};
use anyhow::{Context, Result, bail};
use serde_yaml::Value;
use std::{path::Path, process::Command};

/// What `pegma check --strict` refuses at `root`, and the catalogue when it loads.
fn problems(root: &Path) -> Result<(Vec<String>, Option<Value>)> {
    let c = load(root)?;
    if !root.join(crate::shelf::MANIFEST).is_file() {
        crate::shelf::definitions::check(root, &c)?;
    }
    if let Err(error) = validate(root, &c) {
        return Ok((vec![format!("{error:#}")], None));
    }
    Ok((check::warnings(root, &c)?, Some(c)))
}
fn under(path: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    path == dir || path.starts_with(&format!("{dir}/"))
}
/// Store changes Pegma never makes: a downloaded document or TeX source edited or
/// deleted in place, or code edited or moved off its recorded commit.
fn unexpected(c: &Value, changes: &[(String, String)]) -> Result<Vec<String>> {
    let mut documents = Vec::new();
    for paper in map(&c["papers"])?.values() {
        for d in seq(&paper["documents"])? {
            documents.push(text(&d["path"])?.to_owned());
            for owned in [&d["tex_source"]["path"], &d["html"]["path"]] {
                if let Some(path) = owned.as_str() {
                    documents.push(path.to_owned());
                }
            }
        }
    }
    let mut repositories = Vec::new();
    for repo in map(&c["repositories"])?.values() {
        repositories.push(text(&repo["path"])?.trim_end_matches('/').to_owned());
    }
    let mut out = Vec::new();
    for (status, path) in changes {
        if repositories.iter().any(|r| r == path) {
            out.push(format!(
                "{path} is edited or not at its recorded commit; undo with `git -C {path} restore .` or `git submodule update -- {path}`, or update it with `pegma code`"
            ));
        } else if status.contains(['M', 'D']) && documents.iter().any(|d| under(path, d)) {
            out.push(format!(
                "{path} is a downloaded document, which Pegma never edits in place; undo with `git restore -- '{path}'`"
            ));
        }
    }
    Ok(out)
}

/// Commit tracked changes in the store or shelf at `root`, after checking them.
pub fn commit(root: &Path, shelf: Option<&Shelf>, message: &str) -> Result<()> {
    guard(root, true)?;
    let changes: Vec<_> = git::entries(root)?
        .into_iter()
        .filter(|(status, _)| status != "??")
        .collect();
    if changes.is_empty() {
        println!("Nothing to commit in {}", root.display());
        return Ok(());
    }
    println!("Changes in {}:", root.display());
    for (status, path) in &changes {
        println!("  {status:>2} {path}");
    }
    let (mut refusals, catalogue) = problems(root)?;
    match (shelf, &catalogue) {
        (None, Some(c)) => refusals.extend(unexpected(c, &changes)?),
        (None, None) => {}
        (Some(shelf), _) => {
            if changes.iter().any(|(_, path)| path == "catalogue.yaml") {
                refusals.push(
                    "catalogue.yaml is generated from the store; regenerate it with `pegma refresh --force`".into(),
                );
            }
            if let Err(error) = shelf.stale() {
                refusals.push(format!("pegma.yaml: {error:#}"));
            }
        }
    }
    if !refusals.is_empty() {
        bail!("Not committed:\n  - {}", refusals.join("\n  - "));
    }
    git::commit_tracked(root, changes.iter().map(|(_, path)| path.as_str()), message)?;
    println!("Committed in {} (not pushed).", root.display());
    Ok(())
}

fn push_problems(root: &Path, force: bool, hook: bool) -> Result<Vec<String>> {
    let name = root.display();
    let upstream = has_upstream(root);
    if !upstream && !hook {
        return Ok(vec![format!(
            "{name}: the branch has no upstream; push it once with `git push -u origin <branch>`"
        )]);
    }
    let mut out = Vec::new();
    if !git::entries(root)?.is_empty() {
        out.push(format!(
            "{name} has uncommitted changes; commit them with `pegma commit -m <message>`, or undo them"
        ));
    }
    let (problems, catalogue) = problems(root)?;
    out.extend(problems.into_iter().map(|p| format!("{name}: {p}")));
    if !upstream {
        return Ok(out);
    }
    let log = run(
        root,
        &[
            "git",
            "log",
            "--format=%h %s%x00%(trailers:key=Committed-by,valueonly,separator=%x2C)",
            "@{u}..HEAD",
        ],
    )?;
    let marked = TRAILER.split_once(": ").map_or("", |(_, value)| value);
    let foreign: Vec<&str> = log
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .filter(|(_, by)| by.trim() != marked)
        .map(|(commit, _)| commit)
        .collect();
    if !foreign.is_empty() && !force {
        out.push(format!(
            "{name}: commits Pegma did not make: {}; check them, then push with `pegma push --force` (or `git push --no-verify`)",
            foreign.join("; ")
        ));
    }
    if let Some(c) = &catalogue {
        out.extend(unpublished_pins(root, c)?);
    }
    Ok(out)
}
/// Code commits the store pins, changed since its upstream, that no upstream branch
/// of the code's own repository contains (as last fetched): a clone could not check
/// them out.
fn unpublished_pins(store: &Path, c: &Value) -> Result<Vec<String>> {
    let changed = run(store, &["git", "diff", "--name-only", "@{u}", "HEAD"])?;
    let mut out = Vec::new();
    for repo in map(&c["repositories"])?.values() {
        let path = text(&repo["path"])?.trim_end_matches('/');
        if !changed.lines().any(|line| line == path) {
            continue;
        }
        let tree = run(store, &["git", "ls-tree", "HEAD", "--", path])?;
        let Some(pin) = tree.split_whitespace().nth(2) else {
            continue;
        };
        let contains = run(
            &store.join(path),
            &["git", "branch", "-r", "--contains", pin],
        );
        if !contains.is_ok_and(|branches| !branches.trim().is_empty()) {
            out.push(format!(
                "{path} pins {pin}, which no upstream branch contains as last fetched; update it with `pegma code`"
            ));
        }
    }
    Ok(out)
}

/// The hook checks the store Git is pushing, independent of Pegma's configuration.
pub fn push(root: &Path, force: bool, dry_run: bool, hook: bool) -> Result<()> {
    crate::maintenance::require_checkout(root)?;
    anyhow::ensure!(
        !crate::shelf::has_manifest(root)?,
        "Shelves are local. Run `pegma push` to publish the store."
    );
    let _lock = crate::maintenance::lock(root, dry_run || hook)?;
    anyhow::ensure!(
        !git::upstream_ahead(root)?,
        "{}: the last fetched upstream has commits missing locally; run `pegma pull`",
        root.display()
    );
    let refusals = push_problems(root, force, hook)?;
    if !refusals.is_empty() {
        bail!("Not pushed:\n  - {}", refusals.join("\n  - "));
    }
    if hook {
        return Ok(());
    }
    if !dry_run {
        guard(root, true)?;
    }
    push_one(root, dry_run)
}

fn push_one(root: &Path, dry_run: bool) -> Result<()> {
    let branch = run(root, &["git", "symbolic-ref", "HEAD"])?;
    let upstream = run(
        root,
        &[
            "git",
            "for-each-ref",
            "--format=%(upstream:remotename)%09%(upstream:remoteref)",
            branch.trim(),
        ],
    )?;
    let (remote, reference) = upstream
        .trim_end_matches('\n')
        .split_once('\t')
        .filter(|(remote, reference)| !remote.is_empty() && reference.starts_with("refs/heads/"))
        .with_context(|| format!("{} has no upstream branch to push", root.display()))?;
    if dry_run {
        println!("Ready to push {}", root.display());
        return Ok(());
    }
    let status = Command::new("git")
        .args([
            "push",
            "--no-follow-tags",
            "--",
            remote,
            &format!("HEAD:{reference}"),
        ])
        .current_dir(root)
        .env(MARK, "push")
        .status()
        .context("Cannot run git push")?;
    anyhow::ensure!(status.success(), "git push failed in {}", root.display());
    println!("Pushed {}", root.display());
    Ok(())
}

/// Marks a hook as Pegma's, which it may then update; it never replaces another.
const HOOK_MARK: &str = "# Installed by Pegma";
/// Install Git hooks that send commits and pushes here through Pegma's checks:
/// `pre-commit` refuses commits Pegma does not make, and `pre-push` runs the checks
/// of `pegma push` in the store (then Git LFS's own pre-push). `--no-verify` skips either, on
/// purpose. Hooks are left alone where `core.hooksPath` points elsewhere or another
/// hook of that name exists; `loud` says so.
pub(crate) fn guard(root: &Path, loud: bool) -> Result<()> {
    if run(root, &["git", "config", "core.hooksPath"]).is_ok() {
        if loud {
            println!(
                "core.hooksPath is set in {}, so Pegma installs no hooks there",
                root.display()
            );
        }
        return Ok(());
    }
    let dir = run(
        root,
        &[
            "git",
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks",
        ],
    )?;
    let dir = Path::new(dir.trim());
    std::fs::create_dir_all(dir)?;
    let exe = std::env::current_exe()?;
    let exe = exe
        .to_str()
        .context("Non-UTF8 path to pegma")?
        .replace('\'', r"'\''");
    let hooks = [
        (
            "pre-commit",
            format!(
                "#!/bin/sh\n{HOOK_MARK}: commit with `pegma commit`, which checks the changes first.\n\
                 [ -n \"${MARK}\" ] && exit 0\n\
                 echo 'pegma: commit with `pegma commit -m <message>`, which checks the changes first;' >&2\n\
                 echo 'pegma: `git commit --no-verify` commits without the checks.' >&2\n\
                 exit 1\n"
            ),
        ),
        (
            "pre-push",
            format!(
                "#!/bin/sh\n{HOOK_MARK}: pushes are checked as `pegma push` checks them.\n\
                 if [ \"${MARK}\" != push ]; then\n\
                 \x20   pegma='{exe}'\n\
                 \x20   [ -x \"$pegma\" ] || pegma=pegma\n\
                 \x20   \"$pegma\" push --hook || exit 1\n\
                 fi\n\
                 if command -v git-lfs >/dev/null 2>&1; then\n\
                 \x20   exec git lfs pre-push \"$@\"\n\
                 fi\n"
            ),
        ),
    ];
    let shelf = crate::shelf::has_manifest(root)?;
    for (name, body) in hooks {
        if shelf && name == "pre-push" {
            continue;
        }
        let path = dir.join(name);
        match std::fs::read_to_string(&path) {
            Ok(existing) if existing == body => continue,
            Ok(existing) if !existing.contains(HOOK_MARK) => {
                if loud {
                    println!(
                        "{} is not Pegma's, so Pegma's {name} check is not installed",
                        path.display()
                    );
                }
                continue;
            }
            _ => {}
        }
        crate::store::write(&path, body.as_bytes())?;
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    }
    Ok(())
}
/// Whether Pegma's pre-push hook, which runs Git LFS's, is installed at `root`.
pub(crate) fn guards_push(root: &Path) -> bool {
    run(
        root,
        &[
            "git",
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks/pre-push",
        ],
    )
    .ok()
    .and_then(|path| std::fs::read_to_string(path.trim()).ok())
    .is_some_and(|body| body.contains(HOOK_MARK))
}
