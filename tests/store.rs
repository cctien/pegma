#![allow(clippy::unwrap_used, reason = "a test fails on the panic")]
#![cfg(unix)]
//! End-to-end: a store, and shelves that overlap in what they view of it.
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output},
};
mod support;

const URL: &str = "https://github.com/o/r.git";

struct Fixture {
    dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let upstream = base.join("upstream");
        fs::write(
            base.join("gitconfig"),
            format!(
                "[user]\n\tname = Pegma Test\n\temail = test@example.invalid\n[commit]\n\tgpgsign = false\n[init]\n\tdefaultBranch = main\n[protocol \"file\"]\n\tallow = always\n[url \"{}\"]\n\tinsteadOf = {URL}\n",
                upstream.display()
            ),
        )
        .unwrap();
        let f = Self { dir };
        fs::create_dir(&upstream).unwrap();
        f.git(&upstream, &["init", "-q"]);
        fs::write(upstream.join("train.py"), "print('upstream')\n").unwrap();
        f.git(&upstream, &["add", "."]);
        f.git(&upstream, &["commit", "-qm", "Upstream"]);
        f.store();
        f
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .env("PEGMA", "test")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    /// A collection with two papers and code R as a submodule, not yet the store.
    fn store(&self) {
        let root = self.path("store");
        for dir in ["papers/a", "papers/b"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for id in ["a", "b"] {
            fs::write(
                root.join(format!("papers/{id}/citation.bib")),
                format!("@misc{{{id}, title={{{id}}}, author={{Ada Lovelace}}, year={{2024}}}}\n"),
            )
            .unwrap();
        }
        fs::write(root.join("papers/a/a.pdf"), support::pdf()).unwrap();
        self.git(&root, &["init", "-q"]);
        self.git(
            &root,
            &["submodule", "add", "-q", "--name", "R", URL, "code/R"],
        );
        fs::write(
            root.join("catalogue.yaml"),
            format!(
                r#"{{repositories: {{R: {{path: code/R, url: "{URL}"}}}}, papers: {{
                a: {{title: A, methods: [], directory: papers/a, citation: papers/a/citation.bib, sources: {{arxiv: "https://arxiv.org/abs/2305.17310"}}, documents: [{{path: papers/a/a.pdf, version: published}}], implementations: [{{repository: R, role: official}}], related: [b]}},
                b: {{title: B, methods: [], directory: papers/b, citation: papers/b/citation.bib, sources: {{}}, documents: [], implementations: [], related: [a]}}}}}}
"#
            ),
        )
        .unwrap();
        self.git(&root, &["add", "."]);
        self.git(&root, &["commit", "-qm", "Papers and code"]);
    }
    /// Make the collection the store, and a committed shelf viewing all of it.
    fn shelf(&self) -> (PathBuf, PathBuf) {
        let (store, shelf) = (self.path("store"), self.path("text-study"));
        let out = self.ok(self.dir.path(), &["store", "init", store.to_str().unwrap()]);
        assert!(out.contains("as the store"), "{out}");
        self.ok(self.dir.path(), &["shelf", "create", "text-study"]);
        fs::write(shelf.join("README.md"), "Shelf README\n").unwrap();
        let ignore = shelf.join(".gitignore");
        let initial = fs::read_to_string(&ignore).unwrap();
        fs::write(ignore, format!("{initial}**/__pycache__/\n")).unwrap();
        self.ok(&shelf, &["include", "a", "b"]);
        self.git(&shelf, &["add", "-A"]);
        self.git(&shelf, &["commit", "-qm", "Shelf"]);
        (store, shelf)
    }
    fn selection(&self, root: &Path) -> serde_json::Value {
        let manifest = self.yaml(&root.join("pegma.yaml"));
        let id = manifest["shelf"].as_str().unwrap();
        self.yaml(&self.path(&format!("store/shelves/{id}.yaml")))
    }
    fn restored_shelf(&self, name: &str) -> PathBuf {
        let root = self.path(name);
        self.ok(self.dir.path(), &["shelf", "build", "text-study", name]);
        root
    }
    // Copy a local shelf's committed metadata without registering it or copying generated files.
    fn shelf_snapshot(&self, source: &Path, name: &str) -> PathBuf {
        self.git(
            self.dir.path(),
            &["clone", "-q", source.to_str().unwrap(), name],
        );
        let snapshot = self.path(name);
        self.git(&snapshot, &["remote", "remove", "origin"]);
        snapshot
    }
    fn publish_fixture(&self, root: &Path, name: &str) -> PathBuf {
        let remote = self.path(name);
        self.git(self.dir.path(), &["init", "-q", "--bare", name]);
        self.git(root, &["remote", "add", "origin", remote.to_str().unwrap()]);
        self.git(root, &["push", "-q", "-u", "origin", "HEAD"]);
        remote
    }
    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pegma"));
        command
            .env("PEGMA_BROWSER", "none")
            .env("XDG_CACHE_HOME", self.path("cache"))
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env_remove("OPENREVIEW_USERNAME")
            .env_remove("OPENREVIEW_PASSWORD")
            .env_remove("PEGMA_STORE");
        command
    }
    fn run(&self, dir: &Path, args: &[&str]) -> Output {
        self.command(dir, args).output().unwrap()
    }
    #[track_caller]
    fn ok(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.run(dir, args);
        assert!(
            output.status.success(),
            "pegma {args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    #[track_caller]
    fn err(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.run(dir, args);
        assert!(!output.status.success(), "pegma {args:?} should fail");
        String::from_utf8_lossy(&output.stderr).into_owned()
    }
    fn yaml(&self, path: &Path) -> serde_json::Value {
        serde_yaml::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }
}

#[test]
fn inferred_id_report_uses_arxiv_year_and_leaves_the_store_untouched() {
    let f = Fixture::new();
    let (store, _) = f.shelf();
    fs::write(
        store.join("papers/a/citation.bib"),
        "@misc{a, title={A}, author={Lovelace, Ada}, year={2026}}\n",
    )
    .unwrap();
    fs::write(store.join("papers/b/citation.bib"), "@misc{b, title={B}}\n").unwrap();
    let before = f.git(&store, &["status", "--porcelain"]);
    let plan = f.ok(&store, &["infer-ids"]);
    assert!(plan.contains("rename\ta\tlovelace2023_a"), "{plan}");
    assert!(plan.contains("review\tb\t\tMissing author"), "{plan}");
    assert_eq!(f.git(&store, &["status", "--porcelain"]), before);
    f.git(
        &store,
        &["add", "papers/a/citation.bib", "papers/b/citation.bib"],
    );
    f.git(&store, &["commit", "-qm", "Set author metadata"]);
    let citation = fs::read(store.join("papers/a/citation.bib")).unwrap();
    f.ok(&store, &["mv", "--keep-directory", "a"]);
    let shelf = f.path("text-study");
    f.ok(&shelf, &["refresh"]);
    assert_eq!(
        f.selection(&shelf)["papers"],
        serde_json::json!(["b", "lovelace2023_a"])
    );
    assert_eq!(
        fs::read(shelf.join("papers/a/citation.bib")).unwrap(),
        citation
    );
    assert!(!store.join("papers/lovelace2023_a").exists());
    f.ok(&shelf, &["mv", "lovelace2023_a"]);
    assert!(!store.join("papers/a").exists());
    assert_eq!(
        fs::read(shelf.join("papers/lovelace2023_a/citation.bib")).unwrap(),
        citation
    );
}

#[test]
fn title_id_migration_updates_relationships_and_shelf_selections() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let path = store.join("catalogue.yaml");
    let mut catalogue: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    catalogue["papers"]["a"]["methods"] = serde_yaml::from_str("[Unrelated, Alias]").unwrap();
    fs::write(&path, serde_yaml::to_string(&catalogue).unwrap()).unwrap();
    f.git(&store, &["commit", "-qam", "Record method names"]);
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    let preview = f.ok(&shelf, &["migrate-paper-ids", "--dry-run"]);
    assert!(
        preview.contains("Paper ID: a -> lovelace2023_a"),
        "{preview}"
    );
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert_eq!(f.selection(&shelf)["papers"], serde_json::json!(["a", "b"]));

    f.ok(&shelf, &["migrate-paper-ids"]);
    let migrated = f.yaml(&path);
    let alpha = &migrated["papers"]["lovelace2023_a"];
    assert_eq!(alpha["methods"], serde_json::json!(["Unrelated", "Alias"]));
    assert_eq!(alpha["related"], serde_json::json!(["lovelace2024_b"]));
    assert_eq!(
        f.selection(&shelf)["papers"],
        serde_json::json!(["lovelace2023_a", "lovelace2024_b"])
    );
    assert!(shelf.join("papers/lovelace2023_a/a.pdf").is_file());
    assert!(
        f.ok(&shelf, &["show", "Unrelated"])
            .contains("\nlovelace2023_a\n")
    );
    assert!(
        f.ok(&store, &["migrate-paper-ids"])
            .contains("already match")
    );
}

#[test]
fn paper_directory_migration_aligns_existing_ids_without_rewriting_user_files() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    f.ok(&store, &["mv", "a", "--keep-directory"]);
    f.ok(&store, &["mv", "b", "--keep-directory"]);
    fs::write(store.join("papers/a/README.md"), "[B](../b/citation.bib)\n").unwrap();
    f.git(&store, &["add", "papers/a/README.md"]);
    f.git(&store, &["commit", "-qm", "Link A to B"]);
    let head = f.git(&store, &["rev-parse", "HEAD"]);

    let occupied = store.join("papers/lovelace2024_b");
    fs::create_dir(&occupied).unwrap();
    let error = f.err(&store, &["migrate-paper-directories"]);
    assert!(
        error.contains("destination papers/lovelace2024_b is occupied"),
        "{error}"
    );
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert!(store.join("papers/a/README.md").is_file());
    fs::remove_dir(occupied).unwrap();

    let preview = f.ok(&store, &["migrate-paper-directories", "--dry-run"]);
    assert!(preview.contains("2 paper directories"), "{preview}");
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    f.ok(&shelf, &["migrate-paper-directories"]);
    assert_eq!(
        fs::read_to_string(store.join("papers/lovelace2023_a/README.md")).unwrap(),
        "[B](../b/citation.bib)\n"
    );
    assert!(shelf.join("papers/lovelace2024_b/citation.bib").is_file());
    assert!(!shelf.join("papers/b").exists());
    assert!(
        f.ok(&store, &["migrate-paper-directories"])
            .contains("already match")
    );
}

#[test]
fn paper_id_overrides_and_colliding_renames_leave_store_and_shelf_unchanged() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    fs::write(
        store.join("papers/b/citation.bib"),
        "@misc{b, title={B}, author={Ada Lovelace}, year={2023}}\n",
    )
    .unwrap();
    let path = store.join("catalogue.yaml");
    let mut catalogue: serde_yaml::Value =
        serde_yaml::from_slice(&fs::read(&path).unwrap()).unwrap();
    catalogue["papers"]["b"]["title"] = "A".into();
    fs::write(path, serde_yaml::to_string(&catalogue).unwrap()).unwrap();
    f.git(&store, &["commit", "-qam", "Align publication years"]);
    f.ok(&shelf, &["mv", "b", "--keep-directory"]);

    let head = f.git(&store, &["rev-parse", "HEAD"]);
    let selection = f.selection(&shelf);
    assert!(
        f.err(&shelf, &["mv", "a", "arbitrary"])
            .contains("unexpected argument")
    );
    assert!(
        f.err(
            &shelf,
            &[
                "add",
                "https://arxiv.org/abs/2305.17310",
                "--id",
                "arbitrary"
            ]
        )
        .contains("--id")
    );
    let error = f.err(&shelf, &["mv", "a"]);
    assert!(
        error.contains("Inferred paper ID lovelace2023_a is already used"),
        "{error}"
    );
    assert!(
        error.contains("Compare the titles, authors, and dates"),
        "{error}"
    );
    assert!(store.join("papers/a/a.pdf").is_file());
    assert_eq!(f.selection(&shelf), selection);
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    for root in [&store, &shelf] {
        assert!(f.git(root, &["status", "--porcelain"]).is_empty());
    }
}

