#![allow(clippy::unwrap_used, reason = "a test fails on the panic")]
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
    fs::create_dir_all(root.join("papers/a")).unwrap();
    fs::create_dir_all(root.join("code/upstream")).unwrap();
    let c = "{repositories: {}, papers: {a: {title: 'Example: A Study', directory: papers/a, citation: papers/a/citation.bib, sources: {arxiv: 'https://arxiv.org/abs/1706.03762'}, documents: [{path: papers/a/old.pdf, version: 'arXiv v7', original_path: original.pdf}], implementations: [], related: []}}}";
    fs::write(root.join("catalogue.yaml"), c).unwrap();
    fs::write(root.join("papers/a/old.pdf"), b"unchanged PDF").unwrap();
    fs::write(root.join("papers/a/citation.bib"), b"citation").unwrap();
    fs::write(root.join("papers/a/README.md"), "[Read](old.pdf#page=2)").unwrap();
    fs::write(root.join("README.md"), "[Read](papers/a/old.pdf)").unwrap();
    fs::write(
        root.join("code/upstream/README.md"),
        "[Read](../../papers/a/old.pdf)",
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
fn cli_preview_selection_migration_picker_and_repeat() {
    let dir = fixture();
    let root = dir.path();
    let before = fs::read(root.join("catalogue.yaml")).unwrap();
    assert!(
        !run(root, &["rename-pdfs", "missing", "--dry-run"])
            .status
            .success()
    );
    let preview = ok(run(root, &["rename-pdfs", "a", "--dry-run"]));
    assert!(preview.contains("1 PDF renames, 1 identity updates (preview)"));
    assert_eq!(fs::read(root.join("catalogue.yaml")).unwrap(), before);
    assert!(!root.join(".git/pegma.lock").exists());
    ok(run(root, &["rename-pdfs", "a"]));
    ok(run(root, &["check"]));
    let c: Value = serde_yaml::from_slice(&fs::read(root.join("catalogue.yaml")).unwrap()).unwrap();
    let d = &c["papers"]["a"]["documents"][0];
    let path = d["path"].as_str().unwrap();
    assert_eq!(
        path,
        "papers/a/Example - A Study - preprint - arXiv 1706.03762v7.pdf"
    );
    assert_eq!(fs::read(root.join(path)).unwrap(), b"unchanged PDF");
    assert_eq!(d["original_path"], "original.pdf");
    assert!(!root.join("papers/a/old.pdf").exists());
    assert_eq!(
        fs::read_to_string(root.join("code/upstream/README.md")).unwrap(),
        "[Read](../../papers/a/old.pdf)"
    );
    assert_eq!(
        fs::read_to_string(root.join("papers/a/README.md")).unwrap(),
        "[Read](old.pdf#page=2)"
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "[Read](papers/a/old.pdf)"
    );
    // Picker fixtures need methods; real collection records already have it.
    let mut c = c;
    c["papers"]["a"]["methods"] = Value::Sequence(vec![]);
    fs::write(
        root.join("catalogue.yaml"),
        serde_yaml::to_string(&c).unwrap(),
    )
    .unwrap();
    let pick = ok(run(root, &["where", "a", "--pdf", "--relative"]));
    assert_eq!(
        pick.trim(),
        "papers/a/Example - A Study - preprint - arXiv 1706.03762v7.pdf"
    );
    let current = fs::read(root.join("catalogue.yaml")).unwrap();
    assert!(ok(run(root, &["rename-pdfs"])).contains("0 PDF renames, 0 identity updates"));
    assert_eq!(fs::read(root.join("catalogue.yaml")).unwrap(), current);
}
#[test]
fn cli_dirty_tree_and_lock_leave_originals_untouched() {
    let dir = fixture();
    let root = dir.path();
    fs::write(root.join("my-notes.txt"), "uncommitted").unwrap();
    ok(run(root, &["rename-pdfs", "--dry-run"]));
    assert!(!run(root, &["rename-pdfs"]).status.success());
    assert!(root.join("papers/a/old.pdf").exists());
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".git/pegma.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let output = run(root, &["rename-pdfs"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Another Pegma update"));
}
