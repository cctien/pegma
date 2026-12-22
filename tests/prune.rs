#![allow(clippy::unwrap_used, reason = "a test fails on the panic")]
mod support;
use serde_yaml::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pegma"))
        .env("PEGMA_BROWSER", "none")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}
fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(
        Command::new("git")
            .env("PEGMA", "test")
            .args(["init", "-q"])
            .arg(root)
            .status()
            .unwrap()
            .success()
    );
    let c: Value = serde_yaml::from_str(
        r#"{repositories: {}, papers: {
      a: {directory: papers/a, citation: papers/a/citation.bib,
        sources: {arxiv: 'https://arxiv.org/abs/1706.03762'}, documents: [
          {path: papers/a/v9.pdf, version: 'arXiv v9'},
          {path: papers/a/v10.pdf, version: current, arxiv: {id: '1706.03762', version: 10}},
          {path: papers/a/copy-v10.pdf, version: 'arXiv v10'},
          {path: papers/a/published.pdf, version: published}], implementations: [], related: []},
      b: {directory: papers/b, citation: papers/b/citation.bib,
        documents: [{path: papers/b/old.pdf, source: 'https://arxiv.org/pdf/2305.17310v1'},
                    {path: papers/b/new.pdf, source: 'https://arxiv.org/pdf/2305.17310v2'}],
        implementations: [], related: []}
    }}"#,
    )
    .unwrap();
    for key in ["a", "b"] {
        fs::create_dir_all(root.join(format!("papers/{key}"))).unwrap();
        for d in c["papers"][key]["documents"].as_sequence().unwrap() {
            fs::write(root.join(d["path"].as_str().unwrap()), support::pdf()).unwrap();
        }
        fs::write(root.join(format!("papers/{key}/citation.bib")), "citation").unwrap();
        fs::write(root.join(format!("papers/{key}/README.md")), "notes").unwrap();
    }
    fs::write(root.join("papers/a/unlisted-v1.pdf"), "unlisted").unwrap();
    fs::write(root.join("README.md"), "[old](papers/a/v9.pdf#page=3)\n").unwrap();
    fs::write(
        root.join("catalogue.yaml"),
        serde_yaml::to_string(&c).unwrap(),
    )
    .unwrap();
    for args in [
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-qm",
            "Fixture",
        ],
    ] {
        assert!(
            Command::new("git")
                .env("PEGMA", "test")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    dir
}
#[test]
fn preview_selection_numeric_versions_same_revision_copies_and_repeat() {
    let dir = fixture();
    let root = dir.path();
    let before = fs::read(root.join("catalogue.yaml")).unwrap();
    let preview = ok(run(root, &["prune-pdfs", "--dry-run"]));
    assert!(preview.contains("2 older arXiv PDFs to remove (preview)"));
    assert_eq!(fs::read(root.join("catalogue.yaml")).unwrap(), before);
    assert!(!root.join(".git/pegma.lock").exists());
    assert!(
        !run(root, &["prune-pdfs", "missing", "--dry-run"])
            .status
            .success()
    );
    ok(run(root, &["prune-pdfs", "a"]));
    ok(run(root, &["check"]));
    assert!(!root.join("papers/a/v9.pdf").exists());
    for path in [
        "papers/a/v10.pdf",
        "papers/a/copy-v10.pdf",
        "papers/a/published.pdf",
        "papers/b/old.pdf",
    ] {
        assert_eq!(fs::read(root.join(path)).unwrap(), support::pdf());
    }
    assert_eq!(
        fs::read_to_string(root.join("papers/a/unlisted-v1.pdf")).unwrap(),
        "unlisted"
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "[old](papers/a/v9.pdf#page=3)\n"
    );
    let now = fs::read(root.join("catalogue.yaml")).unwrap();
    assert!(ok(run(root, &["prune-pdfs", "a"])).contains("0 older arXiv PDFs"));
    assert_eq!(fs::read(root.join("catalogue.yaml")).unwrap(), now);
}
#[test]
fn refuses_dirty_tree_missing_newer_file_and_writer_lock() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("notes.txt"), "my edits").unwrap();
    ok(run(root, &["prune-pdfs", "--dry-run"]));
    assert!(!run(root, &["prune-pdfs"]).status.success());
    assert!(root.join("papers/a/v9.pdf").exists());
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".git/pegma.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let output = run(root, &["prune-pdfs"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Another Pegma update"));
    drop(lock);
    fs::remove_file(root.join("papers/b/new.pdf")).unwrap();
    assert!(!run(root, &["prune-pdfs", "--dry-run"]).status.success());
    assert!(root.join("papers/b/old.pdf").exists());
}
#[test]
fn all_papers_are_pruned_and_source_only_metadata_is_supported() {
    let dir = fixture();
    let root = dir.path();
    ok(run(root, &["prune-pdfs"]));
    ok(run(root, &["check"]));
    assert!(!root.join("papers/a/v9.pdf").exists());
    assert!(!root.join("papers/b/old.pdf").exists());
    assert!(root.join("papers/b/new.pdf").exists());
}