#[test]
fn adding_method_names_updates_the_local_shelf_and_deduplicates_retries() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    f.ok(
        &shelf,
        &["method", "add", "a", " FERMAT ", "fermat", "Proof Search"],
    );
    for root in [&store, &shelf] {
        let catalogue = f.yaml(&root.join("catalogue.yaml"));
        assert_eq!(
            catalogue["papers"]["a"]["methods"],
            serde_json::json!(["FERMAT", "Proof Search"])
        );
        assert_eq!(catalogue["papers"]["a"]["directory"], "papers/a");
    }
    assert!(
        f.ok(&shelf, &["paths", "fermat", "--relative"])
            .starts_with("papers/a\n")
    );

    let heads = [&store, &shelf].map(|root| f.git(root, &["rev-parse", "HEAD"]));
    for (root, args) in [
        (&shelf, &["show", "fermat", "--full"][..]),
        (&store, &["show", "fermat", "--full", "--in-store"]),
    ] {
        let full = f.ok(&shelf, args);
        assert!(
            full.contains(&format!("Directory: {}", root.join("papers/a").display())),
            "{full}"
        );
    }
    let duplicate = f.ok(&shelf, &["method", "add", "a", "fErMaT", "proof search"]);
    assert!(duplicate.contains("already recorded"), "{duplicate}");
    let error = f.err(&shelf, &["method", "add", "a", "New", "  "]);
    assert!(error.contains("Method names must not be empty"), "{error}");
    for (root, head) in [&store, &shelf].into_iter().zip(heads) {
        assert_eq!(f.git(root, &["rev-parse", "HEAD"]), head);
        assert!(f.git(root, &["status", "--porcelain"]).is_empty());
    }
}

#[test]
fn code_id_migration_updates_links_and_shelves_without_moving_gitlinks() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    f.ok(&shelf, &["include", "--code", "R"]);
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    let pin = f.git(&store, &["ls-files", "-s", "code/R"]);
    let selection = f.selection(&shelf);
    let preview = f.ok(&shelf, &["migrate-code-ids", "--dry-run"]);
    assert!(preview.contains("R -> o_r"), "{preview}");
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert_eq!(f.selection(&shelf), selection);
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());

    f.ok(&shelf, &["migrate-code-ids"]);
    let catalogue = f.yaml(&store.join("catalogue.yaml"));
    assert_eq!(catalogue["repositories"]["o_r"]["path"], "code/R");
    assert_eq!(
        catalogue["papers"]["a"]["implementations"][0]["repository"],
        "o_r"
    );
    assert_eq!(
        f.selection(&shelf)["repositories"],
        serde_json::json!(["o_r"])
    );
    assert!(shelf.join("code/R/train.py").is_file());
    assert_eq!(f.git(&store, &["ls-files", "-s", "code/R"]), pin);
    assert_eq!(f.git(&store, &["diff", "HEAD^", "--", ".gitmodules"]), "");
    assert!(
        f.ok(&store, &["migrate-code-ids"])
            .contains("already follow")
    );
    assert!(
        f.ok(&shelf, &["add", "https://github.com/O/R"])
            .contains("o_r is already registered")
    );
    let error = f.err(&store, &["add", "https://github.com/o/r", "--id", "other"]);
    assert!(error.contains("unexpected argument '--id'"), "{error}");
}

#[test]
fn batch_refresh_previews_and_continues_past_a_dirty_shelf() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let other = f.restored_shelf("second");
    let bibliography = other.join("references.bib");
    fs::remove_file(&bibliography).unwrap();
    fs::write(other.join(".gitignore"), "/papers/\n/code/\n").unwrap();
    f.git(&other, &["add", ".gitignore"]);
    f.git(
        &other,
        &[
            "commit",
            "-qm",
            "Use a shelf without a bibliography ignore rule",
        ],
    );
    fs::write(shelf.join("draft.md"), "Uncommitted project work\n").unwrap();
    let registry = store.join(".git/pegma/shelves");
    let before = fs::read(&registry).unwrap();

    let args = ["refresh", "--all-shelves", "--dry-run"];
    let preview = f.run(f.dir.path(), &args);
    assert!(!preview.status.success());
    let out = String::from_utf8(preview.stdout).unwrap();
    assert!(out.contains(other.to_str().unwrap()), "{out}");
    assert!(out.contains("Generate: references.bib (preview)"), "{out}");
    assert!(
        out.contains("Add /references.bib to .gitignore (preview)"),
        "{out}"
    );
    let error = String::from_utf8(preview.stderr).unwrap();
    assert!(error.contains(shelf.to_str().unwrap()), "{error}");
    assert!(error.contains("Commit or stash changes"), "{error}");
    assert_eq!(fs::read(&registry).unwrap(), before);
    assert!(!bibliography.exists());
    assert_eq!(
        fs::read_to_string(other.join(".gitignore")).unwrap(),
        "/papers/\n/code/\n"
    );

    let error = f.err(f.dir.path(), &["refresh", "--all-shelves"]);
    assert!(error.contains(shelf.to_str().unwrap()), "{error}");
    assert!(bibliography.is_file());
    assert_eq!(
        fs::read_to_string(shelf.join("draft.md")).unwrap(),
        "Uncommitted project work\n"
    );
    let conflict = f.err(&store, &["refresh", "--in-store", "--all-shelves"]);
    assert!(conflict.contains("conflicts with --in-store"), "{conflict}");
    f.ok(f.dir.path(), &["store", "init", "alternate"]);
    let empty = f.ok(
        &shelf,
        &["--store", "../alternate", "refresh", "--all-shelves"],
    );
    assert!(empty.contains("No local shelves registered"), "{empty}");
}

#[test]
fn refresh_preview_leaves_store_submodules_uninitialised() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    f.git(&store, &["submodule", "deinit", "-q", "-f", "--", "code/R"]);
    assert!(!store.join("code/R/.git").exists());
    let out = f.ok(&shelf, &["refresh", "--dry-run"]);
    assert!(out.contains("Check out code/R"), "{out}");
    assert!(!store.join("code/R/.git").exists());
    f.ok(&shelf, &["refresh"]);
    assert!(store.join("code/R/.git").is_file());
}

#[test]
fn pull_downloads_lfs_objects_in_a_clone_that_skipped_smudging() {
    if !Command::new("git")
        .args(["lfs", "version"])
        .output()
        .unwrap()
        .status
        .success()
    {
        return;
    }
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let document = "papers/a/a.pdf";
    f.git(&store, &["lfs", "install", "--local", "--skip-repo"]);
    f.git(&store, &["lfs", "track", "--filename", document]);
    f.git(&store, &["add", "--renormalize", document]);
    f.git(&store, &["add", ".gitattributes"]);
    f.git(&store, &["commit", "-qm", "Store a PDF in Git LFS"]);
    let remote = f.publish_fixture(&store, "lfs-store.git");
    f.git(&store, &["lfs", "push", "origin", "main"]);
    let cloned_store = f.path("cloned-store");
    let clone = Command::new("git")
        .args(["clone", "-q", remote.to_str().unwrap(), "cloned-store"])
        .env("GIT_CONFIG_GLOBAL", f.path("gitconfig"))
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .current_dir(f.dir.path())
        .output()
        .unwrap();
    assert!(
        clone.status.success(),
        "{}",
        String::from_utf8_lossy(&clone.stderr)
    );
    f.git(&cloned_store, &["lfs", "install", "--local", "--skip-repo"]);
    let pointer = fs::read(cloned_store.join(document)).unwrap();
    assert!(pointer.starts_with(b"version https://git-lfs.github.com/spec/v1\n"));
    let fresh = f.shelf_snapshot(&shelf, "fresh");

    let error = f.err(&fresh, &["--store", "../cloned-store", "refresh"]);
    assert!(error.contains("Git LFS pointer in the store"), "{error}");
    let preview = f.ok(&fresh, &["--store", "../cloned-store", "pull", "--dry-run"]);
    assert!(preview.contains("missing Git LFS files"), "{preview}");
    assert_eq!(fs::read(cloned_store.join(document)).unwrap(), pointer);
    assert!(!fresh.join(document).exists());
    let output = f.ok(&fresh, &["--store", "../cloned-store", "pull"]);
    assert!(
        output.contains("Download missing Git LFS files"),
        "{output}"
    );
    assert_eq!(
        fs::read(cloned_store.join(document)).unwrap(),
        support::pdf()
    );
    assert_eq!(fs::read(fresh.join(document)).unwrap(), support::pdf());
    assert!(f.git(&cloned_store, &["status", "--porcelain"]).is_empty());
}

