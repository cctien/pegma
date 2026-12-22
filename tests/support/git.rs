//! Git repositories for tests that exercise Pegma's automatic commits.

use std::{path::Path, process::Command};

fn run(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .env("PEGMA", "test")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

pub fn init(root: &Path) {
    run(root, &["init", "-q"]);
    run(root, &["config", "user.name", "Pegma Test"]);
    run(root, &["config", "user.email", "test@example.invalid"]);
    run(root, &["config", "commit.gpgsign", "false"]);
}

pub fn commit_fixture(root: &Path) {
    run(root, &["add", "-A"]);
    run(root, &["commit", "-qm", "Fixture"]);
}