#[test]
fn pull_bootstraps_a_store_then_updates_only_existing_shelves() {
    let f = Fixture::new();
    let (store, _) = f.shelf();
    f.restored_shelf("workstation-checkout");
    f.ok(&store, &["include", "--new-shelf", "another-project", "b"]);
    let remote = f.publish_fixture(&store, "store.git");
    let laptop = f.path("laptop");
    let args = [
        "--store",
        "laptop/bookstore",
        "pull",
        "--all-shelves",
        "--clone-from",
        "store.git",
    ];
    let mut preview_args = args.to_vec();
    preview_args.push("--dry-run");
    let preview = f.ok(f.dir.path(), &preview_args);
    assert!(preview.contains("Clone the store"), "{preview}");
    assert!(!laptop.exists());

    let occupied = f.path("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("notes.txt"), "Keep this").unwrap();
    let refused = f.err(
        f.dir.path(),
        &[
            "--store",
            "occupied",
            "pull",
            "--all-shelves",
            "--clone-from",
            "store.git",
        ],
    );
    assert!(refused.contains("must be empty"), "{refused}");
    assert_eq!(
        fs::read_to_string(occupied.join("notes.txt")).unwrap(),
        "Keep this"
    );

    let error = f.err(
        f.dir.path(),
        &[
            "--store",
            "invalid-store",
            "pull",
            "--all-shelves",
            "--clone-from",
            "upstream",
        ],
    );
    assert!(error.contains("no catalogue.yaml"), "{error}");
    assert!(!f.path("invalid-store").exists());

    f.ok(f.dir.path(), &args);
    let clone = laptop.join("bookstore");
    assert!(clone.join("shelves/another-project.yaml").is_file());
    assert_eq!(fs::read_dir(&laptop).unwrap().count(), 1);
    assert!(!clone.join(".git/pegma/shelves").exists());
    f.ok(
        &laptop,
        &[
            "--store",
            "bookstore",
            "shelf",
            "build",
            "text-study",
            "my-shelf",
        ],
    );

    f.ok(&store, &["unrelate", "a", "b"]);
    f.git(&store, &["push", "-q"]);
    f.ok(f.dir.path(), &args);
    assert_eq!(
        f.git(&clone, &["rev-parse", "HEAD"]),
        f.git(&remote, &["rev-parse", "HEAD"])
    );
    let view = f.yaml(&laptop.join("my-shelf/catalogue.yaml"));
    assert_eq!(view["papers"]["a"]["related"], serde_json::json!([]));
    assert_eq!(fs::read_dir(&laptop).unwrap().count(), 2);
}

#[test]
fn pull_fast_forwards_only_the_store_and_refreshes_selected_local_shelves() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let other = f.restored_shelf("second");
    let store_remote = f.publish_fixture(&store, "store.git");
    let head = |root: &Path| f.git(root, &["rev-parse", "HEAD"]);
    f.git(
        f.dir.path(),
        &[
            "clone",
            "-q",
            store_remote.to_str().unwrap(),
            "store-writer",
        ],
    );
    let store_writer = f.path("store-writer");
    f.ok(&store_writer, &["unrelate", "a", "b"]);
    f.git(&store_writer, &["push", "-q"]);

    let base = head(&store);
    let local_shelf = head(&shelf);
    let local_other = head(&other);
    let preview = f.ok(&shelf, &["pull", "--dry-run"]);
    assert!(preview.contains("Fast-forward"), "{preview}");
    assert!(
        preview.contains("from the updated store (preview)"),
        "{preview}"
    );
    assert_eq!(head(&store), base);
    assert_eq!(f.git(&store, &["rev-parse", "@{upstream}"]), base);
    assert_eq!(head(&shelf), local_shelf);

    let pull = f
        .command(&shelf, &["pull", "--in-store"])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert!(pull.status.success(), "{pull:?}");
    let stdout = String::from_utf8(pull.stdout).unwrap();
    let stderr = String::from_utf8(pull.stderr).unwrap();
    assert!(stdout.contains("Pulling "), "{stdout}");
    assert!(stdout.contains("Fast-forward"), "{stdout}");
    assert!(stdout.contains("Updating pinned code"), "{stdout}");
    assert!(stderr.contains("From "), "{stderr}");
    assert_eq!(head(&store), head(&store_remote));
    assert_eq!(head(&shelf), local_shelf);

    fs::write(other.join("draft.md"), "Local draft\n").unwrap();
    let error = f.err(f.dir.path(), &["pull", "--all-shelves"]);
    assert!(error.contains(other.to_str().unwrap()), "{error}");
    assert!(error.contains("Commit or stash changes"), "{error}");
    assert_eq!(head(&other), local_other);
    assert_ne!(head(&shelf), local_shelf);
    assert_eq!(
        f.yaml(&shelf.join("catalogue.yaml"))["papers"]["a"]["related"],
        serde_json::json!([])
    );
    assert!(f.git(&shelf, &["remote"]).is_empty());
    assert!(f.git(&other, &["remote"]).is_empty());

    let empty = f.path("empty");
    fs::create_dir(&empty).unwrap();
    f.ok(&empty, &["shelf", "create", "empty", "."]);
    f.git(&store, &["submodule", "deinit", "-q", "-f", "--", "code/R"]);
    f.ok(&empty, &["pull"]);
    assert!(!store.join("code/R/.git").exists());

    let fresh = f.restored_shelf("fresh");
    assert!(fresh.join("papers/a/a.pdf").is_file());
    assert!(fresh.join("code/R/train.py").is_file());
    assert!(f.git(&fresh, &["remote"]).is_empty());

    f.ok(&store, &["relate", "a", "b"]);
    fs::write(store_writer.join("incoming.md"), "# Incoming\n").unwrap();
    f.git(&store_writer, &["add", "incoming.md"]);
    f.ok(&store_writer, &["commit", "-m", "Document incoming work"]);
    f.git(&store_writer, &["push", "-q"]);
    let diverged = head(&store);
    assert!(f.err(&shelf, &["pull"]).contains("Cannot fast-forward"));
    assert_eq!(head(&store), diverged);
    assert!(!store.join("incoming.md").exists());
}

#[test]
fn shelf_commands_reject_a_checkout_with_a_git_remote() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let store_remote = f.publish_fixture(&store, "store.git");
    let configured = f.publish_fixture(&shelf, "shelf.git");
    let head = |root: &Path| f.git(root, &["rev-parse", "HEAD"]);
    let store_head = head(&store_remote);
    let shelf_head = head(&configured);
    for command in ["status", "refresh", "pull", "push"] {
        let error = f.err(&shelf, &[command]);
        assert!(error.contains("has a Git remote"), "{error}");
        assert!(error.contains("shelf build"), "{error}");
    }
    assert_eq!(head(&store), store_head);
    assert_eq!(head(&store_remote), store_head);
    assert_eq!(head(&shelf), shelf_head);
    assert_eq!(head(&configured), shelf_head);
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());

    let new = f.path("new");
    f.git(f.dir.path(), &["init", "-q", "new"]);
    f.git(
        &new,
        &["remote", "add", "origin", configured.to_str().unwrap()],
    );
    assert!(
        f.err(&new, &["shelf", "build", "text-study", "."])
            .contains("must be an empty directory")
    );
    assert!(!new.join("pegma.yaml").exists());
}

#[test]
fn shelf_paths_select_the_first_checkout_and_run_from_it() {
    let f = Fixture::new();
    let (store, first) = f.shelf();
    let project = f.path("project with spaces");
    fs::create_dir(&project).unwrap();
    let second = f.restored_shelf("project with spaces-bibliotheque");
    let config = f.path("config/pegma/config.toml");
    let base = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{base}\nshelf_paths = ['./bibliotheque', '../${{PWD##*/}}-bibliotheque']\n"),
    )
    .unwrap();
    let pdf = |root: &Path| format!("{}\n", root.join("papers/a/a.pdf").display());
    let args = ["paths", "a", "--pdf"];
    assert_eq!(f.ok(&project, &args), pdf(&second));
    assert_eq!(
        f.ok(
            f.dir.path(),
            &["-C", "project with spaces", "paths", "a", "--pdf"]
        ),
        pdf(&second)
    );

    let child = project.join("bibliotheque");
    fs::create_dir(&child).unwrap();
    assert_eq!(f.ok(&project, &args), pdf(&second));
    fs::write(child.join("pegma.yaml"), "shelf: text-study\n").unwrap();
    assert!(
        f.err(&project, &args)
            .contains("has pegma.yaml but no catalogue.yaml")
    );
    fs::remove_file(child.join("pegma.yaml")).unwrap();
    fs::remove_dir(&child).unwrap();
    std::os::unix::fs::symlink(&first, &child).unwrap();
    assert_eq!(f.ok(&project, &args), pdf(&first));
    assert_eq!(f.ok(&second, &args), pdf(&second));
    std::os::unix::fs::symlink(&store, project.join("source-store")).unwrap();
    assert!(
        f.ok(&project, &["--store", "source-store", "list"])
            .contains("a  ")
    );
    assert!(
        f.ok(
            f.dir.path(),
            &[
                "-C",
                "project with spaces",
                "--store",
                "source-store",
                "list"
            ],
        )
        .contains("a  ")
    );
    assert!(
        f.ok(&project, &["shelf", "create", "planned", "--dry-run"])
            .contains(&format!(
                "in {} (preview)",
                project.join("planned").display()
            ))
    );
    assert!(!project.join("planned").exists());
}

#[test]
fn shelf_paths_report_missing_candidates_and_invalid_templates() {
    let f = Fixture::new();
    let (store, _) = f.shelf();
    let project = f.path("project");
    fs::create_dir(&project).unwrap();
    let config = f.path("config/pegma/config.toml");
    let base = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{base}\nshelf_paths = ['./bibliotheque', '../${{PWD##*/}}-bibliotheque']\n"),
    )
    .unwrap();
    let error = f.err(&project, &["list"]);
    let child = error.find("/bibliotheque").unwrap();
    let sibling = error.find("/project-bibliotheque").unwrap();
    assert!(child < sibling, "{error}");
    assert!(f.err(&project, &[]).contains("No shelf found"));
    assert!(f.ok(&project, &["list", "--in-store"]).contains("a  "));
    assert!(f.ok(&store, &["list"]).contains("a  "));
    fs::write(&config, format!("{base}\nshelf_paths = ['$(touch ran)']\n")).unwrap();
    let error = f.err(&project, &["list"]);
    assert!(error.contains("pegma/config.toml"), "{error}");
    assert!(error.contains("unsupported path expansion"), "{error}");
    assert!(!project.join("ran").exists());
}

#[test]
fn store_commands_fall_back_to_the_configured_store_outside_shelves() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    f.publish_fixture(&store, "store.git");
    let project = f.path("project");
    fs::create_dir(&project).unwrap();
    let config = f.path("config/pegma/config.toml");
    let base = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        format!("{base}\nshelf_paths = ['./bibliotheque']\n"),
    )
    .unwrap();
    let shelves = f.ok(&project, &["shelves"]);
    assert!(shelves.contains("text-study"), "{shelves}");
    let push = f.ok(&project, &["push", "--dry-run"]);
    assert!(
        push.contains(&format!("Ready to push {}", store.display())),
        "{push}"
    );
    let pull = f.ok(&project, &["pull", "--dry-run"]);
    assert!(
        pull.contains("Fast-forward") && pull.contains("all pinned code"),
        "{pull}"
    );
    assert!(!pull.contains("Refresh"), "{pull}");
    assert!(
        f.err(&project, &["refresh", "--dry-run"])
            .contains("No shelf found")
    );

    std::os::unix::fs::symlink(&shelf, project.join("bibliotheque")).unwrap();
    let pull = f.ok(&project, &["pull", "--dry-run"]);
    assert!(
        pull.contains(&format!("Refresh {}", shelf.display())),
        "{pull}"
    );
}

#[test]
fn store_selection_respects_context_overrides_and_config_errors() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let other = f.path("other");
    let config = f.path("config/pegma/config.toml");
    f.ok(&store, &["-C", "..", "store", "init", "other"]);
    let location = |root: &Path| format!("{}\n", root.canonicalize().unwrap().display());

    assert_eq!(f.ok(&store, &["store", "path"]), location(&store));
    assert_eq!(f.ok(&shelf, &["store", "path"]), location(&store));
    assert_eq!(f.ok(f.dir.path(), &["store", "path"]), location(&other));
    assert!(f.ok(&store, &["--in-store", "list"]).contains("a  "));
    assert_eq!(
        f.ok(&store, &["--store", "../other", "store", "path"]),
        location(&other)
    );
    assert!(
        !f.ok(&store, &["--store", "../other", "list"])
            .contains("a  ")
    );
    assert!(
        f.err(&store, &["--store", "../text-study", "store", "path"])
            .contains("found shelf manifest pegma.yaml")
    );

    let explicit = Command::new(env!("CARGO_BIN_EXE_pegma"))
        .args(["--store", "../other", "store", "path"])
        .current_dir(&store)
        .env("PEGMA_STORE", &store)
        .env("XDG_CONFIG_HOME", f.path("config"))
        .output()
        .unwrap();
    assert!(explicit.status.success());
    assert_eq!(
        String::from_utf8(explicit.stdout).unwrap(),
        location(&other)
    );

    let head = f.git(&store, &["rev-parse", "HEAD"]);
    fs::write(&config, "store = [\n").unwrap();
    assert!(f.err(f.dir.path(), &["store", "path"]).contains("Invalid"));
    assert!(
        f.err(f.dir.path(), &["store", "path"])
            .contains("pegma/config.toml")
    );
    assert_eq!(f.ok(&store, &["store", "path"]), location(&store));
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    assert_eq!(fs::read_to_string(config).unwrap(), "store = [\n");

    fs::remove_file(shelf.join("pegma.yaml")).unwrap();
    std::os::unix::fs::symlink("missing.yaml", shelf.join("pegma.yaml")).unwrap();
    assert!(f.err(&shelf, &["store", "path"]).contains("Cannot read"));
    assert!(
        f.err(&store, &["--store", "../text-study", "store", "path"])
            .contains("found shelf manifest pegma.yaml")
    );
    fs::write(store.join("README.md"), "Pending change\n").unwrap();
    let hook = Command::new(env!("CARGO_BIN_EXE_pegma"))
        .args(["push", "--hook"])
        .current_dir(&store)
        .env("PEGMA_STORE", &other)
        .env("XDG_CONFIG_HOME", f.path("config"))
        .output()
        .unwrap();
    assert!(!hook.status.success());
    assert!(String::from_utf8_lossy(&hook.stderr).contains("has uncommitted changes"));
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
}

/// Write to a shelf's copy, which must be read-only, as a deliberate edit would.
#[track_caller]
fn force_write(path: &Path, body: &str) {
    assert!(fs::write(path, body).is_err(), "{path:?} is writable");
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    fs::set_permissions(path, permissions).unwrap();
    fs::write(path, body).unwrap();
}

#[test]
fn share_edit_rename_and_exclude_across_shelves() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    assert!(f.path("config/pegma/config.toml").is_file());
    let pin = f
        .git(&f.path("upstream"), &["rev-parse", "HEAD"])
        .trim()
        .to_owned();

    // The shelf views the store's papers and a copy of its code.
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    assert!(f.git(&store, &["ls-files", "-s", "code/R"]).contains(&pin));
    assert!(store.join("papers/a/a.pdf").is_file());
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
    assert!(f.git(&shelf, &["ls-files", "code", "papers"]).is_empty());
    assert!(!shelf.join(".gitmodules").exists());
    assert!(!shelf.join("code/R/.git").exists());
    assert!(shelf.join("code/R/train.py").is_file());
    assert!(shelf.join("papers/a/citation.bib").is_file());
    assert_eq!(
        f.yaml(&shelf.join("pegma.yaml")),
        serde_json::json!({"store": "../store", "shelf": "text-study"})
    );
    let ignore = fs::read_to_string(shelf.join(".ignore")).unwrap();
    assert!(
        ignore.contains("!/papers/") && ignore.contains("!/code/"),
        "{ignore}"
    );
    assert!(
        fs::read_to_string(shelf.join("catalogue.yaml"))
            .unwrap()
            .starts_with("# Generated from the Pegma store.")
    );
    assert!(f.ok(&shelf, &["list"]).contains("a  "));
    // -C runs as if started there: the shelf is found above a subdirectory.
    let from_parent = f.ok(f.dir.path(), &["-C", "text-study/papers/a", "list"]);
    assert!(from_parent.contains("a  "), "{from_parent}");
    let found = f.ok(&shelf, &["grep", "upstream", "a", "--code"]);
    assert!(found.contains("code/R/train.py:1:"), "{found}");
    assert!(
        f.ok(&shelf, &["check"])
            .contains("Catalogue valid: 2 papers")
    );

    // A second shelf shares the paper and a copy of its code.
    let other = f.path("other");
    fs::create_dir(&other).unwrap();
    f.ok(&other, &["shelf", "create", "other", "."]);
    assert!(f.ok(&other, &["list"]).is_empty());
    let out = f.ok(&other, &["include", "a"]);
    // Pegma commits what it writes in a shelf, as in the store.
    assert_eq!(
        f.git(&other, &["log", "--format=%s"]),
        "pegma include a\npegma shelf create other .\n"
    );
    assert!(f.git(&other, &["status", "--porcelain"]).is_empty());
    assert!(out.contains("Include a: A"), "{out}");
    assert_eq!(
        fs::read(other.join("papers/a/a.pdf")).unwrap(),
        support::pdf()
    );
    assert_eq!(
        fs::read_to_string(other.join("code/R/train.py")).unwrap(),
        "print('upstream')\n"
    );
    let catalogue = f.yaml(&other.join("catalogue.yaml"));
    assert_eq!(catalogue["papers"]["a"]["related"], serde_json::json!([]));
    assert!(catalogue["repositories"]["R"].is_object());
    assert!(f.git(&other, &["ls-files", "code"]).is_empty());
    assert!(!other.join("code/R/.git").exists());
    let where_a = f.ok(&other, &["shelves", "a"]);
    assert!(
        where_a.contains("text-study") && where_a.contains("other"),
        "{where_a}"
    );
    // The shelf the command runs in is marked.
    for line in where_a.lines() {
        assert_eq!(line.starts_with("* "), line.contains("other"), "{where_a}");
    }
    assert!(
        f.ok(&other, &["refresh", "--dry-run"])
            .ends_with("is up to date with the store\n")
    );
    assert!(f.ok(&other, &["shelves", "b"]).contains("text-study"));
    assert!(f.ok(&other, &["shelves", "a"]).contains("text-study"));
    assert!(!f.ok(&other, &["shelves", "b"]).contains("other"));

    // Copies are read-only; one edited anyway is replaced, and the store is untouched.
    let citation = fs::read_to_string(store.join("papers/a/citation.bib")).unwrap();
    force_write(&other.join("papers/a/citation.bib"), "edited elsewhere");
    let out = f.ok(&other, &["refresh"]);
    assert!(
        out.contains("Warning: papers/a/citation.bib was edited in the shelf"),
        "{out}"
    );
    assert_eq!(
        fs::read_to_string(other.join("papers/a/citation.bib")).unwrap(),
        citation
    );
    assert_eq!(
        fs::read_to_string(store.join("papers/a/citation.bib")).unwrap(),
        citation
    );
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    // Pegma commits what it changes in the store, named after the command.
    let last = |f: &Fixture| f.git(&store, &["log", "-1", "--format=%s"]);

    // Metadata commands in a shelf change the store, then refresh the view.
    f.ok(&other, &["include", "b"]);
    f.ok(&other, &["unrelate", "a", "b"]);
    assert_eq!(
        f.yaml(&store.join("catalogue.yaml"))["papers"]["a"]["related"],
        serde_json::json!([])
    );
    assert_eq!(last(&f).trim(), "pegma unrelate a b");
    fs::create_dir(other.join("notes")).unwrap();
    fs::write(other.join("notes/b.md"), "# b\n\nOn b.\n").unwrap();
    f.ok(&other, &["mv", "b"]);
    assert_eq!(
        fs::read_to_string(other.join("notes/b.md")).unwrap(),
        "# b\n\nOn b.\n"
    );
    assert!(!other.join("notes/bee.md").exists());
    // Shelf commits only include the files that Pegma owns.
    assert_eq!(
        f.git(&other, &["log", "-1", "--format=%s"]).trim(),
        "pegma mv b"
    );
    assert_eq!(
        f.git(&other, &["status", "--porcelain", "--untracked-files=all"]),
        "?? notes/b.md\n"
    );
    // Membership changes belong to the store.
    assert_eq!(f.git(&shelf, &["log", "-1", "--format=%s"]).trim(), "Shelf");
    for root in [&shelf, &other] {
        let manifest = f.selection(root);
        assert_eq!(
            manifest["papers"],
            serde_json::json!(["a", "lovelace2024_b"]),
            "{root:?}"
        );
    }
    assert!(other.join("papers/lovelace2024_b/citation.bib").is_file());
    assert!(!other.join("papers/b").exists());
    assert_eq!(last(&f).trim(), "pegma mv b");
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    // Other uncommitted changes in the store are never swept into a commit.
    fs::write(store.join("scratch.txt"), "mine").unwrap();
    let out = f.ok(&other, &["relate", "a", "lovelace2024_b"]);
    assert!(out.contains("left uncommitted"), "{out}");
    assert_eq!(last(&f).trim(), "pegma mv b");
    assert!(
        f.ok(&other, &["status", "--offline"])
            .contains("uncommitted change(s)")
    );
    fs::remove_file(store.join("scratch.txt")).unwrap();
    f.git(&store, &["commit", "-qam", "Relate"]);
    f.ok(&shelf, &["refresh"]);
    assert!(shelf.join("papers/lovelace2024_b/citation.bib").is_file());

    // A generated catalogue is not edited by hand.
    fs::write(other.join("catalogue.yaml"), "{}").unwrap();
    assert!(f.err(&other, &["refresh"]).contains("edited here"));
    f.ok(&other, &["refresh", "--force"]);

    // Excluding a paper removes its copies and its code copy, not the store's.
    f.git(&other, &["add", "-A"]);
    f.git(&other, &["commit", "-qm", "Shelf"]);
    let out = f.ok(&other, &["exclude", "a"]);
    assert!(
        out.contains("Code code/R: 0 files copied, 1 removed"),
        "{out}"
    );
    assert!(!other.join("papers/a").exists());
    assert!(!other.join("code/R").exists());
    assert!(store.join("papers/a/a.pdf").is_file());
    assert!(
        f.err(&other, &["exclude", "--code", "R"])
            .contains("not on this shelf")
    );
    assert!(f.err(&other, &["include", "zz"]).contains("no paper zz"));

    // A fresh clone regenerates the bibliography as well as copying papers and code.
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
    let clone = f.shelf_snapshot(&shelf, "clone");
    assert!(!clone.join("papers").exists());
    assert!(
        f.err(&clone, &["status", "--offline"])
            .contains("Run `pegma refresh`")
    );
    let bibliography = clone.join("references.bib");
    assert!(!bibliography.exists());
    assert!(
        f.ok(&clone, &["refresh", "--dry-run"])
            .contains("Generate: references.bib (preview)")
    );
    assert!(!bibliography.exists());
    f.ok(&clone, &["refresh"]);
    assert!(clone.join("papers/a/a.pdf").is_file());
    assert!(clone.join("code/R/train.py").is_file());
    let contents = fs::read_to_string(&bibliography).unwrap();
    assert_eq!(contents.split_once('\n').unwrap().1, f.ok(&clone, &["bib"]));
    let stamp = fs::metadata(&bibliography).unwrap();
    f.ok(&clone, &["refresh"]);
    assert_eq!(fs::metadata(&bibliography).unwrap().ino(), stamp.ino());
    assert!(f.git(&clone, &["status", "--porcelain"]).is_empty());
}

#[test]
fn code_updates_imports_and_global_scope_from_a_shelf() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let other = f.path("other");
    fs::create_dir(&other).unwrap();
    f.ok(&other, &["shelf", "create", "other", "."]);
    f.ok(&other, &["include", "b"]);
    assert!(f.ok(&other, &["--in-store", "list"]).contains("a  "));
    assert!(!f.ok(&other, &["list"]).contains("a  "));
    assert!(f.ok(&other, &["store", "path"]).contains("store"));

    // Adding code the store already has includes it without another import.
    let preview = f.ok(&other, &["add", "https://github.com/O/R", "--dry-run"]);
    assert!(preview.contains("already registered"), "{preview}");
    let out = f.ok(&other, &["add", "https://github.com/O/R"]);
    assert!(out.contains("Included code R on this shelf"), "{out}");
    assert!(other.join("code/R/train.py").is_file());
    assert_eq!(
        f.selection(&other)["repositories"],
        serde_json::json!(["R"])
    );

    // `pegma code` updates the store, once, and refreshes the shelf it runs from.
    let upstream = f.path("upstream");
    fs::write(upstream.join("new.py"), "").unwrap();
    f.git(&upstream, &["add", "."]);
    f.git(&upstream, &["commit", "-qm", "Next"]);
    let bin = f.path("bin");
    fs::create_dir(&bin).unwrap();
    let curl = bin.join("curl");
    fs::write(
        &curl,
        "#!/bin/sh\nprintf '%s' '<feed xmlns=\"http://www.w3.org/2005/Atom\"></feed>'\n",
    )
    .unwrap();
    fs::set_permissions(&curl, PermissionsExt::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();
    let status = f
        .command(&shelf, &["status"])
        .env("PATH", paths)
        .output()
        .unwrap();
    assert!(status.status.success());
    let status = String::from_utf8(status.stdout).unwrap();
    assert!(status.contains("Code behind upstream (1)"), "{status}");
    let out = f.ok(&shelf, &["code"]);
    assert!(out.contains("R: "), "{out}");
    assert!(store.join("code/R/new.py").is_file());
    assert!(
        f.git(&store, &["log", "-1", "--format=%s"])
            .contains("Update code: R")
    );
    assert!(shelf.join("code/R/new.py").is_file());
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
    assert!(f.ok(&shelf, &["code"]).contains("R: up to date"));
    assert!(!other.join("code/R/new.py").exists());
    let out = f.ok(&other, &["refresh"]);
    assert!(
        out.contains("Code code/R: 1 files copied, 0 removed"),
        "{out}"
    );
    assert!(other.join("code/R/new.py").is_file());
    // Copies are read-only views: an edit made anyway is replaced on the next sync.
    force_write(&other.join("code/R/train.py"), "edited");
    assert!(f.ok(&other, &["refresh"]).contains("was edited here"));
    assert_eq!(
        fs::read_to_string(other.join("code/R/train.py")).unwrap(),
        "print('upstream')\n"
    );
}

#[test]
fn unregistered_checkouts_refresh_from_updated_paper_memberships() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    fs::create_dir(shelf.join("notes")).unwrap();
    fs::write(shelf.join("notes/b.md"), "# b\n\nProject annotation.\n").unwrap();
    f.git(&shelf, &["add", "notes/b.md"]);
    f.git(&shelf, &["commit", "-qm", "Project annotation"]);
    // Another machine's copy of the shelf, which this machine never synced.
    let laptop = f.shelf_snapshot(&shelf, "laptop");
    fs::remove_file(store.join(".git/pegma/shelves")).unwrap();
    f.ok(&store, &["mv", "b"]);
    f.ok(&store, &["merge", "a", "lovelace2024_b"]);
    assert!(
        f.yaml(&store.join("catalogue.yaml"))
            .get("retired")
            .is_none()
    );
    f.ok(&laptop, &["refresh"]);
    assert_eq!(f.selection(&laptop)["papers"], serde_json::json!(["a"]));
    assert!(!laptop.join("papers/b").exists());
    assert!(!laptop.join("notes/a.md").exists());
    assert_eq!(
        fs::read_to_string(laptop.join("notes/b.md")).unwrap(),
        "# b\n\nProject annotation.\n"
    );
    fs::remove_file(store.join(".git/pegma/shelves")).unwrap();
    f.ok(&store, &["rm", "a"]);
    f.ok(&laptop, &["refresh"]);
    assert!(!laptop.join("papers/a").exists());
    assert_eq!(
        fs::read_to_string(laptop.join("notes/b.md")).unwrap(),
        "# b\n\nProject annotation.\n"
    );
    assert_eq!(f.selection(&laptop)["papers"], serde_json::json!([]));
}

#[test]
fn shelf_bibliography_follows_the_store_preference_and_keeps_version_exports() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let bibliography = shelf.join("references.bib");
    let manifest = shelf.join("pegma.yaml");
    let before = fs::read(&manifest).unwrap();
    let original = f.ok(&shelf, &["bib", "a"]);
    let updated = "@inproceedings{a, title={A}, author={Author}, booktitle={ICML}, year={2026}}\n";
    fs::write(store.join("papers/a/citation.bib"), updated).unwrap();
    f.git(&store, &["add", "papers/a/citation.bib"]);
    f.git(&store, &["commit", "-qm", "Published citation"]);
    f.ok(&shelf, &["refresh"]);
    assert_ne!(original, updated);
    assert_eq!(f.ok(&shelf, &["bib", "a"]), updated);
    assert_eq!(f.ok(&shelf, &["bib", "a"]), f.ok(&store, &["bib", "a"]));
    assert!(fs::read_to_string(&bibliography).unwrap().contains(updated));
    assert_eq!(fs::read(&manifest).unwrap(), before);

    let versions = f.ok(&shelf, &["bib", "--list-versions", "a"]);
    let version = versions.split_whitespace().nth(1).unwrap();
    let store_export = f.ok(&store, &["bib", "--version", version, "a"]);
    assert_eq!(
        f.ok(&shelf, &["bib", "--version", version, "a"]),
        store_export
    );
    assert!(
        store_export.contains(&format!("{{a-{version},")),
        "{store_export}"
    );

    let head = f.git(&shelf, &["rev-parse", "HEAD"]);
    for removed in ["--pin", "--unpin"] {
        assert!(
            f.err(&shelf, &["bib", removed, "a"])
                .contains("unexpected argument")
        );
    }
    assert_eq!(f.git(&shelf, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(&manifest).unwrap(), before);
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
}

#[test]
fn duplicate_cite_keys_leave_the_last_export_and_still_sync_the_shelf() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let bibliography = shelf.join("references.bib");
    let previous = fs::read_to_string(&bibliography).unwrap();
    let duplicate = "@misc{a, title={B with the same key}}\n";
    fs::write(store.join("papers/b/citation.bib"), duplicate).unwrap();
    f.git(&store, &["add", "papers/b/citation.bib"]);
    f.git(&store, &["commit", "-qm", "Duplicate cite key"]);

    let sync = f.run(&shelf, &["refresh"]);
    assert!(sync.status.success());
    let warning = String::from_utf8(sync.stderr).unwrap();
    assert!(
        warning.contains("references.bib was not refreshed"),
        "{warning}"
    );
    assert!(
        warning.contains("Duplicate citation keys: a (a, b)"),
        "{warning}"
    );
    assert_eq!(fs::read_to_string(bibliography).unwrap(), previous);
    assert_eq!(
        fs::read_to_string(shelf.join("papers/b/citation.bib")).unwrap(),
        duplicate
    );
}

#[test]
fn sync_preserves_a_user_bibliography_at_the_export_path() {
    let f = Fixture::new();
    f.shelf();
    let shelf = f.path("user-bibliography");
    fs::create_dir(&shelf).unwrap();
    f.ok(&shelf, &["shelf", "create", "user-bibliography", "."]);
    let ignore = shelf.join(".gitignore");
    let initial = fs::read_to_string(&ignore).unwrap();
    fs::write(ignore, initial.replace("/references.bib\n", "")).unwrap();
    let bibliography = shelf.join("references.bib");
    let user_citations = "@misc{local, title={Local reference}}\n";
    fs::write(&bibliography, user_citations).unwrap();

    let sync = f.run(&shelf, &["refresh"]);
    assert!(sync.status.success());
    let warning = String::from_utf8(sync.stderr).unwrap();
    assert!(
        warning.contains("already exists and is not marked as generated by Pegma"),
        "{warning}"
    );
    assert_eq!(fs::read_to_string(bibliography).unwrap(), user_citations);
    assert!(
        f.git(&shelf, &["status", "--porcelain"])
            .contains("?? references.bib")
    );
}

#[test]
fn books_added_from_a_shelf_are_included_by_id() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    // No URL names a book from a .bib file; the shelf includes what add reports.
    let bib = f.path("mackay.bib");
    fs::write(
        &bib,
        "@book{MacKay2003, title={Information Theory}, author={MacKay, David}, publisher={CUP}, year={2003}}",
    )
    .unwrap();
    let pdf = f.path("itila.pdf");
    fs::write(&pdf, support::pdf()).unwrap();
    let out = f.ok(
        &shelf,
        &["add", bib.to_str().unwrap(), pdf.to_str().unwrap()],
    );
    assert!(
        out.contains("Included mackay2003_information_theory on this shelf"),
        "{out}"
    );
    assert_eq!(
        f.selection(&shelf)["papers"],
        serde_json::json!(["a", "b", "mackay2003_information_theory"])
    );
    assert!(
        shelf
            .join("papers/mackay2003_information_theory/Information Theory - book - CUP 2003.pdf")
            .is_file()
    );
    assert_eq!(
        f.git(&store, &["log", "-1", "--format=%s"]).trim(),
        format!("pegma add {} {}", bib.display(), pdf.display())
    );
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    let again = f.ok(&shelf, &["add", bib.to_str().unwrap()]);
    assert!(
        again.contains("Already catalogued as mackay2003_information_theory")
            && again.contains("mackay2003_information_theory is already on this shelf"),
        "{again}"
    );
}

#[test]
fn shelves_copy_only_what_the_store_committed() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let copy = shelf.join("papers/a/citation.bib");
    let original = fs::read_to_string(&copy).unwrap();
    assert!(fs::metadata(&copy).unwrap().permissions().readonly());
    assert!(
        fs::metadata(shelf.join("code/R/train.py"))
            .unwrap()
            .permissions()
            .readonly()
    );
    // A mistake in the store does not spread to its shelves.
    fs::write(store.join("papers/a/citation.bib"), "oops").unwrap();
    fs::write(store.join("papers/a/stray.txt"), "oops").unwrap();
    let error = f.err(&shelf, &["refresh"]);
    assert!(
        error.contains("uncommitted changes in files this shelf copies"),
        "{error}"
    );
    assert!(error.contains("papers/a/citation.bib"), "{error}");
    assert!(error.contains("papers/a/stray.txt"), "{error}");
    assert_eq!(fs::read_to_string(&copy).unwrap(), original);
    assert!(!shelf.join("papers/a/stray.txt").exists());
    // A store change made from the shelf still runs; only the refresh waits.
    let out = f.ok(&shelf, &["unrelate", "a", "b"]);
    assert!(out.contains("This shelf is not refreshed yet"), "{out}");
    assert_eq!(
        f.yaml(&store.join("catalogue.yaml"))["papers"]["a"]["related"],
        serde_json::json!([])
    );
    // Once the mistake is undone in the store, the shelf follows again.
    f.git(&store, &["checkout", "--", "papers/a/citation.bib"]);
    fs::remove_file(store.join("papers/a/stray.txt")).unwrap();
    f.ok(&shelf, &["refresh"]);
    assert_eq!(
        f.yaml(&shelf.join("catalogue.yaml"))["papers"]["a"]["related"],
        serde_json::json!([])
    );
    // Uncommitted edits in the store's code checkout are refused too.
    fs::write(store.join("code/R/train.py"), "oops").unwrap();
    assert!(f.err(&shelf, &["refresh"]).contains("code/R"));
    assert_eq!(
        fs::read_to_string(shelf.join("code/R/train.py")).unwrap(),
        "print('upstream')\n"
    );
}

#[test]
fn shelves_commit_pegmas_changes_and_never_the_users() {
    let f = Fixture::new();
    let (_, shelf) = f.shelf();
    let last = || f.git(&shelf, &["log", "-1", "--format=%s"]);
    fs::write(shelf.join("README.md"), "Mine\n").unwrap();
    f.ok(&shelf, &["exclude", "b"]);
    assert_eq!(last().trim(), "pegma exclude b");
    assert_eq!(f.git(&shelf, &["status", "--porcelain"]), " M README.md\n");
    // With pegma.yaml edited by hand, Pegma's change to it is left uncommitted too.
    let manifest = fs::read_to_string(shelf.join("pegma.yaml")).unwrap();
    fs::write(shelf.join("pegma.yaml"), format!("{manifest}\n")).unwrap();
    let out = f.ok(&shelf, &["include", "b"]);
    assert!(out.contains("left uncommitted"), "{out}");
    assert_eq!(last().trim(), "pegma exclude b");
}

#[test]
fn push_from_a_shelf_publishes_only_the_store() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let store_remote = f.publish_fixture(&store, "store.git");
    let head = |root: &Path| f.git(root, &["rev-parse", "HEAD"]);
    f.ok(&shelf, &["unrelate", "a", "b"]);
    let store_before = head(&store_remote);
    let shelf_before = head(&shelf);
    fs::write(shelf.join("draft.md"), "Local draft\n").unwrap();

    let preview = f.ok(&shelf, &["push", "--dry-run"]);
    assert_eq!(preview.trim(), format!("Ready to push {}", store.display()));
    assert_eq!(head(&store_remote), store_before);
    assert!(
        f.err(&shelf, &["push", "--all-shelves"])
            .contains("unexpected argument")
    );
    f.ok(&shelf, &["push"]);
    assert_eq!(head(&store_remote), head(&store));
    assert_eq!(head(&shelf), shelf_before);
    assert_eq!(
        fs::read_to_string(shelf.join("draft.md")).unwrap(),
        "Local draft\n"
    );
    assert!(f.git(&shelf, &["remote"]).is_empty());
    assert!(!shelf.join(".git/hooks/pre-push").exists());
}

#[test]
fn commit_and_push_check_what_they_publish() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let store_remote = f.publish_fixture(&store, "store.git");
    let head = |repo: &Path| f.git(repo, &["rev-parse", "HEAD"]);

    fs::write(shelf.join("review.md"), "# a\n\n[PDF](papers/a/gone.pdf)\n").unwrap();
    assert!(
        f.ok(&shelf, &["commit", "-m", "Review a"])
            .contains("Nothing to commit")
    );
    assert_eq!(f.git(&shelf, &["status", "--porcelain"]), "?? review.md\n");
    fs::write(shelf.join("draft.md"), "Local draft\n").unwrap();
    f.git(&shelf, &["add", "review.md"]);
    f.ok(&shelf, &["commit", "-m", "Review a"]);
    assert_eq!(f.git(&shelf, &["status", "--porcelain"]), "?? draft.md\n");
    assert_eq!(
        f.git(&shelf, &["log", "-1", "--format=%B"]).trim(),
        "Review a\n\nCommitted-by: pegma"
    );
    // A document edited in the store by mistake is refused.
    let mut edited = support::pdf();
    edited.extend(b"% annotated\n");
    fs::write(store.join("papers/a/a.pdf"), edited).unwrap();
    let error = f.err(&store, &["commit", "-m", "Oops"]);
    assert!(
        error.contains("papers/a/a.pdf is a downloaded document"),
        "{error}"
    );
    f.git(&store, &["checkout", "--", "papers/a/a.pdf"]);

    // What Pegma committed pushes; a commit made by hand needs --force.
    f.ok(&shelf, &["unrelate", "a", "b"]);
    assert!(
        f.ok(&shelf, &["push", "--dry-run"])
            .contains("Ready to push")
    );
    fs::write(store.join("NOTICE.md"), "# Mine\n").unwrap();
    f.git(&store, &["add", "NOTICE.md"]);
    f.git(&store, &["commit", "-qm", "By hand"]);
    let before = head(&store_remote);
    let error = f.err(&shelf, &["push"]);
    assert!(error.contains("commits Pegma did not make"), "{error}");
    assert!(error.contains("By hand"), "{error}");
    assert_eq!(head(&store_remote), before);
    f.ok(&shelf, &["push", "--force"]);
    assert_eq!(head(&store_remote), head(&store));
    // Uncommitted changes are never left behind by a push.
    fs::write(store.join("other.md"), "# Other\n").unwrap();
    assert!(f.err(&shelf, &["push"]).contains("uncommitted changes"));
    fs::remove_file(store.join("other.md")).unwrap();
    // Nor is code pinned at a commit only this machine has, even with --force.
    let code = store.join("code/R");
    fs::write(code.join("local.py"), "").unwrap();
    f.git(&code, &["add", "local.py"]);
    f.git(&code, &["commit", "-qm", "Local"]);
    f.git(&store, &["add", "code/R"]);
    f.git(&store, &["commit", "-qm", "Pin local code"]);
    let error = f.err(&store, &["push", "--force"]);
    assert!(error.contains("code/R pins"), "{error}");
}

#[test]
fn hooks_send_plain_git_commits_and_pushes_through_pegma() {
    let f = Fixture::new();
    let (store, _) = f.shelf();
    f.publish_fixture(&store, "store.git");
    // Git as the user runs it, with no sign of Pegma.
    let plain = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(&store)
            .env("GIT_CONFIG_GLOBAL", f.path("gitconfig"))
            .env("XDG_CONFIG_HOME", f.path("config"))
            .env_remove("PEGMA")
            .env_remove("PEGMA_STORE")
            .output()
            .unwrap()
    };
    let stderr = |output: &Output| String::from_utf8_lossy(&output.stderr).into_owned();
    fs::write(store.join("review.md"), "# Review\n").unwrap();
    f.git(&store, &["add", "review.md"]);
    let refused = plain(&["commit", "-qm", "Review"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("pegma commit -m"),
        "{}",
        stderr(&refused)
    );
    // --no-verify is the deliberate way around the check.
    assert!(
        plain(&["commit", "-q", "--no-verify", "-m", "Review"])
            .status
            .success()
    );
    let refused = plain(&["push", "-q"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("commits Pegma did not make"),
        "{}",
        stderr(&refused)
    );
    assert!(plain(&["push", "-q", "--no-verify"]).status.success());
    // Another tool's hook is never replaced.
    let hook = store.join(".git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    f.ok(&store, &["commit", "-m", "Check hooks"]);
    assert_eq!(fs::read_to_string(&hook).unwrap(), "#!/bin/sh\nexit 0\n");
}

#[test]
fn definitions_restore_without_checkout_registry_and_preserve_explicit_code() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let definition = store.join("shelves/text-study.yaml");
    assert_eq!(
        f.yaml(&definition),
        serde_json::json!({"title":"text-study", "papers":["a","b"], "repositories":[]})
    );
    assert!(
        !f.git(&store, &["ls-files", "shelves/text-study.yaml"])
            .is_empty()
    );
    f.ok(&shelf, &["include", "--code", "R"]);
    f.ok(&shelf, &["exclude", "a"]);
    assert_eq!(
        f.yaml(&definition)["repositories"],
        serde_json::json!(["R"])
    );
    assert!(shelf.join("code/R/train.py").exists());
    fs::remove_file(store.join(".git/pegma/shelves")).unwrap();
    fs::remove_dir_all(&shelf).unwrap();
    assert!(f.ok(&store, &["shelves", "R"]).contains("text-study"));
    let restored = f.path("restored");
    fs::create_dir(&restored).unwrap();
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    let before = fs::read(&definition).unwrap();
    f.ok(
        &restored,
        &["shelf", "build", "text-study", ".", "--dry-run"],
    );
    assert!(!restored.join(".git").exists());
    assert!(!restored.join("pegma.yaml").exists());
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(&definition).unwrap(), before);
    f.ok(&restored, &["shelf", "build", "text-study", "."]);
    assert_eq!(
        f.yaml(&restored.join("pegma.yaml")),
        serde_json::json!({"store":"../store", "shelf":"text-study"})
    );
    assert!(restored.join("papers/b/citation.bib").exists());
    assert!(!restored.join("papers/a").exists());
    assert!(restored.join("code/R/train.py").exists());
    f.ok(&restored, &["exclude", "b"]);
    assert_eq!(f.yaml(&definition)["papers"], serde_json::json!([]));
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
}

#[test]
fn shared_checkout_selection_and_graphs_survive_missing_registry() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let other = f.path("other");
    fs::create_dir(&other).unwrap();
    f.ok(
        &other,
        &[
            "shelf",
            "create",
            "other",
            ".",
            "--from",
            shelf.to_str().unwrap(),
        ],
    );
    let clone = f.shelf_snapshot(&shelf, "clone");
    f.ok(&shelf, &["exclude", "b"]);
    f.ok(&clone, &["refresh"]);
    assert!(f.yaml(&clone.join("catalogue.yaml"))["papers"]["b"].is_null());
    assert!(f.yaml(&other.join("catalogue.yaml"))["papers"]["b"].is_object());
    fs::remove_file(store.join(".git/pegma/shelves")).unwrap();
    let memberships = f.ok(&store, &["shelves", "--graph", "memberships"]);
    assert!(
        memberships.contains("\"shelf:text-study\" -- \"paper:a\" [style=solid]"),
        "{memberships}"
    );
    assert!(
        memberships.contains("\"shelf:text-study\" -- \"repository:R\" [style=dashed]"),
        "{memberships}"
    );
    let shelves = f.ok(&store, &["shelves", "--graph", "shelves"]);
    assert!(shelves.contains("2 shared; Jaccard 0.667"), "{shelves}");
    let works = f.ok(&store, &["shelves", "--graph", "works"]);
    assert!(
        works.contains("\"paper:a\" -- \"repository:R\" [label=\"other, text-study\", weight=2]"),
        "{works}"
    );
    let filtered = f.ok(&store, &["shelves", "b", "--graph", "memberships"]);
    assert!(!filtered.contains("shelf:text-study"), "{filtered}");
    f.ok(&store, &["mv", "a"]);
    assert_eq!(
        f.selection(&shelf)["papers"],
        serde_json::json!(["lovelace2023_a"])
    );
    assert_eq!(
        f.selection(&other)["papers"],
        serde_json::json!(["b", "lovelace2023_a"])
    );
}

#[test]
fn definitions_validate_references_fields_and_committed_selection() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let path = store.join("shelves/text-study.yaml");
    let before = fs::read(&path).unwrap();
    let checkout = fs::read(shelf.join("catalogue.yaml")).unwrap();
    let store_head = f.git(&store, &["rev-parse", "HEAD"]);
    for bad in [
        "{title: Test, papers: [missing], repositories: []}",
        "{title: Test, papers: [a, a], repositories: []}",
        "{title: Test, papers: [], repositories: [], typo: true}",
        "{title: '', papers: [], repositories: []}",
    ] {
        fs::write(&path, bad).unwrap();
        f.err(&store, &["check"]);
        f.err(&shelf, &["refresh"]);
        assert_eq!(fs::read(&path).unwrap(), bad.as_bytes());
        assert_eq!(fs::read(shelf.join("catalogue.yaml")).unwrap(), checkout);
        assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), store_head);
    }
    fs::write(&path, "{title: Test, papers: [b], repositories: []}").unwrap();
    assert!(f.err(&shelf, &["refresh"]).contains("uncommitted"));
    assert_eq!(fs::read(shelf.join("catalogue.yaml")).unwrap(), checkout);
    fs::write(&path, before).unwrap();
    for invalid in [
        "{store: ../store, shelf: text-study, papers: [a]}",
        "{store: ../store, shelf: text-study, citation_pins: {}}",
    ] {
        fs::write(shelf.join("pegma.yaml"), invalid).unwrap();
        assert!(
            f.err(&shelf, &["refresh"])
                .contains("Unknown shelf manifest field")
        );
        assert_eq!(
            fs::read_to_string(shelf.join("pegma.yaml")).unwrap(),
            invalid
        );
        assert_eq!(fs::read(shelf.join("catalogue.yaml")).unwrap(), checkout);
        assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), store_head);
    }
}

#[test]
fn membership_previews_and_invalid_ids_leave_both_repositories_unchanged() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let definition = fs::read(store.join("shelves/text-study.yaml")).unwrap();
    let manifest = fs::read(shelf.join("pegma.yaml")).unwrap();
    let catalogue = fs::read(shelf.join("catalogue.yaml")).unwrap();
    let store_head = f.git(&store, &["rev-parse", "HEAD"]);
    let shelf_head = f.git(&shelf, &["rev-parse", "HEAD"]);
    f.ok(&shelf, &["exclude", "a", "--dry-run"]);
    f.ok(&shelf, &["include", "--code", "R", "--dry-run"]);
    f.err(&shelf, &["include", "missing"]);
    f.err(&shelf, &["exclude", "missing"]);
    assert_eq!(
        fs::read(store.join("shelves/text-study.yaml")).unwrap(),
        definition
    );
    assert_eq!(fs::read(shelf.join("pegma.yaml")).unwrap(), manifest);
    assert_eq!(fs::read(shelf.join("catalogue.yaml")).unwrap(), catalogue);
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), store_head);
    assert_eq!(f.git(&shelf, &["rev-parse", "HEAD"]), shelf_head);
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
    fs::write(store.join("README.md"), "My store edits\n").unwrap();
    let out = f.ok(&shelf, &["exclude", "b"]);
    assert!(out.contains("This shelf is not refreshed yet"), "{out}");
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), store_head);
    assert_eq!(f.selection(&shelf)["papers"], serde_json::json!(["a"]));
    assert_eq!(fs::read(shelf.join("catalogue.yaml")).unwrap(), catalogue);
}

#[test]
fn a_cloned_store_can_restore_a_shelf_without_original_paths() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let portable = f.path("portable-store");
    f.git(
        f.dir.path(),
        &["clone", "-q", store.to_str().unwrap(), "portable-store"],
    );
    f.git(&portable, &["submodule", "update", "--init", "-q"]);
    fs::remove_dir_all(&shelf).unwrap();
    fs::remove_dir_all(&store).unwrap();
    assert!(!portable.join(".git/pegma/shelves").exists());
    assert!(f.ok(&portable, &["shelves", "a"]).contains("text-study"));
    let project = f.path("project");
    fs::create_dir(&project).unwrap();
    let restored = project.join("new-location");
    f.ok(
        f.dir.path(),
        &[
            "-C",
            "project",
            "--store",
            "../portable-store",
            "shelf",
            "build",
            "text-study",
            "new-location",
        ],
    );
    assert_eq!(
        f.yaml(&restored.join("pegma.yaml")),
        serde_json::json!({"store":"../../portable-store", "shelf":"text-study"})
    );
    assert!(restored.join("papers/a/a.pdf").is_file());
    assert!(restored.join("papers/b/citation.bib").is_file());
    assert!(restored.join("code/R/train.py").is_file());
    assert!(f.git(&portable, &["status", "--porcelain"]).is_empty());
}

#[test]
fn build_defaults_to_the_shelf_id_and_protects_existing_directories() {
    let f = Fixture::new();
    let (store, _) = f.shelf();
    let project = f.path("project");
    f.git(f.dir.path(), &["init", "-q", "project"]);
    let destination = project.join("text-study");
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    let registry = store.join(".git/pegma/shelves");
    let registered = fs::read(&registry).unwrap();

    let preview = f.ok(&project, &["shelf", "build", "text-study", "--dry-run"]);
    assert!(preview.contains(destination.to_str().unwrap()), "{preview}");
    assert!(!destination.exists());
    assert_eq!(fs::read(&registry).unwrap(), registered);
    assert!(
        f.err(&project, &["shelf", "build", "unknown"])
            .contains("Cannot read shelf")
    );
    assert!(!project.join("unknown").exists());

    f.ok(&project, &["shelf", "build", "text-study"]);
    assert!(destination.join("references.bib").is_file());
    assert_eq!(
        f.git(&destination, &["rev-parse", "--show-toplevel"])
            .trim(),
        destination.to_str().unwrap()
    );
    assert!(f.git(&destination, &["remote"]).is_empty());
    let checkout_head = f.git(&destination, &["rev-parse", "HEAD"]);
    assert!(
        f.err(&project, &["shelf", "build", "text-study"])
            .contains("must be an empty directory")
    );
    assert_eq!(f.git(&destination, &["rev-parse", "HEAD"]), checkout_head);
    assert!(
        f.err(&store, &["shelf", "build", "text-study"])
            .contains("outside the store")
    );
    let hint = f.err(&store, &["shelf", "build", "text-study"]);
    assert!(
        hint.contains("pegma shelf build text-study ../text-study"),
        "{hint}"
    );
    assert!(!store.join("text-study").exists());
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
}

#[test]
fn failed_shelf_setup_can_retry_in_a_new_or_existing_empty_directory() {
    use std::os::unix::fs::MetadataExt;

    let f = Fixture::new();
    let (store, _) = f.shelf();
    let registry = store.join(".git/pegma/shelves");
    let before = fs::read(&registry).unwrap();
    let empty = f.path("empty");
    fs::create_dir(&empty).unwrap();
    let inode = empty.metadata().unwrap().ino();
    let mut entries = fs::read_dir(f.dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    entries.sort();

    let head = f.git(&store, &["rev-parse", "HEAD"]);
    for (cwd, command, id, destination) in [
        (f.dir.path(), "build", "text-study", "new-checkout"),
        (empty.as_path(), "build", "text-study", "."),
        (f.dir.path(), "create", "new-study", "new-shelf"),
        (empty.as_path(), "create", "new-study", "."),
    ] {
        let result = f
            .command(cwd, &["shelf", command, id, destination])
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "user.name")
            .env("GIT_CONFIG_VALUE_0", "")
            .env_remove("GIT_AUTHOR_NAME")
            .output()
            .unwrap();
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("git commit failed"), "{error}");
    }
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert!(!store.join("shelves/new-study.yaml").exists());
    assert!(!f.path("new-shelf").exists());
    assert!(!f.path("new-checkout").exists());
    assert!(fs::read_dir(&empty).unwrap().next().is_none());
    assert_eq!(fs::read(&registry).unwrap(), before);
    let mut after = fs::read_dir(f.dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect::<Vec<_>>();
    after.sort();
    assert_eq!(entries, after);

    f.ok(&empty, &["shelf", "build", "text-study", "."]);
    assert_eq!(empty.metadata().unwrap().ino(), inode);
    assert!(empty.join("papers/a/a.pdf").is_file());
    assert!(f.git(&empty, &["status", "--porcelain"]).is_empty());
    f.ok(
        f.dir.path(),
        &["shelf", "build", "text-study", "new-checkout"],
    );
    let registered = fs::read_to_string(registry).unwrap();
    for name in ["empty", "new-checkout"] {
        let checkout = f.path(name);
        assert!(registered.lines().any(|path| Path::new(path) == checkout));
    }
    assert!(!registered.contains(".pegma-shelf-"));
    f.ok(f.dir.path(), &["shelf", "create", "new-study", "new-shelf"]);
    assert!(store.join("shelves/new-study.yaml").is_file());
    assert!(f.path("new-shelf/pegma.yaml").is_file());
}

#[test]
fn symlinked_definitions_cannot_read_or_modify_external_data() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let definition = store.join("shelves/text-study.yaml");
    let original = fs::read(&definition).unwrap();
    let external = f.path("external.yaml");
    fs::write(&external, &original).unwrap();
    fs::remove_file(&definition).unwrap();
    std::os::unix::fs::symlink(&external, &definition).unwrap();
    for args in [vec!["check"], vec!["shelves"]] {
        assert!(f.err(&store, &args).contains("must not be a symlink"));
    }
    assert!(
        f.err(&shelf, &["include", "--code", "R"])
            .contains("must not be a symlink")
    );
    assert_eq!(fs::read(&external).unwrap(), original);
    assert!(
        fs::symlink_metadata(&definition)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn shelf_renames_update_local_checkouts_and_leave_stale_names_missing() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    // An unregistered copy represents a checkout on another machine.
    let laptop = f.shelf_snapshot(&shelf, "laptop");
    f.ok(&laptop, &["refresh"]);
    fs::write(
        store.join(".git/pegma/shelves"),
        format!("{}\n", shelf.display()),
    )
    .unwrap();
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    f.ok(
        &store,
        &["shelf", "mv", "text-study", "graphs", "--dry-run"],
    );
    assert!(store.join("shelves/text-study.yaml").is_file());
    assert!(!store.join("shelves/graphs.yaml").exists());
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    assert!(
        f.err(&store, &["shelf", "mv", "text-study", "Bad ID"])
            .contains("Invalid shelf ID")
    );
    assert!(
        f.err(&store, &["shelf", "mv", "missing", "other"])
            .contains("Cannot read shelf missing")
    );
    let out = f.ok(&store, &["shelf", "mv", "text-study", "graphs"]);
    assert!(out.contains("Rename shelf text-study to graphs"), "{out}");
    assert!(!store.join("shelves/text-study.yaml").exists());
    assert_eq!(f.selection(&shelf)["title"], "graphs");
    assert_eq!(f.selection(&shelf)["papers"], serde_json::json!(["a", "b"]));
    assert!(
        f.yaml(&store.join("catalogue.yaml"))
            .get("retired")
            .is_none()
    );
    assert_eq!(f.yaml(&shelf.join("pegma.yaml"))["shelf"], "graphs");
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
    let laptop_head = f.git(&laptop, &["rev-parse", "HEAD"]);
    let catalogue_path = laptop.join("catalogue.yaml");
    let catalogue = fs::read(&catalogue_path).unwrap();
    let manifest = fs::read(laptop.join("pegma.yaml")).unwrap();
    for args in [
        &["status", "--offline"][..],
        &["refresh", "--dry-run"],
        &["refresh"],
    ] {
        let error = f.err(&laptop, args);
        assert!(error.contains("Shelf text-study is missing"), "{error}");
    }
    assert_eq!(fs::read(&catalogue_path).unwrap(), catalogue);
    assert_eq!(fs::read(laptop.join("pegma.yaml")).unwrap(), manifest);
    assert_eq!(f.git(&laptop, &["rev-parse", "HEAD"]), laptop_head);
    assert!(f.git(&laptop, &["status", "--porcelain"]).is_empty());
    // A shelf with a checkout here keeps it.
    assert!(
        f.err(&store, &["shelf", "rm", "graphs"])
            .contains("has a local shelf here")
    );
    assert!(store.join("shelves/graphs.yaml").is_file());
    // A shelf with no checkout is removed, and a checkout elsewhere says so.
    fs::write(
        store.join("shelves/spare.yaml"),
        "{title: Spare, papers: [b], repositories: []}\n",
    )
    .unwrap();
    f.git(&store, &["add", "shelves"]);
    f.git(&store, &["commit", "-qm", "Spare shelf"]);
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    f.ok(&store, &["shelf", "rm", "spare", "--dry-run"]);
    assert!(store.join("shelves/spare.yaml").is_file());
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    let out = f.ok(&store, &["shelf", "rm", "spare"]);
    assert!(
        out.contains("Remove shelf spare (1 paper, 0 repositories)"),
        "{out}"
    );
    assert!(!store.join("shelves/spare.yaml").exists());
    assert!(
        f.yaml(&store.join("catalogue.yaml"))
            .get("retired")
            .is_none()
    );
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    let elsewhere = f.path("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    f.git(&elsewhere, &["init", "-q"]);
    fs::write(
        elsewhere.join("pegma.yaml"),
        "{store: ../store, shelf: spare}\n",
    )
    .unwrap();
    fs::write(
        elsewhere.join("catalogue.yaml"),
        "{repositories: {}, papers: {}}\n",
    )
    .unwrap();
    assert!(
        f.err(&elsewhere, &["refresh"])
            .contains("Shelf spare is missing")
    );
}

#[test]
fn add_and_include_name_existing_shelves_or_create_new_ones() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let definition = |id: &str| f.yaml(&store.join(format!("shelves/{id}.yaml")));
    // A new shelf from the store, with no checkout.
    let out = f.ok(&store, &["include", "--new-shelf", "diffusion", "a"]);
    assert!(out.contains("Create shelf diffusion"), "{out}");
    assert!(out.contains("pegma shelf build diffusion"), "{out}");
    assert_eq!(
        definition("diffusion"),
        serde_json::json!({"title": "diffusion", "papers": ["a"], "repositories": []})
    );
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    // A mistyped or reused name changes nothing.
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    let typo = f.err(&store, &["include", "--shelf", "diffusio", "b"]);
    assert!(
        typo.contains("No shelf diffusio (did you mean diffusion?)")
            && typo.contains("--new-shelf diffusio"),
        "{typo}"
    );
    assert!(
        f.err(&store, &["include", "--new-shelf", "diffusion", "b"])
            .contains("already exists")
    );
    assert!(
        f.err(
            &store,
            &[
                "include",
                "--shelf",
                "diffusion",
                "--new-shelf",
                "diffusion",
                "b"
            ]
        )
        .contains("named twice")
    );
    f.ok(
        &store,
        &[
            "include",
            "--shelf",
            "diffusion",
            "--new-shelf",
            "vision",
            "b",
            "--dry-run",
        ],
    );
    assert!(!store.join("shelves/vision.yaml").exists());
    assert_eq!(definition("diffusion")["papers"], serde_json::json!(["a"]));
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    // Several shelves at once; explicit code, as with include --code.
    f.ok(
        &store,
        &[
            "include",
            "--shelf",
            "diffusion",
            "--new-shelf",
            "vision",
            "b",
            "--code",
            "R",
        ],
    );
    assert_eq!(
        definition("diffusion")["papers"],
        serde_json::json!(["a", "b"])
    );
    assert_eq!(definition("vision")["papers"], serde_json::json!(["b"]));
    assert_eq!(
        definition("vision")["repositories"],
        serde_json::json!(["R"])
    );
    // From a checkout, --shelf names the shelves instead of this one,
    // and this one is refreshed when it is among them.
    f.ok(&shelf, &["exclude", "b"]);
    f.ok(&shelf, &["include", "--shelf", "text-study", "b"]);
    assert!(f.yaml(&shelf.join("catalogue.yaml"))["papers"]["b"].is_object());
    assert!(f.git(&shelf, &["status", "--porcelain"]).is_empty());
    // add includes in this shelf and the named ones; a refused name downloads nothing.
    let bib = f.path("mackay.bib");
    fs::write(
        &bib,
        "@book{MacKay2003, title={Information Theory}, author={MacKay, David}, publisher={CUP}, year={2003}}",
    )
    .unwrap();
    let pdf = f.path("itila.pdf");
    fs::write(&pdf, support::pdf()).unwrap();
    let (bib, pdf) = (bib.to_str().unwrap(), pdf.to_str().unwrap());
    let head = f.git(&store, &["rev-parse", "HEAD"]);
    f.err(&shelf, &["add", bib, pdf, "--shelf", "visoin"]);
    assert!(!store.join("papers/mackay2003_information_theory").exists());
    assert_eq!(f.git(&store, &["rev-parse", "HEAD"]), head);
    let preview = f.ok(
        &shelf,
        &["add", bib, pdf, "--new-shelf", "theory", "--dry-run"],
    );
    assert!(
        preview.contains("Include mackay2003_information_theory in shelf theory (preview)"),
        "{preview}"
    );
    assert!(!store.join("shelves/theory.yaml").exists());
    let out = f.ok(
        &shelf,
        &[
            "add",
            bib,
            pdf,
            "--shelf",
            "vision",
            "--shelf",
            "text-study",
            "--new-shelf",
            "theory",
        ],
    );
    assert!(
        out.contains("Included mackay2003_information_theory on this shelf"),
        "{out}"
    );
    assert!(
        out.contains("Include mackay2003_information_theory in shelf vision"),
        "{out}"
    );
    assert_eq!(
        definition("vision")["papers"],
        serde_json::json!(["b", "mackay2003_information_theory"])
    );
    assert_eq!(
        definition("theory")["papers"],
        serde_json::json!(["mackay2003_information_theory"])
    );
    assert_eq!(
        f.selection(&shelf)["papers"],
        serde_json::json!(["a", "b", "mackay2003_information_theory"])
    );
    assert!(f.git(&store, &["status", "--porcelain"]).is_empty());
    // A paper already catalogued is shelved without importing it again.
    f.ok(&store, &["add", bib, "--shelf", "diffusion"]);
    assert_eq!(
        definition("diffusion")["papers"],
        serde_json::json!(["a", "b", "mackay2003_information_theory"])
    );
}

#[test]
fn paper_update_defaults_to_shelf_members_and_shares_provider_observations() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let catalogue_path = store.join("catalogue.yaml");
    let mut catalogue = f.yaml(&catalogue_path);
    catalogue["papers"]["b"]["sources"]["arxiv"] = "https://arxiv.org/abs/2211.15899".into();
    fs::write(&catalogue_path, serde_yaml::to_string(&catalogue).unwrap()).unwrap();
    f.git(&store, &["add", "catalogue.yaml"]);
    f.git(&store, &["commit", "-qm", "Record b preprint"]);
    f.ok(&shelf, &["exclude", "b"]);
    let other = f.restored_shelf("another-view");
    let bin = f.path("bin");
    fs::create_dir(&bin).unwrap();
    let curl = bin.join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
for arg; do
    case "$arg" in https://*) printf '%s\n' "$arg" >> "$PEGMA_REQUESTS";; esac
done
printf '<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>https://arxiv.org/abs/2305.17310v2</id></entry><entry><id>https://arxiv.org/abs/2211.15899v1</id></entry></feed>'
"#,
    )
    .unwrap();
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let requests = f.path("requests");
    let run = |root: &Path| {
        let output = f
            .command(root, &["update-papers", "--dry-run"])
            .env("PATH", std::env::join_paths(&paths).unwrap())
            .env("PEGMA_REQUESTS", &requests)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(run(&shelf), "a: arXiv v2 available\n");
    assert_eq!(run(&other), "a: arXiv v2 available\n");
    let before_store = fs::read_to_string(&requests).unwrap();
    assert_eq!(before_store.lines().count(), 1);
    assert!(before_store.contains("id_list=2305.17310&"));
    assert!(run(&store).contains("b: arXiv v1 available"));
    let all_requests = fs::read_to_string(&requests).unwrap();
    assert_eq!(all_requests.lines().count(), 2);
    assert!(all_requests.contains("id_list=2211.15899&"));
}

#[test]
fn metrics_follow_shelf_selection_but_share_the_store_cache() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    f.ok(&shelf, &["exclude", "b"]);
    let other = f.restored_shelf("also-a");
    let bin = f.path("bin");
    fs::create_dir(&bin).unwrap();
    let curl = bin.join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
case "$*" in *test-secret*) exit 1;; esac
cat >> "$REQUESTS"
printf '[{"citationCount":13}]'
"#,
    )
    .unwrap();
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let run = |dir: &Path, args: &[&str]| {
        let out = f
            .command(dir, args)
            .env("PATH", std::env::join_paths(&paths).unwrap())
            .env("REQUESTS", f.path("requests"))
            .env("SEMANTIC_SCHOLAR_API_KEY", "test-secret")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let selected: serde_json::Value =
        serde_json::from_str(&run(&shelf, &["metrics", "--json"])).unwrap();
    assert_eq!(selected.as_array().unwrap().len(), 1);
    assert!(run(&other, &["show", "a", "--metrics"]).contains("Cited by: 13"));
    let all: serde_json::Value = serde_json::from_str(&run(
        &shelf,
        &["--in-store", "metrics", "--offline", "--json"],
    ))
    .unwrap();
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(all[0], selected[0]);
    assert!(run(&store, &["show", "a"]).contains("Cited by: 13"));
    let requests = fs::read_to_string(f.path("requests")).unwrap();
    assert_eq!(requests.matches("x-api-key: test-secret").count(), 1);
    assert!(store.join(".git/pegma/semantic-scholar.json").exists());
    assert!(!shelf.join(".git/pegma/semantic-scholar.json").exists());
    for dir in [&store, &shelf, &other] {
        assert!(f.git(dir, &["status", "--porcelain"]).is_empty());
    }
}

#[test]
fn scoped_code_update_tracks_stable_tags_and_honours_pins() {
    let f = Fixture::new();
    let (store, shelf) = f.shelf();
    let upstream = f.path("upstream");
    f.git(&upstream, &["tag", "v1.0.0"]);
    fs::write(upstream.join("stable.py"), "stable").unwrap();
    f.git(&upstream, &["add", "."]);
    f.git(&upstream, &["commit", "-qm", "Stable"]);
    f.git(&upstream, &["tag", "-a", "v1.2.0", "-m", "Release"]);
    fs::write(upstream.join("next.py"), "preview").unwrap();
    f.git(&upstream, &["add", "."]);
    f.git(&upstream, &["commit", "-qm", "Next"]);
    f.git(&upstream, &["tag", "v1.3.0-rc.1"]);
    let config = f.path("config/pegma/config.toml");
    let initial = fs::read_to_string(&config).unwrap();
    let set = |mode: &str| {
        fs::write(
            &config,
            format!("{initial}\n[updates.repositories]\nR = \"{mode}\"\n"),
        )
        .unwrap()
    };
    set("tags");
    f.ok(&shelf, &["update", "b", "--code"]);
    assert!(!store.join("code/R/stable.py").exists());
    let preview = f.ok(&shelf, &["update", "a", "--code", "--dry-run"]);
    assert!(preview.contains("refs/tags/v1.2.0"), "{preview}");
    assert!(!store.join("code/R/stable.py").exists());
    f.ok(&shelf, &["update", "a", "--code"]);
    assert!(shelf.join("code/R/stable.py").exists());
    assert!(!shelf.join("code/R/next.py").exists());
    set("pinned");
    assert!(f.ok(&shelf, &["update", "--code"]).contains("pinned"));
    assert!(!store.join("code/R/next.py").exists());
}
